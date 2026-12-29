//! The default home failed at every start: the "Couldn't Start" screen instead of a stale lit
//! picture (#49), an error report saved where USB reaches it, a new try when the SD card changes (a
//! file on it can be the cause), and after ten minutes a power-off on battery.
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    daemon::{Record, Session},
    front,
};
use crate::{commands::service::update, reply::Failure};
use std::process::{Child, Command, Stdio};
use y2p_core::{command, sys, Root};

const SCREEN: &str = "/usr/libexec/reborn-splash";
const PLATFORM: &str = "/usr/sbin/y2-platform";
const CARD: &str = "/sys/block/mmcblk1";
const LOOK: f64 = 5.0;
const LIGHT_SECONDS: u32 = 600;

#[derive(PartialEq, Eq)]
pub enum Failed {
    /// The card changed: the home gets a new budget.
    Again,
    Stop,
}

struct Screen(Option<Child>);

impl Screen {
    fn show(root: &Root) -> Self {
        let child = Command::new(root.path(SCREEN))
            .arg("--failed")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn();
        Self(child.ok())
    }

    /// It turns the light off on its way out.
    fn end(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = sys::kill(child.id() as libc::pid_t, libc::SIGTERM);
            let _ = child.wait();
        }
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.end();
    }
}

/// Once a boot, onto Internal Storage or else the SD card. `report save` answers `saved: false`
/// (exit 0) where that storage is not mounted.
fn save_report(root: &Root) {
    let marker = root.path("/run/y2/session-report-saved");
    if marker.exists() || std::fs::write(&marker, "").is_err() {
        return;
    }
    let root = root.clone();
    std::thread::spawn(move || {
        for to in ["internal", "sd"] {
            let argv = [PLATFORM, "report", "save", "--to", to, "--topic", "crash"];
            let answer = command::run(&root, &argv, 120.0);
            let saved = answer
                .output
                .is_some_and(|text| text.replace(' ', "").contains("\"saved\":true"));
            if saved {
                break;
            }
        }
    });
}

fn give_up(session: &Session, action: Option<&str>) {
    session.record(&Record {
        event: "restart_budget_exhausted",
        program: None,
        status: None,
        attempts: Some(5),
        action,
    });
}

pub fn show(session: &Session) -> Result<Failed, Failure> {
    let root = &session.root;
    give_up(session, None);
    // Before the screen: a card changed from the moment it shows counts.
    let card = root.path(CARD).exists();
    let mut screen = Screen::show(root);
    save_report(root);
    let mut waited = 0;
    while root.path(CARD).exists() == card {
        if session.pause(LOOK)? || session.shutting_down() {
            return Ok(Failed::Stop);
        }
        waited += LOOK as u32;
        if waited != LIGHT_SECONDS {
            continue;
        }
        screen.end();
        front::light(root, false);
        // An update waiting for its health check restores itself (180 s): never power off under it.
        let discharging = root
            .read("/sys/class/power_supply/BAT0/status")
            .is_some_and(|status| status.trim() == "Discharging");
        if discharging && update::journal_state(root) != update::JournalState::PendingHealth {
            give_up(session, Some("poweroff"));
            let argv = [PLATFORM, "shutdown", "poweroff", "--reason", "service"];
            let _ = command::run(root, &argv, 5.0);
        }
    }
    session.record(&Record {
        event: "card_changed",
        program: None,
        status: None,
        attempts: None,
        action: None,
    });
    Ok(Failed::Again)
}
