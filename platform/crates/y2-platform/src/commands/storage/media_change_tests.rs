//! `media format` and `media grow` whose tool or whose command is killed.
// SPDX-License-Identifier: GPL-2.0-only
use super::own_tests::{place, wanted, Waiting};
use super::*;

/// How a tool is cut short.
#[derive(Clone, Copy)]
enum Cut {
    /// It is killed at its limit.
    Limit,
    /// The command is killed; the tool works on.
    Command,
}

/// A card in the player, as reconcile mounted it. `tool` is cut short and lives on for `lives`.
fn cut(tool: &'static str, how: Cut, lives: u64) -> Card {
    let card = Card::change();
    card.fake().filesystem = "ext4";
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    assert!(!wanted(card.root()));
    card.fake().lives = Some(Duration::from_secs(lives));
    card.special(move |argv, _| {
        let writes = argv[0] == tool && !argv.contains(&"-n");
        writes.then(|| match how {
            Cut::Limit => answer(false, Some("command_timeout"), None),
            Cut::Command => panic!("killed"),
        })
    });
    card.clear();
    card
}

/// The change's answer, and how long it waited.
fn changed(card: &Card, action: &str) -> (thread::Result<Value>, Duration) {
    let clock = Waiting::of(card, || ());
    let root = card.root().clone().with_clock(clock.clone());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        json!(change_card_with(&root, action, Some(CID), &|_| Ok(())).unwrap())
    }));
    card.fake.clear_poison();
    (result, clock.waited())
}

fn mounts(card: &Card) -> usize {
    card.names().iter().filter(|name| *name == "mount").count()
}

/// The service does not get the card while the tool lives.
fn out_while_it_lives(card: &Card) {
    assert!(wanted(card.root()));
    assert!(reconcile(card.root()).is_err());
    assert!(operation(card.root(), "mount").is_err());
    assert_eq!((mounts(card), place(card, "/media/sd")), (0, 0));
}

const GROWING: [(&str, &str); 2] = [
    ("e2fsck", "filesystem_check_failed"),
    ("resize2fs", "resize_failed:command_timeout"),
];

#[test]
fn a_card_that_grows_is_not_mounted_under_a_tool_that_lives_on() {
    for (tool, reason) in GROWING {
        let card = cut(tool, Cut::Limit, 1 << 20);
        let (result, waited) = changed(&card, "grow");
        assert_eq!(
            pair(&result.unwrap(), "state", "reason"),
            json!(["Failed", reason])
        );
        assert_eq!(waited, Duration::from_secs(30), "{tool}");
        out_while_it_lives(&card);
        card.fake().held = None;
        assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
        assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
        assert!(!wanted(card.root()));
    }
}

#[test]
fn a_killed_tool_is_gone_before_the_card_that_grows_comes_back() {
    for (tool, reason) in GROWING {
        let card = cut(tool, Cut::Limit, 9);
        let (result, waited) = changed(&card, "grow");
        assert_eq!(result.unwrap()["reason"], reason);
        assert!(waited >= Duration::from_secs(9), "{waited:?}");
        assert!(waited < Duration::from_secs(10), "{waited:?}");
        assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
        assert!(!wanted(card.root()));
    }
}

#[test]
fn the_card_of_a_killed_grow_comes_back_once_its_tool_is_gone() {
    for (tool, _) in GROWING {
        let card = cut(tool, Cut::Command, 1 << 20);
        assert!(changed(&card, "grow").0.is_err());
        out_while_it_lives(&card);
        card.fake().held = None;
        assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
        assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
    }
}

#[test]
fn a_card_that_was_not_in_the_player_stays_out_after_a_killed_change() {
    for (action, tool) in [("grow", "resize2fs"), ("format", "mkfs.ext4")] {
        let card = cut(tool, Cut::Command, 1 << 20);
        fs::write(card.path("/proc/self/mountinfo"), "").unwrap();
        assert!(changed(&card, action).0.is_err());
        assert!(operation(card.root(), "mount").is_err());
        assert!(!wanted(card.root()));
    }
}

#[test]
fn a_change_without_trouble_waits_for_nothing() {
    for action in ["grow", "format"] {
        let card = cut("none", Cut::Limit, 1 << 20);
        let before = json!(lifecycle(card.root()));
        let (result, waited) = changed(&card, action);
        let result = result.unwrap();
        assert_eq!(pair(&result, "state", "action"), json!(["Ready", action]));
        assert_eq!(waited, Duration::ZERO);
        assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
        assert_eq!(json!(lifecycle(card.root())), before);
    }
}

#[test]
fn a_half_made_filesystem_is_not_mounted() {
    for how in [Cut::Limit, Cut::Command] {
        let card = cut("mkfs.ext4", how, 1 << 20);
        let (result, waited) = changed(&card, "format");
        if let Cut::Limit = how {
            assert_eq!(result.unwrap()["reason"], "mkfs_failed:command_timeout");
            assert_eq!(waited, Duration::from_secs(30));
        }
        out_while_it_lives(&card);
        // mkfs writes its superblock last, and the old one is gone: blkid names no filesystem.
        let head = PARTITION_START as usize * 512;
        assert!(card.device()[head..head + 4096].iter().all(|b| *b == 0));
        card.fake().held = None;
        card.fake().filesystem = "";
        let refused = json!(reconcile(card.root()).unwrap());
        assert_eq!(
            pair(&refused, "state", "reason"),
            json!(["Unavailable", "no_unique_supported_filesystem"])
        );
        assert_eq!((mounts(&card), place(&card, "/media/sd")), (0, 0));
        assert!(!wanted(card.root()), "it is asked for again and again");
    }
}

#[test]
fn a_filesystem_made_after_the_command_was_killed_is_mounted() {
    let card = cut("mkfs.ext4", Cut::Command, 1 << 20);
    assert!(changed(&card, "format").0.is_err());
    card.fake().held = None;
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    assert_eq!(place(&card, "/media/sd"), 1);
}

#[test]
fn a_failed_format_leaves_nothing_to_the_service() {
    let card = cut("mkfs.ext4", Cut::Limit, 9);
    let (result, waited) = changed(&card, "format");
    assert_eq!(result.unwrap()["reason"], "mkfs_failed:command_timeout");
    assert!(waited >= Duration::from_secs(9), "{waited:?}");
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (0, 0));
    assert!(!wanted(card.root()));
}

#[test]
fn a_card_is_not_asked_for_while_its_old_filesystem_is_erased() {
    let card = cut("none", Cut::Limit, 0);
    let looked = Cell::new(false);
    let look = |_: &File| {
        looked.set(true);
        assert!(!wanted(card.root()));
        Ok(())
    };
    let result = json!(change_card_with(card.root(), "format", Some(CID), &look).unwrap());
    assert_eq!(result["state"], "Ready");
    assert!(looked.get());
}
