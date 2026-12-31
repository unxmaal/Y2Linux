//! `y2-platform volumes-release`: the last stop of rcK (`S00y2-runtime`). Init unmounts before it ends
//! processes, so whoever still keeps `/data` or the card busy is ended here, within `LIMIT`.
//!
//! The search runs in a second process (`__volumes-release`): a read that never returns keeps that one,
//! never the power-off, which goes on at the limit without waiting for it.
// SPDX-License-Identifier: GPL-2.0-only
use crate::reply::{Outcome, Reply};
use std::{
    collections::BTreeSet,
    fs,
    io::{Read, Write},
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::fs::MetadataExt,
    },
    path::Path,
    process::{Command, Stdio},
    thread::sleep,
    time::{Duration, Instant},
};
use y2p_core::{
    mounts::mountinfo,
    sys::{pidfd_open, pidfd_send_signal, poll, readable, Rounding},
    Root,
};

/// What init unmounts and what has to be clean afterwards.
const VOLUMES: [&str; 2] = ["/data", "/media/sd"];
/// The power-off goes on after this, whatever happened.
const LIMIT: Duration = Duration::from_millis(900);
/// From SIGTERM to SIGKILL.
const GRACE: Duration = Duration::from_millis(500);
const STEP: Duration = Duration::from_millis(10);

/// A filesystem's device number.
type Device = (u32, u32);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Holder {
    pub pid: i32,
    pub name: String,
}

/// The volumes mounted for writing. Not mounted or read-only: nothing there can be busy.
fn devices(root: &Root) -> Vec<Device> {
    let table = root
        .read_limited("/proc/self/mountinfo", 1 << 20)
        .unwrap_or_default();
    mountinfo(&table)
        .iter()
        .filter(|m| VOLUMES.contains(&m.path.as_str()) && !m.read_only())
        .filter_map(|m| {
            let (major, minor) = m.device_id.split_once(':')?;
            Some((major.parse().ok()?, minor.parse().ok()?))
        })
        .collect()
}

/// This process and its parents up to init (rcK, its shell, the script); none when that is not certain.
fn family(root: &Root, me: i32) -> Option<BTreeSet<i32>> {
    let mut family = BTreeSet::from([1]);
    let mut pid = me;
    while pid > 0 && family.insert(pid) {
        let stat = root.read(&format!("/proc/{pid}/stat"))?;
        // The name in brackets may hold spaces and brackets itself.
        pid = stat
            .rsplit_once(')')?
            .1
            .split_whitespace()
            .nth(1)?
            .parse()
            .ok()?;
    }
    Some(family)
}

/// The device numbers of the watchdog: who has it open feeds it.
fn watchdogs(root: &Root) -> Vec<u64> {
    ["/dev/watchdog", "/dev/watchdog0"]
        .iter()
        .filter_map(|name| fs::metadata(root.path(name)).ok())
        .map(|m| m.rdev())
        .filter(|rdev| *rdev != 0)
        .collect()
}

/// Whether this process keeps a volume from becoming read-only: a file open or mapped for writing, or a
/// deleted one in any use. Never true for the watchdog's feeder.
fn holds(process: &Path, devices: &[Device], watchdogs: &[u64]) -> bool {
    let on_volume = |m: &fs::Metadata| {
        let dev = m.dev() as libc::dev_t;
        devices.contains(&(libc::major(dev) as u32, libc::minor(dev) as u32))
    };
    // The link's own mode is how the file was opened (proc(5)).
    let writes = |link: &Path| fs::symlink_metadata(link).is_ok_and(|m| m.mode() & 0o200 != 0);
    let mut held = false;
    for entry in fs::read_dir(process.join("fd"))
        .into_iter()
        .flatten()
        .flatten()
    {
        let Ok(file) = fs::metadata(entry.path()) else {
            continue;
        };
        if watchdogs.contains(&file.rdev()) {
            return false;
        }
        held |= on_volume(&file) && (file.nlink() == 0 || file.is_file() && writes(&entry.path()));
    }
    held || ["cwd", "root"]
        .iter()
        .filter_map(|name| fs::metadata(process.join(name)).ok())
        .any(|m| m.nlink() == 0 && on_volume(&m))
        || String::from_utf8_lossy(&fs::read(process.join("maps")).unwrap_or_default())
            .lines()
            .any(|line| {
                let mut fields = line.split_whitespace();
                let (Some(range), Some(access), Some(device)) =
                    (fields.next(), fields.next(), fields.nth(1))
                else {
                    return false;
                };
                let device = device.split_once(':').and_then(|(major, minor)| {
                    let number = |text| u32::from_str_radix(text, 16).ok();
                    Some((number(major)?, number(minor)?))
                });
                device.is_some_and(|d| devices.contains(&d))
                    && (line.ends_with(" (deleted)")
                        || access.contains('w') && access.contains('s')
                        || writes(&process.join("map_files").join(range)))
            })
}

/// A process's name as the kernel has it, made safe for one log line (an app chooses its own).
fn name(process: &Path) -> String {
    let text = fs::read(process.join("comm")).unwrap_or_default();
    String::from_utf8_lossy(&text)
        .trim()
        .chars()
        .map(|c| match c {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '.' | '_' | '-' => c,
            _ => '?',
        })
        .collect()
}

/// The search for who keeps a volume busy and may be ended.
struct Search<'a> {
    root: &'a Root,
    devices: Vec<Device>,
    watchdogs: Vec<u64>,
    /// Never ended, whatever they hold.
    family: BTreeSet<i32>,
}

