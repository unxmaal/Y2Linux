//! An ext4 card whose file system the kernel stopped writing to after an error: read-only, and said so.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::repair::marked_for_repair;
use super::super::window::{unwritable, window_expired};
use super::*;

/// The mount's line once the kernel met an error, as 6.18 writes it: `access` stays what it was.
fn stop(card: &Card, access: &str) {
    let line = format!(
        "51 1 179:9 / /media/sd {access},nosuid,nodev,noexec,noatime - ext4 /dev/mmcblk1p1 \
         {access},errors=remount-ro,emergency_ro\n"
    );
    fs::write(card.path("/proc/self/mountinfo"), line).unwrap();
}

/// A healthy ext4 card, protected or always writable, then stopped by the kernel.
fn stopped(access: &str) -> Card {
    let card = Card::new("ext4");
    if access == "rw" {
        card.fixture.put(PROTECT_OFF, "");
    }
    card.operation("mount");
    assert_eq!(card.sd()["state"], "Ready");
    stop(&card, access);
    card.clear();
    card
}

#[test]
fn a_card_the_kernel_stopped_is_told_as_read_only_with_errors() {
    for access in ["ro", "rw"] {
        let card = stopped(access);
        let sd = card.sd();
        assert_eq!(
            [
                &sd["state"],
                &sd["reason"],
                &sd["read_only_reason"],
                &sd["writable"]
            ],
            [
                &json!("Degraded"),
                &json!("read_only"),
                &json!("filesystem_errors"),
                &json!(false)
            ],
            "{access}"
        );
    }
}

#[test]
fn nothing_writes_to_a_card_the_kernel_stopped() {
    for access in ["ro", "rw"] {
        let card = stopped(access);
        assert!(!can_write(card.root()), "{access}");
        assert_eq!(unwritable(card.root()), Some("card_has_errors"), "{access}");
        let answer = card.window("reborn", 60, false);
        assert_eq!(
            [&answer["reason"], &answer["writable"]],
            [&json!("card_has_errors"), &json!(false)],
            "{access}"
        );
        assert_eq!(card.names(), [""; 0], "{access}: no remount");
    }
}

#[test]
fn a_window_open_when_the_kernel_stopped_the_card_is_not_closed_at_every_tick() {
    let card = Card::new("ext4");
    card.operation("mount");
    card.window("reborn", 60, false);
    stop(&card, "rw");
    card.clear();
    card.clock.advance(61_000_000_000);
    assert!(!window_expired(card.root()));
    protect(card.root()).unwrap();
    assert_eq!(card.names(), [""; 0], "the kernel refuses a remount");
}

#[test]
fn a_card_the_kernel_stopped_can_be_repaired() {
    assert!(marked_for_repair(stopped("rw").root()).is_some());
    let healthy = Card::new("ext4");
    healthy.operation("mount");
    assert!(marked_for_repair(healthy.root()).is_none());
}
