//! The default home failed at every start, or was refused one: the "Couldn't Start" screen instead of
//! a stale lit picture (#49), an error report saved where USB reaches it, a new try when the SD card
//! changes (a file on it can be the cause), and after ten minutes on battery a power-off.
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    daemon::{Record, Session},
    front,
    player::{explain, Why},
};
use crate::{commands::service::update, reply::Failure};
use std::{
    fs,
    process::{Child, Command, Stdio},
    thread::JoinHandle,
    time::Duration,
};
use y2p_core::{command, sys, Root};

const SCREEN: &str = "/usr/libexec/reborn-splash";
/// It shows the text in `TEXT` until it is ended, and leaves the light on.
const TEXT_SCREEN: &str = "/usr/libexec/y2-recovery-ui";
const TEXT: &str = "/run/y2/recovery-screen";
/// A bar the text screen would draw.
const PROGRESS: &str = "/run/y2/recovery-progress";
const PLATFORM: &str = "/usr/sbin/y2-platform";
const CARD: &str = "/sys/block/mmcblk1";
/// Where this boot's report went; there only once a storage has taken it.
const SAVED: &str = "/run/y2/session-report-saved";
const LOOK: f64 = 5.0;
const LIGHT_SECONDS: u32 = 600;

#[derive(PartialEq, Eq)]
pub enum Failed {
    /// The card changed: the home gets a new budget.
    Again,
    Stop,
}

pub fn card(root: &Root) -> bool {
    root.path(CARD).exists()
}

struct Screen {
    root: Root,
    child: Option<Child>,
    text: bool,
}

impl Screen {
    fn show(root: &Root) -> Self {
        let mut screen = Self {
            root: root.clone(),
            child: None,
            text: root.path(TEXT_SCREEN).exists(),
        };
        if screen.text {
            // The boot screen still holds the display if no program ever showed a picture.
            let _ = command::run(root, &["killall", "reborn-splash"], 2.0);
            screen.child = start(root, TEXT_SCREEN, &[]);
        }
        screen.or_old_one();
        screen
    }

    /// The text screen gives up without the display: then the old one, which has no words.
    fn or_old_one(&mut self) {
        let runs = |child: &mut Child| matches!(child.try_wait(), Ok(None));
        if self.text && !self.child.as_mut().is_some_and(runs) {
            self.text = false;
            self.child = None;
        }
        if !self.text && self.child.is_none() {
            self.child = start(&self.root, SCREEN, &["--failed"]);
        }
    }

    /// A stop right after the start can be lost, so it is asked again, then killed. One stuck in the
    /// kernel outlives that too, and is left behind.
    fn end(&mut self) {
        if let Some(mut child) = self.child.take() {
            let pid = child.id() as libc::pid_t;
            for look in 0..60 {
                if !matches!(child.try_wait(), Ok(None)) {
                    break;
                }
                match look {
                    0 | 20 => drop(sys::kill(pid, libc::SIGTERM)),
                    40 => drop(sys::kill(pid, libc::SIGKILL)),
                    _ => {}
                }
                std::thread::sleep(Duration::from_millis(if look == 0 { 5 } else { 50 }));
            }
            if self.text {
                front::light(&self.root, false);
            }
        }
        let _ = fs::remove_file(self.root.path(TEXT));
    }
}

impl Drop for Screen {
    fn drop(&mut self) {
        self.end();
    }
}

fn start(root: &Root, program: &str, args: &[&str]) -> Option<Child> {
    let mut screen = Command::new(root.path(program));
    screen
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    screen.spawn().ok()
}

/// One report a boot, onto Internal Storage or else the SD card; tried again after a change of the card
/// while neither has taken it. `report save` answers `saved: false` (exit 0) where that storage is not
/// mounted. In the background: the screen shows at once and a stop is not held up.
pub struct Report {
    root: Root,
    saver: Option<JoinHandle<()>>,
}

impl Report {
    pub fn new(root: &Root) -> Self {
        Self {
            root: root.clone(),
            saver: None,
        }
    }

    fn saving(&self) -> bool {
        self.saver.as_ref().is_some_and(|s| !s.is_finished())
    }

    fn save(&mut self) {
        if self.saving() || self.root.read(SAVED).is_some() {
            return;
        }
        let root = self.root.clone();
        self.saver = Some(std::thread::spawn(move || {
            for to in ["internal", "sd"] {
                let argv = [PLATFORM, "report", "save", "--to", to, "--topic", "crash"];
                let answer = command::run(&root, &argv, 120.0);
                let saved = answer
                    .output
                    .is_some_and(|text| text.replace(' ', "").contains("\"saved\":true"));
                if saved {
                    let _ = fs::write(root.path(SAVED), to);
                    break;
                }
            }
        }));
    }

    fn line(&self) -> &'static str {
        if self.saving() {
            return "Saving a report...";
        }
        match self.root.read(SAVED).as_deref() {
            Some("internal") => "Report: Internal Storage",
            Some("sd") => "Report: SD card",
            _ => "No report could be saved.",
        }
    }
}

fn write_text(root: &Root, (reason, error): &(&str, String), report: &str) {
    let text =
        format!("Couldn't Start (R1)\n{reason}\n{error}\n{report}\nConnect to a computer.\n");
    let part = root.path(&format!("{TEXT}.tmp"));
    if fs::write(&part, text).is_ok() {
        let _ = fs::rename(&part, root.path(TEXT));
    }
}

fn give_up(session: &Session, refused: bool, action: Option<&str>) {
    session.record(&Record {
        event: if refused {
            "start_refused"
        } else {
            "restart_budget_exhausted"
        },
        program: None,
        status: None,
        attempts: (!refused).then_some(5),
        action,
    });
}

/// Until the card is another than when the last start failed.
pub fn show(session: &mut Session, why: &Why) -> Result<Failed, Failure> {
    let root = &session.root.clone();
    give_up(session, why.refused, None);
    let said = explain(why);
    session.report.save();
    let mut report = session.report.line();
    let _ = fs::remove_file(root.path(PROGRESS));
    write_text(root, &said, report);
    let mut screen = Screen::show(root);
    let (mut waited, mut battery) = (0, 0);
    while card(root) == session.card {
        if session.pause(LOOK)? || session.shutting_down() {
            return Ok(Failed::Stop);
        }
        waited += LOOK as u32;
        if waited < LIGHT_SECONDS {
            screen.or_old_one();
            if session.report.line() != report {
                report = session.report.line();
                write_text(root, &said, report);
            }
        } else if waited == LIGHT_SECONDS {
            screen.end();
            front::light(root, false);
        }
        // Ten minutes on battery, however long a cable was in before.
        let discharging = root
            .read("/sys/class/power_supply/BAT0/status")
            .is_some_and(|status| status.trim() == "Discharging");
        battery = if discharging {
            battery + LOOK as u32
        } else {
            0
        };
        // An update waiting for its health check restores itself (180 s): never power off under it.
        if battery >= LIGHT_SECONDS
            && update::journal_state(root) != update::JournalState::PendingHealth
        {
            battery = 0;
            give_up(session, why.refused, Some("poweroff"));
            let argv = [PLATFORM, "shutdown", "poweroff", "--reason", "service"];
            let _ = command::run(root, &argv, 5.0);
        }
    }
    drop(screen);
    session.card = card(root);
    session.record(&Record {
        event: "card_changed",
        program: None,
        status: None,
        attempts: None,
        action: None,
    });
    Ok(Failed::Again)
}
