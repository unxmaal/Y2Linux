//! `tailnet-daemon`: the player in the owner's Tailscale network while that is switched on
//! (`tailnet`, switch.rs) and Wi-Fi is up. tailscaled runs without a network device of its own: the
//! player's programs use its proxy on 127.0.0.1:1055, and it leads to an SSH listener on 127.0.0.1:22.
//! Neither keeps Wi-Fi or the player on.
// SPDX-License-Identifier: GPL-2.0-only
use super::alone::Alone;
use super::ssh::{
    spawn, stop,
    wake::{AddressEvents, Signals, RUNNING},
    DROPBEAR,
};
use crate::reply::{private_directory, At, Failure, Outcome, Reply};
use serde::{Deserialize, Serialize};
use std::{
    fs,
    os::{
        fd::AsRawFd,
        unix::fs::{chown, DirBuilderExt},
    },
    path::Path,
    process::Child,
    sync::atomic::Ordering,
};
use y2p_core::Root;

pub mod switch;

/// Where the two programs are, for all of this file.
macro_rules! program {
    ($name:literal) => {
        concat!("/usr/sbin/", $name)
    };
}
const DAEMON: &str = program!("tailscaled");
const CLIENT: [&str; 2] = [program!("tailscale"), "--socket=/run/y2-tailnet/api"];
/// tailscaled's own user and group, in no other group (y2-tailscale.mk names them).
const USER: u32 = 989;
/// Its socket: only it and root get in. Not below /run/y2, which it may not pass.
const RUN: &str = "/run/y2-tailnet";
/// All that tailscaled sees besides the system: name servers, its socket and its login.
const VIEW: [&str; 5] = ["/dev", "/proc", "/run/resolv", RUN, HOME];
/// The login, tailscaled's own. Not below /data/network, which it may not pass.
const HOME: &str = "/data/tailnet";
/// On until switched off.
const ALWAYS: &str = "/data/network/tailnet";
/// On until a time of this boot; a restart ends it.
const TIMED: &str = "/run/y2/tailnet.json";
const LOCK: &str = "/run/y2/tailnet.lock";
const OWNER_KEYS: &str = "/root/.ssh/authorized_keys";
/// Wi-Fi may be gone this long (another access point) before the programs stop.
const GRACE: f64 = 20.0;

const DAEMON_ARGS: [&str; 6] = [
    "--tun=userspace-networking",
    "--statedir=/data/tailnet",
    "--socket=/run/y2-tailnet/api",
    "--port=0",
    "--socks5-server=127.0.0.1:1055",
    "--outbound-http-proxy-listen=127.0.0.1:1055",
];
const DAEMON_ENV: [(&str, &str); 2] = [("GOMEMLIMIT", "40MiB"), ("TS_NO_LOGS_NO_SUPPORT", "true")];
/// The USB listener's rules (ssh.rs): the owner's key, no password, no forwarding.
const SSH_ARGS: &str =
    "-F -E -R -s -g -j -k -p 127.0.0.1:22 -P /run/y2/tailnet-ssh.pid -K 10 -I 600";

#[derive(Serialize, Deserialize)]
struct Timed {
    until: f64,
}

fn now(root: &Root) -> f64 {
    root.clock().boottime_ns() as f64 / 1e9
}

#[derive(Debug, PartialEq, Clone, Copy)]
enum Choice {
    Off,
    On,
    /// For so many seconds more.
    For(f64),
}

fn choice(root: &Root) -> Choice {
    let timed = root.read(TIMED);
    match timed.and_then(|text| serde_json::from_str::<Timed>(&text).ok()) {
        Some(timed) if timed.until > now(root) => Choice::For(timed.until - now(root)),
        None if root.path(ALWAYS).exists() => Choice::On,
        _ => Choice::Off,
    }
}

fn wifi_up(root: &Root) -> bool {
    root.read("/sys/class/net/wlan0/operstate")
        .is_some_and(|state| state.trim() == "up")
}

fn installed(root: &Root) -> bool {
    root.path(DAEMON).is_file() && root.path(CLIENT[0]).is_file()
}

fn owner_key(root: &Root) -> bool {
    root.read(OWNER_KEYS).is_some_and(|keys| !keys.is_empty())
}

/// The program, its arguments and environment, who it ends with, and what else it may be.
type Start =
    fn(&str, &[&str], &[(&str, &str)], Option<u32>, Option<Alone>) -> Result<Child, Failure>;

