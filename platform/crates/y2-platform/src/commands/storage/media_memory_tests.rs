//! A check or a repair that does not fit into the player's memory: read-only and said so.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;

const TOO_MANY: u32 = 130_000_000;

/// The card's first sector: a FAT32 with this many clusters of 512 bytes.
fn clusters(card: &Card, clusters: u32) {
    let mut boot = vec![0u8; 512];
    boot[11..13].copy_from_slice(&512u16.to_le_bytes());
    boot[13] = 1;
    boot[14..16].copy_from_slice(&32u16.to_le_bytes());
    boot[16] = 2;
    let table = (clusters + 2).div_ceil(128);
    boot[36..40].copy_from_slice(&table.to_le_bytes());
    boot[32..36].copy_from_slice(&(32 + 2 * table + clusters).to_le_bytes());
    card.fixture.mkdir("/dev");
    fs::write(card.path("/dev/mmcblk1p1"), boot).unwrap();
}

/// A card whose checker ends this way.
fn checked(
    filesystem: &'static str,
    exit: Option<i32>,
    reason: &'static str,
    output: &'static str,
) -> Card {
    let card = Card::new(filesystem);
    card.special(move |argv, _| {
        let checks = argv[0].contains("fsck") && argv.contains(&"-n");
        checks.then(|| answer(false, Some(reason), Some(output)))
    });
    card.fake().exit = exit;
    card
}

const BEGUN: &str =
    "fsck.fat 4.2 (2021-01-31)\nDirty bit is set. Fs was not properly unmounted and \
                     some data may be corrupt.\n Automatically removing dirty bit.\n";

#[test]
fn a_check_that_was_ended_is_not_finished_and_never_clean() {
    for (filesystem, exit, reason, output) in [
        ("vfat", None, "command_killed", ""),
        ("vfat", Some(1), "command_failed", BEGUN),
        ("exfat", None, "command_killed", ""),
        (
            "exfat",
            Some(8),
            "command_failed",
            "exfatprogs version : 1.4.3",
        ),
    ] {
        let card = checked(filesystem, exit, reason, output);
        card.operation("mount");
        assert_eq!(card.sd()["writable"], false, "{filesystem} {reason}");
        assert_eq!(
            card.window("reborn", 60, false)["reason"],
            "card_being_checked"
        );
        // Checked once more in the background, then it stays as it is.
        card.verify();
        let sd = card.sd();
        assert_eq!(
            [&sd["state"], &sd["read_only_reason"], &sd["writable"]],
            [&json!("Degraded"), &json!("check_timed_out"), &json!(false)],
            "{filesystem} {reason}"
        );
        assert!(!card.called(&["mount", "-o", "remount,rw", SD]));
    }
}

#[test]
fn an_ext4_check_that_was_ended_keeps_the_card_out_and_says_why() {
    for (exit, reason) in [(None, "command_killed"), (Some(8), "command_failed")] {
        let card = checked("ext4", exit, reason, "");
        let state = card.operation("mount");
        assert_eq!(state["reason"], "filesystem_check_failed");
        assert_eq!(state["filesystem_check"]["findings"], json!(["timeout"]));
        assert!(!card.names().contains(&"mount".into()));
    }
    // Errors it found and reported are errors.
    let card = checked("ext4", Some(12), "command_failed", "");
    let state = card.operation("mount");
    assert_eq!(state["filesystem_check"]["findings"], json!(["other"]));
}

#[test]
fn a_card_whose_check_does_not_fit_is_not_checked_at_all() {
    let card = Card::new("vfat");
    clusters(&card, TOO_MANY);
    card.operation("mount");
    card.verify();
    assert!(!card.names().contains(&"fsck.fat".into()));
    let sd = card.sd();
    assert_eq!(
        [&sd["state"], &sd["read_only_reason"]],
        [&json!("Degraded"), &json!("check_timed_out")]
    );
    // A 1 TB card in 32 KiB clusters is checked as before.
    let card = Card::new("vfat");
    clusters(&card, 33_546_240);
    card.operation("mount");
    assert!(card.names().contains(&"fsck.fat".into()));
    assert_eq!(card.sd()["state"], "Ready");
}

#[test]
fn a_repair_that_may_not_fit_does_not_start() {
    let plenty = "MemAvailable:     600000 kB\n";
    for (count, memory, starts) in [
        (TOO_MANY, plenty, false),
        (33_546_240, plenty, true),
        (33_546_240, "MemAvailable:     200000 kB\n", false),
        // Enough for its check, not for its repair.
        (33_546_240, "MemAvailable:     400000 kB\n", false),
        (40_000_000, plenty, false),
        (1_000_000, "MemAvailable:     200000 kB\n", true),
    ] {
        let card = repair_fixture(true, 80, false);
        clusters(&card, count);
        card.fixture.put("/proc/meminfo", memory);
        card.clear();
        let state = json!(repair(card.root()).unwrap());
        let ran = card
            .argvs()
            .iter()
            .any(|a| a[0] == "fsck.fat" && a.contains(&"-w".into()));
        assert_eq!(ran, starts, "{count} {memory}");
        if !starts {
            assert_eq!(state["reason"], "repair_may_not_finish");
            assert!(
                !card.names().contains(&"umount".into()),
                "the music goes on"
            );
        }
    }
}

#[test]
fn a_card_whose_check_ran_out_of_memory_is_not_repaired() {
    let card = checked("exfat", Some(8), "command_failed", "");
    card.fixture.put_json(
        "/run/y2/power.json",
        &json!({"boot_id": "boot-one", "battery": {"percent": 80, "charging": false, "status": "Discharging"}}),
    );
    card.operation("mount");
    card.verify();
    card.clear();
    let state = json!(repair(card.root()).unwrap());
    assert_eq!(state["reason"], "repair_may_not_finish");
    assert!(!card.names().contains(&"fsck.exfat".into()));
}