impl Search<'_> {
    fn has(&self, pid: i32) -> bool {
        let process = self.root.path(&format!("/proc/{pid}"));
        !self.family.contains(&pid) && holds(&process, &self.devices, &self.watchdogs)
    }

    fn all(&self) -> Vec<Holder> {
        fs::read_dir(self.root.path("/proc"))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| Some((entry.file_name().to_str()?.parse().ok()?, entry.path())))
            .filter(|(pid, _)| self.has(*pid))
            .map(|(pid, path)| Holder {
                pid,
                name: name(&path),
            })
            .collect()
    }
}

/// What the second process reports, one line each.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Note {
    Asked,
    Ended,
    /// It lives on and keeps nothing any more.
    LetGo,
}

/// End everyone `find` names: SIGTERM, from `grace` on SIGKILL, until nobody is left or `limit`.
/// `has`: whether that process still keeps a volume.
fn end(
    find: &dyn Fn() -> Vec<Holder>,
    has: &dyn Fn(i32) -> bool,
    say: &mut dyn FnMut(Note, &Holder),
    grace: Duration,
    limit: Duration,
) {
    let start = Instant::now();
    while start.elapsed() < limit {
        // The descriptor first, then the second look: a pid used again gets no signal.
        let mut open: Vec<(Holder, OwnedFd)> = find()
            .into_iter()
            .filter_map(|h| pidfd_open(h.pid).ok().map(|fd| (h, fd)))
            .filter(|(h, _)| has(h.pid))
            .collect();
        if open.is_empty() {
            return;
        }
        let (signal, until) = if start.elapsed() < grace {
            (libc::SIGTERM, grace)
        } else {
            (libc::SIGKILL, limit)
        };
        for (holder, fd) in &open {
            let _ = pidfd_send_signal(fd.as_fd(), signal);
            say(Note::Asked, holder);
        }
        while !open.is_empty() && start.elapsed() < until {
            sleep(STEP);
            open.retain(|(holder, fd)| {
                let ended = readable(fd.as_fd());
                if ended {
                    say(Note::Ended, holder);
                }
                !ended
            });
        }
        for (holder, _) in open.iter().filter(|(h, _)| !has(h.pid)) {
            say(Note::LetGo, holder);
        }
    }
}

/// `__volumes-release`: search and end, one line on stdout for each step.
fn work(root: &Root) -> Outcome {
    let devices = devices(root);
    if root.is_real() && !devices.is_empty() {
        if let Some(family) = family(root, std::process::id() as i32) {
            let search = Search {
                root,
                devices,
                watchdogs: watchdogs(root),
                family,
            };
            let mut out = std::io::stdout();
            end(
                &|| search.all(),
                &|pid| search.has(pid),
                &mut |note, who| {
                    let _ = writeln!(out, "{note:?} {} {}", who.pid, who.name);
                },
                GRACE,
                LIMIT,
            );
        }
    }
    super::quiet_exit(0)
}

/// The internal programme, before main.rs's parser.
pub fn programme(args: &[&str]) -> Option<super::Command> {
    (args == ["__volumes-release"]).then(|| Box::new(work) as super::Command)
}

/// What `command` says until it ends or `limit` is over; it is never waited for longer.
fn listen(command: &mut Command, limit: Duration) -> String {
    let start = Instant::now();
    let Ok(mut child) = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
    else {
        return String::new();
    };
    let mut text = Vec::new();
    if let Some(mut pipe) = child.stdout.take() {
        let mut part = [0; 1024];
        while let Some(left) = limit.checked_sub(start.elapsed()) {
            let mut fds = [libc::pollfd {
                fd: pipe.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            match poll(&mut fds, left, Rounding::Up) {
                Ok(0) => break,
                Ok(_) => match pipe.read(&mut part) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => text.extend_from_slice(&part[..n]),
                },
                Err(_) => {}
            }
        }
    }
    // Not waited for: a process stuck in the kernel does not even end by this.
    let _ = child.kill();
    String::from_utf8_lossy(&text).into_owned()
}

/// The one line for the log: whom it ended, and who is still there. Empty when nobody was asked.
fn line(notes: &str) -> String {
    let (mut ended, mut left) = (Vec::new(), Vec::new());
    for note in notes.lines() {
        let mut fields = note.split(' ');
        let (Some(what), Some(pid), Some(name)) = (fields.next(), fields.next(), fields.next())
        else {
            continue;
        };
        let who = format!("{name} ({pid})");
        left.retain(|w| *w != who);
        match what {
            "Asked" => left.push(who),
            "Ended" => ended.push(who),
            _ => {}
        }
    }
    let parts: Vec<String> = [("ended", ended), ("still busy:", left)]
        .into_iter()
        .filter(|(_, who)| !who.is_empty())
        .map(|(what, who)| format!("{what} {}", who.join(", ")))
        .collect();
    if parts.is_empty() {
        return String::new();
    }
    format!("volumes-release: {}", parts.join("; "))
}

pub fn release(root: &Root) -> Outcome {
    // Below a fixture root nothing here looks at or signals a process of this machine.
    let said = if root.is_real() {
        line(&listen(
            Command::new("/proc/self/exe").arg("__volumes-release"),
            LIMIT,
        ))
    } else {
        String::new()
    };
    if said.is_empty() {
        super::quiet_exit(0)
    }
    Ok(Reply::text(said))
}

#[cfg(test)]
#[path = "volumes_tests.rs"]
mod volumes_tests;
