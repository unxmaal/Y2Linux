//! What the daemon runs when.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::{process_signals, Fixture};
use serde_json::json;
use std::{
    sync::{Arc, Mutex},
    thread,
    time::Duration,
};

pub(super) struct Boot(pub(super) Mutex<f64>);
impl y2p_core::clock::Clock for Boot {
    fn monotonic_ns(&self) -> u64 {
        self.boottime_ns()
    }
    fn boottime_ns(&self) -> u64 {
        (*self.0.lock().unwrap() * 1e9) as u64
    }
}

pub(super) const WIFI: &str = "/sys/class/net/wlan0/operstate";

pub(super) fn player(clock: &Arc<Boot>) -> Fixture {
    let fixture = Fixture::new().with_clock(clock.clone());
    fixture.mkdir("/data/network").mkdir("/run/y2");
    fixture.put(CLIENT[0], "").put(DAEMON, "").put(WIFI, "up\n");
    fixture.put(OWNER_KEYS, "ssh-ed25519 AAAA owner\n");
    fixture
}
pub(super) fn clock() -> Arc<Boot> {
    Arc::new(Boot(Mutex::new(100.0)))
}
/// A stand-in program that stays.
fn stays(
    _: &str,
    _: &[&str],
    _: &[(&str, &str)],
    _: Option<u32>,
    _: Option<Alone>,
) -> Result<Child, Failure> {
    spawn("/bin/sleep", &["60"], &[], None, None)
}
fn ends(
    _: &str,
    _: &[&str],
    _: &[(&str, &str)],
    _: Option<u32>,
    _: Option<Alone>,
) -> Result<Child, Failure> {
    spawn("/bin/true", &[], &[], None, None)
}
fn daemon(root: &Root, start: Start) -> Daemon<'_> {
    Daemon {
        root,
        start,
        tailscaled: None,
        ssh: None,
        lost: None,
    }
}

#[test]
fn the_programs_run_only_while_it_is_on_and_wifi_is_up() {
    let _signals = process_signals();
    let time = clock();
    let fixture = player(&time);
    let mut daemon = daemon(&fixture.root, stays);
    assert_eq!(daemon.tick().unwrap(), None);
    fixture.put_json(TIMED, &json!({"until": 400.0}));
    fixture.put(WIFI, "down\n");
    assert_eq!(daemon.tick().unwrap(), Some(60.0));
    assert!(daemon.tailscaled.is_none() && daemon.ssh.is_none());
    fixture.put(WIFI, "up\n");
    daemon.tick().unwrap();
    assert!(daemon.tailscaled.is_some() && daemon.ssh.is_some());
    // Another access point: they stay for a moment, then go.
    fixture.put(WIFI, "dormant\n");
    assert_eq!(daemon.tick().unwrap(), Some(GRACE));
    assert!(daemon.tailscaled.is_some());
    *time.0.lock().unwrap() = 121.0;
    daemon.tick().unwrap();
    assert!(daemon.tailscaled.is_none() && daemon.ssh.is_none());
    fixture.put(WIFI, "up\n");
    *time.0.lock().unwrap() = 370.0;
    assert_eq!(daemon.tick().unwrap(), Some(30.0));
    assert!(daemon.tailscaled.is_some());
    *time.0.lock().unwrap() = 400.0;
    assert_eq!(daemon.tick().unwrap(), None);
    daemon.stop();
    assert!(daemon.tailscaled.is_none());
}

#[test]
fn without_an_owner_key_nothing_listens() {
    let _signals = process_signals();
    let fixture = player(&clock());
    fixture.put(OWNER_KEYS, "").put(ALWAYS, "{}");
    let mut daemon = daemon(&fixture.root, stays);
    daemon.tick().unwrap();
    assert!(daemon.tailscaled.is_some() && daemon.ssh.is_none());
    daemon.stop();
    // Key only, and only on the address tailscaled leads to.
    assert!(SSH_ARGS.contains(" -s -g "));
    assert!(SSH_ARGS.contains(" -p 127.0.0.1:22 "));
    assert!(DAEMON_ARGS
        .iter()
        .filter(|a| a.contains("1055"))
        .all(|a| a.contains("=127.0.0.1:")));
}

#[test]
fn a_program_that_ends_is_left_to_the_supervisor() {
    let _signals = process_signals();
    let fixture = player(&clock());
    fixture.put(ALWAYS, "{}");
    let mut daemon = daemon(&fixture.root, ends);
    daemon.tick().unwrap();
    thread::sleep(Duration::from_millis(300));
    assert_eq!(
        daemon.tick().unwrap_err().message(),
        "tailnet_program_exited"
    );
    daemon.stop();
}
