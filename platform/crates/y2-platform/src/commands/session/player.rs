//! The image's player as a user of its own: what root does before a start, and where it keeps what
//! the player says at its end. The files themselves are put right by `player-ready`.
// SPDX-License-Identifier: GPL-2.0-only
use super::daemon::Session;
use crate::reply::Failure;
use std::{
    fs::{self, OpenOptions},
    io::{Read, Seek, SeekFrom},
    os::{
        fd::{AsFd, AsRawFd},
        unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    process::{Command, ExitStatus, Stdio},
    time::Duration,
};
use y2p_core::{command, sys, Root};

const READY: &str = "/usr/libexec/y2/player-ready";
/// It turns into the player, so its pid and exit status are the player's.
pub const START: [&str; 2] = ["/usr/sbin/y2-platform", "player-start"];
/// Another start or a stop came between the script's steps.
const PUT_OFF: i32 = 3;
/// `player-start` could not make it the player's user, and never will by trying again.
pub const WRONG_RIGHTS: i32 = 125;
/// The script ends its longest step after 25 s.
const FILES: f64 = 40.0;
const COPIES: f64 = 20.0;
/// How long a player that is ending is waited for.
const OLD_PLAYER: f64 = 10.0;
/// Where its log goes when `/data` takes none.
const MEMORY: &str = "/run/y2/player";
const LOG: &str = "startup-last.jsonl";
/// Its last words are read from the end of the log.
const LAST_WORDS: u64 = 16 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ready {
    Yes,
    /// Its files are not its own: it would not keep its settings.
    Refused,
    Stop,
}

enum Ended {
    Code(Option<i32>),
    Stop,
}

/// `player-ready` with `action`, ended after `limit` seconds or by a stop.
fn script(session: &Session, action: &str, limit: f64) -> Result<Ended, Failure> {
    let mut script = Command::new(session.root.path(READY));
    script
        .arg(action)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    command::new_session(&mut script);
    let mut script = script.spawn()?;
    let over = sys::pidfd_open(script.id() as libc::pid_t)?;
    let woken = session.wait_for(over.as_fd(), limit);
    if let Some(status) = script.try_wait()? {
        return Ok(Ended::Code(status.code()));
    }
    // Its own child ends with it; one that is stuck in the kernel is left.
    let _ = sys::pidfd_send_signal(over.as_fd(), libc::SIGTERM);
    let mut gone = [libc::pollfd {
        fd: over.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    let _ = sys::poll(&mut gone, Duration::from_secs(1), sys::Rounding::Up);
    let _ = sys::pidfd_send_signal(over.as_fd(), libc::SIGKILL);
    let _ = script.try_wait();
    match woken? {
        true => Ok(Ended::Stop),
        false => Ok(Ended::Code(None)),
    }
}

/// Whether process `pid` runs the program at `exec`, also after an update replaced its file.
pub fn runs(root: &Root, pid: i64, exec: &str) -> bool {
    let link = PathBuf::from(format!("/proc/{pid}/exe"));
    let Ok(program) = fs::read_link(&link) else {
        return false;
    };
    let wanted = root.path(exec);
    if program == wanted {
        return true;
    }
    let mut replaced = wanted.into_os_string();
    replaced.push(" (deleted)");
    // A file can have that name too: a replaced one has none left.
    program.as_os_str() == replaced && fs::metadata(&link).is_ok_and(|meta| meta.nlink() == 0)
}

/// The processes that run the program at `exec`: neither its supervisor nor one that only names it.
fn running(root: &Root, exec: &str) -> Vec<i64> {
    let names = fs::read_dir("/proc").into_iter().flatten().flatten();
    names
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .filter(|pid| runs(root, *pid, exec))
        .collect()
}

/// Wait for an old player to be gone.
fn old_player(session: &Session, exec: &str) -> Result<Ready, Failure> {
    let until = session.now() + session.scaled(OLD_PLAYER);
    while !running(&session.root, exec).is_empty() {
        if session.pause(0.1)? {
            return Ok(Ready::Stop);
        }
        if session.now() >= until {
            return Ok(Ready::Refused);
        }
    }
    Ok(Ready::Yes)
}

/// Everything that is done once before the player starts, and again after a refusal.
pub fn ready(session: &Session, exec: &str) -> Result<Ready, Failure> {
    loop {
        match old_player(session, exec)? {
            Ready::Yes => {}
            other => return Ok(other),
        }
        match script(session, "files", FILES)? {
            Ended::Code(Some(0)) => return Ok(Ready::Yes),
            Ended::Code(Some(PUT_OFF)) => {
                if session.pause(1.0)? {
                    return Ok(Ready::Stop);
                }
            }
            Ended::Code(_) => return Ok(Ready::Refused),
            Ended::Stop => return Ok(Ready::Stop),
        }
    }
}

/// Root's files that the player may read; it starts without them too.
pub fn copies(session: &Session) -> Result<(), Failure> {
    script(session, "copies", COPIES).map(drop)
}

/// Make a folder only root writes to. A link or a file in its place is left alone.
pub fn own_folder(path: &Path) -> std::io::Result<()> {
    let link = |path: &Path| fs::symlink_metadata(path).is_ok_and(|meta| meta.is_symlink());
    if path.parent().is_some_and(link) || link(path) {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(path)?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o700))
}

fn new_file(folder: &Path) -> std::io::Result<(fs::File, PathBuf)> {
    own_folder(folder)?;
    let path = folder.join(LOG);
    match fs::remove_file(&path) {
        Err(error) if error.kind() != std::io::ErrorKind::NotFound => return Err(error),
        _ => {}
    }
    let file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .custom_flags(libc::O_NOFOLLOW)
        .open(&path)?;
    Ok((file, path))
}

/// The log of this start, new, in root's folder `logs`; in memory when `/data` is full or
/// read-only. The player also starts without one.
pub fn startup_log(root: &Root, logs: &str) -> (Stdio, Option<PathBuf>) {
    let memory = root.path(MEMORY);
    if own_folder(&memory).is_ok() {
        let _ = fs::remove_file(memory.join(LOG));
    }
    match new_file(&root.path(logs)).or_else(|_| new_file(&memory)) {
        Ok((file, path)) => (file.into(), Some(path)),
        Err(_) => (Stdio::null(), None),
    }
}

/// Why the player does not run.
pub struct Why {
    pub refused: bool,
    pub status: Option<ExitStatus>,
    /// The log of its last start.
    pub log: Option<PathBuf>,
}

fn last_words(log: &Path) -> Option<serde_json::Value> {
    let mut file = fs::File::open(log).ok()?;
    let from = file.metadata().ok()?.len().saturating_sub(LAST_WORDS);
    file.seek(SeekFrom::Start(from)).ok()?;
    let mut end = Vec::new();
    file.read_to_end(&mut end).ok()?;
    let line = end.trim_ascii_end().rsplit(|b| *b == b'\n').next()?;
    let record: serde_json::Value = serde_json::from_slice(line).ok()?;
    (record["event"] == "fatal").then_some(record)
}

/// Two lines of 28 columns, folded as init's rescue screen does.
fn fold(text: &str) -> String {
    const WIDTH: usize = 28;
    let mut lines: Vec<String> = Vec::new();
    let mut rest: Vec<char> = text.chars().collect();
    while rest.len() > WIDTH {
        let space = rest[..WIDTH].iter().rposition(|c| *c == ' ');
        let tail = rest.split_off(space.map_or(WIDTH, |at| at + 1));
        lines.push(rest.iter().collect::<String>().trim_end().to_owned());
        rest = tail;
    }
    lines.push(rest.iter().collect::<String>().trim_end().to_owned());
    if lines.len() > 2 {
        lines.truncate(2);
        let cut: String = lines[1].chars().take(WIDTH - 1).collect();
        lines[1] = cut + ")";
    }
    lines.join("\n")
}

/// The reason and the error on the failure screen.
pub fn explain(why: &Why) -> (&'static str, String) {
    if why.refused {
        return ("Settings not ready.", "Nothing was deleted.".into());
    }
    let (kind, code) = why.status.map_or(("ended", None), super::running::describe);
    let mut reason = match code {
        Some(WRONG_RIGHTS) if kind == "exited" => "The app could not start.",
        _ => "The app stopped 5 times.",
    };
    let mut error = match (kind, code) {
        ("signalled", Some(signal)) => format!("signal {signal}"),
        (_, Some(code)) => format!("exit {code}"),
        (_, None) => "how is not known".into(),
    };
    if let Some(record) = why.log.as_deref().and_then(last_words) {
        if record["reason"] == "screen" {
            reason = "No picture after 5 tries.";
        }
        if let Some(message) = record["message"].as_str() {
            error = message.replace(char::is_control, " ");
        }
    }
    (reason, fold(&format!("({error})")))
}
