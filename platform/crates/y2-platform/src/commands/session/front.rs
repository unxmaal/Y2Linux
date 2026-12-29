//! What the session writes for the rest of the platform, and the panel's light.
// SPDX-License-Identifier: GPL-2.0-only
use super::{catalog::Entry, server};
use crate::reply::{atomic_json, unlink_missing_ok, Failure};
use serde::Serialize;
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    time::Duration,
};
use y2p_contract::programs::Front;
use y2p_core::{front, front::ProcessIdentity, Root};

const LIGHT: &str = "/sys/class/backlight/y2-backlight/bl_power";
const SPLASH: &str = "/run/reborn-splash/control.sock";
pub const READY: &str = "/run/y2/application-ready.json";

/// The panel's light; best effort (the program shows on without it).
pub fn light(root: &Root, on: bool) {
    let _ = std::fs::write(root.path(LIGHT), if on { "0\n" } else { "4\n" });
}

pub fn publish(
    root: &Root,
    entry: &Entry,
    program: ProcessIdentity,
    session: ProcessIdentity,
) -> Result<(), Failure> {
    let control = entry.manifest.control.clone();
    let record = Front {
        schema: 1,
        id: entry.id().to_owned(),
        role: entry.manifest.role,
        exec: entry.exec(),
        program,
        client: if entry.managed() { session } else { program },
        session,
        control: control
            .filter(|_| !entry.managed())
            .unwrap_or_else(|| server::SOCKET.into()),
    };
    atomic_json(&root.path(front::RECORD), &record, false)
}

pub fn withdraw(root: &Root) -> Result<(), Failure> {
    unlink_missing_ok(&root.path(front::RECORD))
}

/// A process of this machine (never a fixture's /proc: the session starts real ones).
pub fn living(pid: i64) -> Option<ProcessIdentity> {
    front::live(&Root::new("/"), pid)
}

/// Whether the recorded program still runs.
pub fn running(root: &Root) -> bool {
    front::record(root).is_some_and(|r| living(r.program.pid) == Some(r.program))
}

/// `application-ready.json` as Reborn writes it for itself.
#[derive(Serialize)]
struct Ready {
    schema: u32,
    boot_id: Option<String>,
    pid: i64,
    start_ticks: i64,
    first_frame: bool,
    monotonic_s: f64,
}

/// The program drew its first frame: the start is complete.
pub fn drawn(root: &Root, program: ProcessIdentity) -> Result<(), Failure> {
    let ready = Ready {
        schema: 1,
        boot_id: root.boot_id(),
        pid: program.pid,
        start_ticks: program.start_ticks,
        first_frame: true,
        monotonic_s: root.clock().monotonic(),
    };
    atomic_json(&root.path(READY), &ready, false)
}

/// Take the display from the boot screen for a program that does not do it itself, with the light
/// off until the program has drawn. Nothing to do once the boot screen is gone.
pub fn end_boot_screen(root: &Root) {
    let Ok(mut splash) = UnixStream::connect(root.path(SPLASH)) else {
        return;
    };
    let wait = Some(Duration::from_secs(3));
    let _ = splash.set_read_timeout(wait);
    let _ = splash.set_write_timeout(wait);
    let mut answer = [0u8; 11];
    let released = splash.write_all(b"READY 1\n").is_ok()
        && splash.read_exact(&mut answer).is_ok()
        && &answer == b"RELEASED 1\n";
    light(root, false);
    if released && splash.write_all(b"PRESENTED 1\n").is_ok() {
        // It closes the connection once it has let go of the display.
        let _ = splash.read(&mut answer);
    }
}