struct Daemon<'a> {
    root: &'a Root,
    start: Start,
    tailscaled: Option<Child>,
    ssh: Option<Child>,
    lost: Option<f64>,
}

impl Daemon<'_> {
    /// One look at the switch, Wi-Fi and the programs; the seconds until the next, none when it is off.
    fn tick(&mut self) -> Result<Option<f64>, Failure> {
        let next = match choice(self.root) {
            Choice::Off => return Ok(None),
            Choice::On => 60.0,
            Choice::For(left) => left.min(60.0),
        };
        for child in [&mut self.tailscaled, &mut self.ssh].into_iter().flatten() {
            if matches!(child.try_wait(), Ok(Some(_))) {
                return Err(Failure::raised("RuntimeError", "tailnet_program_exited"));
            }
        }
        if !wifi_up(self.root) {
            if self.tailscaled.is_none() {
                return Ok(Some(next));
            }
            let since = *self.lost.get_or_insert(now(self.root));
            let left = since + GRACE - now(self.root);
            if left > 0.0 {
                return Ok(Some(next.min(left)));
            }
            self.stop();
            return Ok(Some(next));
        }
        self.lost = None;
        // Killed itself, it leaves no listener behind that nobody can switch off.
        let me = Some(std::process::id());
        if self.tailscaled.is_none() {
            let folders: &[&str] = if self.root.is_real() { &VIEW } else { &[] };
            let alone = Alone::new(USER, folders).at(Path::new("/run/y2/view"))?;
            let child = (self.start)(DAEMON, &DAEMON_ARGS, &DAEMON_ENV, me, Some(alone))?;
            // Short of memory, it goes before the music does.
            let _ = fs::write(format!("/proc/{}/oom_score_adj", child.id()), "800");
            self.tailscaled = Some(child);
        }
        if self.ssh.is_none() && owner_key(self.root) {
            self.ssh = Some((self.start)(
                DROPBEAR,
                &SSH_ARGS.split(' ').collect::<Vec<_>>(),
                &[],
                me,
                None,
            )?);
        }
        Ok(Some(next))
    }

    fn stop(&mut self) {
        for mut child in [self.ssh.take(), self.tailscaled.take()]
            .into_iter()
            .flatten()
        {
            stop(&mut child);
        }
        self.lost = None;
    }
}

/// tailscaled's two folders, for it and root alone.
fn folders(root: &Root) -> Result<(), Failure> {
    for name in [HOME, RUN] {
        let path = root.path(name);
        private_directory(&path)?;
        if root.is_real() {
            chown(&path, Some(USER), Some(USER)).at(&path)?;
        }
    }
    // Made with the first lease otherwise (network.rs).
    let resolver = root.path("/run/resolv");
    let mut folder = fs::DirBuilder::new();
    folder
        .recursive(true)
        .mode(0o755)
        .create(&resolver)
        .at(&resolver)
}

/// `y2-platform tailnet-daemon`: until it is switched off or SIGTERM (exit 0, nothing printed).
pub fn serve(root: &Root) -> Outcome {
    let path = root.path(LOCK);
    let Some(lock) = y2p_core::lock::try_exclusive(&path).at(&path)? else {
        // It runs already.
        return Ok(Reply::text(String::new()));
    };
    if !installed(root) {
        return Ok(Reply::text(String::new()));
    }
    folders(root)?;
    RUNNING.store(true, Ordering::SeqCst);
    let (wake_read, wake_write) = y2p_core::sys::pipe(libc::O_NONBLOCK).map_err(Failure::from)?;
    let signals = Signals::install(wake_write.as_raw_fd());
    let mut events = AddressEvents::new("wlan0");
    let mut daemon = Daemon {
        root,
        start: spawn,
        tailscaled: None,
        ssh: None,
        lost: None,
    };
    let result = loop {
        if !RUNNING.load(Ordering::SeqCst) {
            break Ok(());
        }
        match daemon.tick() {
            Ok(Some(seconds)) => events.wait(seconds, wake_read.as_raw_fd()),
            Ok(None) => {
                daemon.stop();
                // Switched on again while the programs ended: that call saw a daemon and left it at that.
                if choice(root) == Choice::Off {
                    break Ok(());
                }
                continue;
            }
            Err(error) => break Err(error),
        };
    };
    daemon.stop();
    signals.restore();
    drop((wake_read, wake_write, lock));
    result.map(|()| Reply::text(String::new()))
}

#[cfg(test)]
#[path = "tailnet_tests.rs"]
mod tests;
