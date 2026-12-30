//! An update that never passes its health check: the restart into the previous system.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::commands::power::daemon::SOCKET;
use crate::testing::{ok, Fixture};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::MetadataExt, net::UnixListener};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use y2p_core::clock::Manual;

const SECOND: u64 = 1_000_000_000;

const GRANTED: &str =
    "{\"ok\": true, \"result\": {\"schema\": 1, \"id\": \"y\", \"boot_id\": \"boot-a\", \
                  \"state\": \"ShutdownPending\", \"action\": \"reboot\", \"reason\": \"update\", \
                  \"requested_monotonic_ns\": 1, \"deadline_monotonic_ns\": 2, \"client\": null, \
                  \"acknowledgement\": null, \"failure\": null}}\n";

/// The first start of an update whose 180 s are over, and what reached the power daemon.
struct Failed {
    fixture: Fixture,
    clock: Arc<Manual>,
    asked: mpsc::Receiver<String>,
}

fn failed() -> Failed {
    failed_with(GRANTED)
}

/// With what the power daemon answers.
fn failed_with(answer: &'static str) -> Failed {
    let clock = Arc::new(Manual::at(50 * SECOND, 0));
    let core = |action: &[&str]| {
        let argv = [&["/usr/sbin/y2-update-core"], action].concat();
        ok(&argv, r#"{"state": "RollbackPending"}"#)
    };
    let answers = vec![core(&["rollback", "health"]), core(&["prepare"])];
    let fixture = Fixture::new()
        .with_answers(answers)
        .with_clock(clock.clone());
    fixture
        .put("/proc/sys/kernel/random/boot_id", "boot-a\n")
        .put("/run/y2/health-debug.json", r#"{"printk": "4 4 1 7"}"#)
        .put("/proc/sys/kernel/printk", "7\n")
        .put_json(
            "/data/updates/state.json",
            &json!({"schema": 2, "state": "PendingHealth"}),
        );
    let listener = UnixListener::bind(fixture.path(SOCKET)).unwrap();
    let (tell, asked) = mpsc::channel();
    std::thread::spawn(move || {
        for stream in listener.incoming().map_while(std::result::Result::ok) {
            let mut line = String::new();
            let _ = BufReader::new(&stream).read_line(&mut line);
            let _ = (&stream).write_all(answer.as_bytes());
            let _ = tell.send(line);
        }
    });
    assert_eq!(
        health_ack(&fixture.root).ok().unwrap()["state"],
        json!("PendingHealth")
    );
    clock.advance(180 * SECOND);
    Failed {
        fixture,
        clock,
        asked,
    }
}

impl Failed {
    /// One pass of the service; the core's journal says what the core answered.
    fn pass(&self) -> Value {
        let answer = health_ack(&self.fixture.root).ok().unwrap();
        self.journal("health");
        answer
    }

    fn journal(&self, by: &str) {
        self.fixture.put_json(
            "/data/updates/state.json",
            &json!({"schema": 2, "state": "RollbackPending", "by": by}),
        );
    }

    fn restart(&self) -> Option<String> {
        self.asked.recv_timeout(Duration::from_millis(300)).ok()
    }

    fn awake(&self, reason: &str) {
        self.fixture
            .put_json("/run/y2/awake.json", &json!({"reason": reason}));
    }

    /// A living process holds the flock of `path`.
    fn locked(&self, path: &str) {
        self.fixture.put(path, "");
        let meta = std::fs::metadata(self.fixture.path(path)).unwrap();
        let (dev, inode) = (meta.dev(), meta.ino());
        let (major, minor) = (libc::major(dev), libc::minor(dev));
        self.fixture.put(
            "/proc/locks",
            &format!("1: FLOCK  ADVISORY  WRITE 77 {major:02x}:{minor:02x}:{inode} 0 EOF\n"),
        );
    }
}

const RESTART: &str = "{\"action\":\"reboot\",\"reason\":\"update\"}\n";

#[test]
fn a_failed_update_restarts_at_once_when_nothing_plays() {
    for reason in ["retry_wait", "requested", "screen_on", "headset_pause"] {
        let player = failed();
        player.awake(reason);
        assert_eq!(player.pass()["state"], json!("RollbackPending"));
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{reason}");
        // The guard of the start ends: no reset by the watchdog beside the restart.
        assert!(!player.fixture.exists("/run/y2/health-debug.json"));
        assert_eq!(
            player
                .fixture
                .root
                .read("/proc/sys/kernel/printk")
                .as_deref(),
            Some("4 4 1 7")
        );
    }
}

#[test]
fn sound_and_work_put_the_restart_off_for_ten_minutes_at_most() {
    for reason in ["playing", "busy"] {
        let player = failed();
        player.awake(reason);
        assert_eq!(player.pass()["reason"], json!("player_in_use"));
        assert!(!player.fixture.exists("/run/y2/health-debug.json"));
        player.clock.advance(599 * SECOND);
        assert_eq!(player.pass()["reason"], json!("player_in_use"));
        assert_eq!(player.restart(), None, "{reason}");
        player.clock.advance(SECOND);
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{reason}");
    }
    // It follows the pause, not the ten minutes.
    let player = failed();
    player.awake("playing");
    player.pass();
    player.clock.advance(30 * SECOND);
    player.awake("recent_activity");
    player.pass();
    assert_eq!(player.restart().as_deref(), Some(RESTART));
}

#[test]
fn a_write_or_a_computer_puts_the_restart_off_for_as_long_as_it_lasts() {
    for (path, reason) in [
        ("/run/y2/media.lock", "storage_in_use"),
        ("/run/y2/internal-media.lock", "storage_in_use"),
        ("/data/system/platform/.maintenance.lock", "storage_in_use"),
    ] {
        let player = failed();
        player.locked(path);
        assert_eq!(player.pass()["reason"], json!(reason), "{path}");
        player.clock.advance(7200 * SECOND);
        assert_eq!(player.pass()["reason"], json!(reason), "{path}");
        assert_eq!(player.restart(), None, "{path}");
        player.fixture.put("/proc/locks", "");
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{path}");
    }
    for (path, there, gone) in [
        (
            "/sys/class/udc/musb/state",
            "configured\n",
            "not attached\n",
        ),
        ("/run/y2/sd-lent.json", "{}", ""),
    ] {
        let player = failed();
        player.fixture.put(path, there);
        assert_eq!(
            player.pass()["reason"],
            json!("computer_connected"),
            "{path}"
        );
        player.clock.advance(7200 * SECOND);
        player.pass();
        assert_eq!(player.restart(), None, "{path}");
        let _ = match gone {
            "" => player.fixture.remove(path),
            gone => player.fixture.put(path, gone),
        };
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{path}");
    }
}

/// The owner's switch turns off instead; the next press of Power goes on.
#[test]
fn the_owners_switch_turns_off_instead() {
    let player = failed();
    player
        .fixture
        .put_json("/data/updates/restart.json", &json!({"mode": "poweroff"}));
    player.pass();
    let asked = player.restart().unwrap();
    assert!(asked.contains("\"poweroff\""), "{asked}");
}

/// Only the boot whose check failed restarts by itself: never the start after it, and never
/// beside the owner's own way back.
#[test]
fn another_boot_and_the_owners_way_back_are_left_alone() {
    let player = failed();
    player.journal("owner");
    health_ack(&player.fixture.root).ok().unwrap();
    assert_eq!(player.restart(), None);
    player.journal("health");
    player
        .fixture
        .put("/proc/sys/kernel/random/boot_id", "boot-b\n");
    let answer = health_ack(&player.fixture.root).ok().unwrap();
    assert_eq!(answer["state"], json!("RollbackPending"));
    assert_eq!(player.restart(), None);
}

/// The battery ends first: its shutdown stays, and nothing is asked twice in one pass.
#[test]
fn a_shutdown_for_the_battery_goes_first() {
    let player =
        failed_with("{\"ok\": false, \"error\": \"different_shutdown_already_pending\"}\n");
    let refused = health_ack(&player.fixture.root).unwrap_err().text();
    assert_eq!(refused, "different_shutdown_already_pending");
    assert_eq!(player.restart().as_deref(), Some(RESTART));
    assert_eq!(player.restart(), None);
}
