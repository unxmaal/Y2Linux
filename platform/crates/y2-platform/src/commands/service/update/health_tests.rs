//! An update that never passes its health check: the restart into the previous system.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::commands::power::daemon::SOCKET;
use crate::testing::{ok, Fixture};
use std::io::{BufRead, BufReader, Write};
use std::os::unix::{fs::MetadataExt, net::UnixListener};
use std::sync::{mpsc, Arc};
use std::time::Duration;
use y2p_core::clock::{Clock, Manual};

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
        .put("/run/y2/health-debug.json", "{}")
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

/// As [`failed`], in the update's `boots`-th start.
fn failed_in(boots: i64) -> Failed {
    let player = failed();
    player.fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "PendingHealth", "health_boots": boots}),
    );
    player
}

#[test]
fn a_first_start_without_a_picture_restarts_into_a_second_and_that_one_goes_back() {
    let first = failed_in(1);
    let answer = health_ack(&first.fixture.root).ok().unwrap();
    assert_eq!(answer["state"], json!("PendingHealth"));
    assert_eq!(first.restart().as_deref(), Some(RESTART));
    assert!(first.fixture.calls().is_empty(), "no rollback is asked");
    let second = failed_in(2);
    assert_eq!(second.pass()["state"], json!("RollbackPending"));
    assert_eq!(second.fixture.calls().len(), 2);
    assert_eq!(second.restart().as_deref(), Some(RESTART));
}

#[test]
fn a_picture_that_comes_while_the_second_start_waits_has_its_full_time() {
    let player = failed_in(1);
    player.awake("playing");
    let pass = || health_ack(&player.fixture.root).ok().unwrap();
    assert_eq!(pass()["reason"], json!("player_in_use"));
    player.fixture.put_json(
        "/run/y2/application-ready.json",
        &json!({"boot_id": "boot-a", "first_frame": true}),
    );
    player.clock.advance(170 * SECOND);
    assert_eq!(pass()["state"], json!("PendingHealth"));
    assert!(player.fixture.calls().is_empty() && player.restart().is_none());
    // A picture with no healthy answer behind it is the update's own fault.
    player.clock.advance(20 * SECOND);
    assert_eq!(pass()["state"], json!("RollbackPending"));
    assert_eq!(player.fixture.calls().len(), 2);
}

#[test]
fn a_failed_update_restarts_at_once_when_nothing_plays() {
    for reason in ["retry_wait", "requested", "screen_on", "headset_pause"] {
        let player = failed();
        player.awake(reason);
        assert_eq!(player.pass()["state"], json!("RollbackPending"));
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{reason}");
    }
}

#[test]
fn sound_and_work_put_the_restart_off_for_ten_minutes_at_most() {
    for reason in ["playing", "busy"] {
        let player = failed();
        player.awake(reason);
        assert_eq!(player.pass()["reason"], json!("player_in_use"));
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

/// What the computer or the player does with the storage.
const IN_USE: [(&str, &str); 6] = [
    ("/run/y2/media.lock", LOCKED),
    ("/run/y2/internal-media.lock", LOCKED),
    ("/data/system/platform/.maintenance.lock", LOCKED),
    ("/run/y2/sd-lent.json", r#"{"stage": "Lent"}"#),
    ("/run/y2/sd-lent.json", "damaged"),
    (
        "/run/y2/usb-transfer.json",
        r#"{"boot_id": "boot-a", "active": true}"#,
    ),
];
const LOCKED: &str = "";

impl Failed {
    fn uses(&self, (path, text): (&str, &str)) {
        if text == LOCKED {
            self.locked(path);
        } else {
            self.fixture.put(path, text);
        }
    }

    /// `sectors` written to the card so far; the system's own disk is written to all the time.
    fn written(&self, sectors: u64) {
        let now = self.clock.monotonic_ns();
        self.fixture.put(
            "/proc/self/mountinfo",
            "30 22 179:9 / /data rw,noatime - ext4 /dev/mmcblk0p9 rw\n",
        );
        for (name, dev, sectors) in [
            ("mmcblk0", "179:0", now),
            ("mmcblk0p9", "179:9", now),
            ("mmcblk0p10", "179:10", 0),
            ("mmcblk1p1", "179:33", sectors),
        ] {
            self.fixture
                .put(&format!("/sys/class/block/{name}/dev"), &format!("{dev}\n"))
                .put(
                    &format!("/sys/class/block/{name}/stat"),
                    &format!("  5 0 40 9 7 0 {sectors} 11 0 20 20\n"),
                );
        }
    }
}

#[test]
fn a_write_puts_the_restart_off_for_as_long_as_it_writes() {
    for used in IN_USE {
        let player = failed();
        player.uses(used);
        for minute in 0..120 {
            player.written(minute * 8);
            assert_eq!(player.pass()["reason"], json!("storage_in_use"), "{used:?}");
            player.clock.advance(60 * SECOND);
        }
        assert_eq!(player.restart(), None, "{used:?}");
        player.fixture.remove(used.0).put("/proc/locks", "");
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{used:?}");
    }
}

/// Left lying: a card the computer still has, a copy that stands still.
#[test]
fn a_transfer_that_writes_nothing_puts_it_off_for_five_minutes() {
    for used in IN_USE {
        let player = failed();
        player.uses(used);
        player.written(800);
        player.pass();
        player.clock.advance(299 * SECOND);
        player.written(800);
        assert_eq!(player.pass()["reason"], json!("storage_in_use"), "{used:?}");
        assert_eq!(player.restart(), None, "{used:?}");
        player.clock.advance(SECOND);
        player.written(800);
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART), "{used:?}");
    }
}

/// The player hangs on a computer or a charger while the owner updates it.
#[test]
fn a_cable_alone_puts_nothing_off() {
    let player = failed();
    player
        .fixture
        .put("/sys/class/udc/musb/state", "configured\n")
        .put("/sys/class/power_supply/y2-usb-presence/online", "1\n")
        .put_json(
            "/run/y2/usb-transfer.json",
            &json!({"boot_id": "boot-a", "state": "Ready", "cable": "configured", "active": false}),
        );
    player.pass();
    assert_eq!(player.restart().as_deref(), Some(RESTART));
}

/// The guard of the start stays: a wait shows it a new line each time, a restart that does not come
/// shows it none, so it resets the player.
#[test]
fn the_guard_sees_a_wait_go_on_and_a_restart_that_hangs() {
    let player = failed();
    let line = || player.fixture.root.read("/run/y2/update-wait.json");
    player.awake("playing");
    player.pass();
    let first = line().unwrap();
    assert!(!first.trim_end().contains('\n'), "{first}");
    player.clock.advance(30 * SECOND);
    player.pass();
    let second = line().unwrap();
    assert_ne!(first, second);
    player.awake("requested");
    for _ in 0..10 {
        player.clock.advance(30 * SECOND);
        player.pass();
        assert_eq!(player.restart().as_deref(), Some(RESTART));
    }
    assert_eq!(line().unwrap(), second);
    assert!(player.fixture.exists("/run/y2/health-debug.json"));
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
