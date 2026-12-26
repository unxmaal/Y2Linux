//! The boot journal keeps failures and refuses unverified storage.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use std::{
    fs,
    time::{Duration, Instant},
};

#[test]
fn boot_history_preserves_previous_failure_and_bounds_retention() {
    let next = |record: Option<Value>, boot: &str, stage, now| {
        let record = transition(record, boot, stage, json!({}), now, reset_cause(None));
        serde_json::to_value(record).unwrap()
    };
    let mut record = None;
    for n in 0..15 {
        record = Some(next(
            record,
            &format!("boot-{n}"),
            BootStage::PlatformStart,
            n,
        ));
    }
    let record = record.unwrap();
    assert_eq!(record["boot_count"], 15);
    assert_eq!(record["previous_boot_id"], "boot-13");
    assert_eq!(record["history"].as_array().unwrap().len(), 8);
    assert_eq!(record["recovery_recommended"], true);
    assert!(record["reset_cause"].is_null());
    let record = next(Some(record), "boot-14", BootStage::ShutdownComplete, 16);
    let record = next(Some(record), "boot-15", BootStage::PlatformStart, 17);
    assert_eq!(record["consecutive_unclean"], 0);
    let history = record["history"].as_array().unwrap();
    assert_eq!(history.last().unwrap()["orderly_shutdown"], true);
}

#[test]
fn boot_journal_requires_verified_data_and_rejects_symlink() {
    let fixture = Fixture::new();
    fixture
        .put("/proc/sys/kernel/random/boot_id", "boot-a")
        .put("/data/.y2data-schema", "1");
    let error = mark(&fixture.root, "platform_start").err().unwrap();
    assert!(matches!(error, Failure::Value(_)));
    assert!(error.message().contains("mount"), "{}", error.message());
    fixture.put("/run/y2-data-device", "/dev/mmcblk0p7").put(
        "/proc/self/mountinfo",
        "33 1 179:7 / /data rw - ext4 /dev/mmcblk0p7 rw",
    );
    mark(&fixture.root, "platform_start").unwrap();
    assert_eq!(
        fixture.json("/data/system/platform/boot.json")["boot_count"],
        1
    );
    mark(&fixture.root, "services_started").unwrap();
    assert_eq!(
        fixture.json("/data/system/platform/boot.json")["boot_count"],
        1
    );
    assert_eq!(
        fixture.mode("/data/system/platform/boot.json") & 0o777,
        0o600
    );
    let directory = fixture.path("/data/system/platform");
    fs::remove_dir_all(&directory).unwrap();
    std::os::unix::fs::symlink(fixture.base(), &directory).unwrap();
    let error = mark(&fixture.root, "platform_start").err().unwrap();
    assert!(matches!(error, Failure::Value(_)));
    assert!(error.message().contains("directory"), "{}", error.message());
}

const RECORD: &str = "/data/system/platform/boot.json";
const COPY: &str = "/run/y2/history/boot.json";

/// A root whose /data is the verified one.
fn mounted() -> Fixture {
    let fixture = Fixture::new();
    fixture
        .put("/proc/sys/kernel/random/boot_id", "boot-a")
        .put("/data/.y2data-schema", "1")
        .put("/run/y2-data-device", "/dev/mmcblk0p7")
        .put(
            "/proc/self/mountinfo",
            "33 1 179:7 / /data rw - ext4 /dev/mmcblk0p7 rw",
        );
    fixture
}

#[test]
fn the_boot_history_is_copied_after_each_write() {
    let fixture = mounted();
    for stage in ["platform_start", "services_started", "shutdown_complete"] {
        mark(&fixture.root, stage).unwrap();
        assert_eq!(fixture.read(COPY), fixture.read(RECORD));
        assert_eq!(fixture.json(COPY)["last_stage"], stage);
        assert_eq!(fixture.mode(COPY), 0o640);
        assert_eq!(fixture.mode("/run/y2/history"), 0o710);
    }
}

#[test]
fn a_boot_names_the_scripts_that_failed() {
    const TRACE: &str = "/run/y2/boot-trace.jsonl";
    let fixture = mounted();
    mark(&fixture.root, "platform_start").unwrap();
    assert!(fixture.json(RECORD).get("failed_scripts").is_none());
    let line = |name: &str, status: &str| format!("{{\"script\":\"{name}\"{status}}}\n");
    let text = line("S01good", ",\"status\":0")
        + &line("S02y2-access", ",\"status\":1")
        + "broken\n"
        + &line("S03old", "")
        + &line("S42y2-readiness", ",\"status\":1,\"maintenance\":true")
        + &line("S50dropbear", ",\"status\":137");
    fixture.put(TRACE, &text);
    let failed = json!(["S02y2-access", "S50dropbear"]);
    for stage in ["services_started", "application_ready"] {
        mark(&fixture.root, stage).unwrap();
        assert_eq!(fixture.json(RECORD)["failed_scripts"], failed);
    }
    // The next boot keeps them with the boot they belong to.
    fixture
        .put("/proc/sys/kernel/random/boot_id", "boot-b")
        .remove(TRACE);
    mark(&fixture.root, "platform_start").unwrap();
    let record = fixture.json(RECORD);
    assert!(record.get("failed_scripts").is_none());
    assert_eq!(record["history"][0]["failed_scripts"], failed);
    // More than a record should hold: the first ones.
    fixture.put(TRACE, &line("S99x", ",\"status\":1").repeat(100));
    mark(&fixture.root, "services_started").unwrap();
    let kept = fixture.json(RECORD)["failed_scripts"].clone();
    assert_eq!(kept.as_array().unwrap().len(), 16);
}

#[test]
fn a_failed_copy_does_not_fail_the_stage() {
    let fixture = mounted();
    fixture.put("/run/y2/history", "keep");
    mark(&fixture.root, "platform_start").unwrap();
    assert_eq!(fixture.read("/run/y2/history"), "keep");
    fixture
        .remove("/run/y2/history")
        .put("/victims/boot.json", "keep");
    std::os::unix::fs::symlink(fixture.path("/victims"), fixture.path("/run/y2/history")).unwrap();
    mark(&fixture.root, "services_started").unwrap();
    assert_eq!(fixture.read("/victims/boot.json"), "keep");
    assert_eq!(fixture.json(RECORD)["last_stage"], "services_started");
    // Once nothing is in the way, the next stage makes the copy.
    fixture.remove("/run/y2/history");
    mark(&fixture.root, "application_ready").unwrap();
    assert_eq!(fixture.read(COPY), fixture.read(RECORD));
}

/// A pipe in place of the stage trail stops `mark` right behind the copy.
#[test]
fn the_boot_copy_is_made_while_the_journal_is_locked() {
    let fixture = mounted();
    fixture.mkdir("/run/y2");
    let pipe = fixture.path("/run/y2/boot-stages.jsonl");
    let made = std::process::Command::new("mkfifo").arg(&pipe).status();
    assert!(made.unwrap().success());
    let lock = fixture.path("/data/system/platform/.boot.lock");
    let (copied, free) = std::thread::scope(|scope| {
        let stage = scope.spawn(|| mark(&fixture.root, "platform_start").map(|_| ()));
        let end = Instant::now() + Duration::from_secs(5);
        while !fixture.exists(COPY) && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(5));
        }
        let copied = fixture.exists(COPY);
        let free = y2p_core::lock::try_exclusive(&lock).unwrap().is_some();
        fs::read_to_string(&pipe).unwrap();
        stage.join().unwrap().unwrap();
        (copied, free)
    });
    assert!(copied, "no copy before the trail");
    assert!(!free, "the journal was not locked");
}

#[test]
fn a_record_that_cannot_be_written_is_copied_all_the_same() {
    let fixture = mounted();
    // A folder in the record's place: like a full /data, the write fails and the rest works.
    fixture.mkdir(RECORD);
    assert!(mark(&fixture.root, "platform_start").is_err());
    assert_eq!(fixture.json(COPY)["last_stage"], "platform_start");
    assert_eq!(fixture.mode(COPY), 0o640);
}
