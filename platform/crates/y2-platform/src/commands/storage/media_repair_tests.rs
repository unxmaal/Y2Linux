//! `media repair` and the player: a changed card comes back so that the player looks at it anew.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::away::AWAY;
use super::super::repair::repair_with;
use super::own_tests::{place, wanted, Waiting};
use super::*;

pub(super) struct Run {
    pub(super) result: thread::Result<Value>,
    pub(super) waited: Duration,
    told: Vec<String>,
}

/// `repair`; its wait runs `during`.
pub(super) fn repair_during(card: &Card, during: impl FnOnce() + Send + 'static) -> Run {
    let clock = Waiting::of(card, during);
    let root = card.root().clone().with_clock(clock.clone());
    let mut told = Vec::new();
    let mut tell = |line: &str| told.push(line.to_owned());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        json!(repair_with(&root, &mut tell).unwrap())
    }));
    Run {
        result,
        waited: clock.waited(),
        told,
    }
}

/// A damaged FAT card in the player, as reconcile mounted it; its repairer ends with `exit`.
fn damaged_card(exit: Option<i32>) -> Card {
    let card = repair_fixture(true, 80, false);
    reconcile(card.root()).unwrap();
    assert!(!wanted(card.root()));
    assert_eq!(place(&card, "/media/sd"), 1);
    card.fake().exit = exit;
    card.clear();
    card
}

#[test]
fn a_repair_that_changed_the_card_keeps_it_away() {
    let card = damaged_card(Some(1));
    let run = repair_during(&card, || ());
    let result = run.result.unwrap();
    assert_eq!(pair(&result, "state", "action"), json!(["Ready", "repair"]));
    assert_eq!(run.waited, AWAY, "the card was mounted again at once");
    assert_eq!(run.told.len(), 1);
    assert!(run.told[0].contains("12 s"), "{:?}", run.told);
    assert_eq!(place(&card, "/media/sd"), 1);
    assert!(
        !wanted(card.root()),
        "nothing is left to do for the service"
    );
}

#[test]
fn a_repair_that_changed_nothing_brings_the_card_back_at_once() {
    // Its output speaks of a shortened file: only the exit status counts.
    let card = damaged_card(Some(0));
    let run = repair_during(&card, || ());
    let result = run.result.unwrap();
    assert_eq!(result["state"], "Ready");
    assert_eq!(result["repair"]["changed"]["files_shortened"], 1);
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
    assert_eq!(place(&card, "/media/sd"), 1);
}

#[test]
fn a_repairer_whose_end_does_not_tell_counts_as_a_change() {
    for exit in [Some(4), Some(8), None] {
        let card = damaged_card(exit);
        assert_eq!(repair_during(&card, || ()).waited, AWAY, "{exit:?}");
    }
}

#[test]
fn the_time_away_from_a_repair_counts_from_the_unmount() {
    let card = damaged_card(Some(1));
    let clock = Arc::clone(&card.clock);
    let mut before = card.fake().special.take().unwrap();
    card.special(move |argv, timeout| {
        if argv.starts_with(&["fsck.fat", "-a"]) {
            y2p_core::clock::Clock::sleep(&*clock, Duration::from_secs(5));
        }
        before(argv, timeout)
    });
    let run = repair_during(&card, || ());
    assert_eq!(run.waited, AWAY - Duration::from_secs(5));
    assert!(run.told[0].contains("7 s"), "{:?}", run.told);
}

#[test]
fn a_repaired_card_that_was_not_in_the_player_is_not_waited_for() {
    let card = Card::new("ext4");
    let mountinfo = card.path("/proc/self/mountinfo");
    let mut repaired = false;
    card.special(move |argv, _| match argv {
        ["umount", ..] => {
            fs::write(&mountinfo, "").unwrap();
            Some(done(""))
        }
        ["e2fsck", "-p", ..] => {
            repaired = true;
            Some(command_failed(None))
        }
        ["e2fsck", ..] if !repaired => Some(command_failed(None)),
        _ => None,
    });
    card.fixture.put_json(
        "/run/y2/power.json",
        &json!({"boot_id": "boot-one", "battery": {"percent": 80, "status": "Discharging"}}),
    );
    // Refused: ext4 with errors is not mounted.
    assert_eq!(card.operation("mount")["state"], "Degraded");
    card.fake().exit = Some(1);
    let run = repair_during(&card, || ());
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert!(card.called(&["e2fsck", "-p", "/dev/mmcblk1p1"]));
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
    assert_eq!(place(&card, "/media/sd"), 1);
}

#[test]
fn the_service_does_not_mount_a_repaired_card_before_the_command_does() {
    let card = damaged_card(Some(1));
    let root = card.root().clone();
    let seen = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&seen);
    let run = repair_during(&card, move || {
        assert!(wanted(&root));
        assert!(reconcile(&root).is_err());
        assert!(y2p_core::mounts::mounts_at(&root, "/media/sd").is_empty());
        saw.store(true, Ordering::SeqCst);
    });
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert!(seen.load(Ordering::SeqCst), "no wait");
    assert!(!wanted(card.root()));
}

#[test]
fn a_repaired_card_comes_back_by_itself_when_the_command_is_killed_while_it_waits() {
    let card = damaged_card(Some(1));
    let run = repair_during(&card, || panic!("killed"));
    assert!(run.result.is_err(), "no wait");
    assert_eq!(place(&card, "/media/sd"), 0);
    assert!(wanted(card.root()));
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    assert_eq!(place(&card, "/media/sd"), 1);
    assert!(!wanted(card.root()));
}

#[test]
fn the_service_is_asked_for_the_card_before_its_repairer_starts() {
    // Safe although a repairer outlives a killed command: it holds the media lock, and the service
    // mounts nothing before it is gone.
    let card = damaged_card(Some(1));
    let root = card.root().clone();
    let mut before = card.fake().special.take().unwrap();
    let seen = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&seen);
    card.special(move |argv, timeout| {
        if argv.starts_with(&["fsck.fat", "-a"]) {
            saw.store(wanted(&root) && reconcile(&root).is_err(), Ordering::SeqCst);
        }
        before(argv, timeout)
    });
    repair_during(&card, || ());
    assert!(seen.load(Ordering::SeqCst));
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
    assert!(!wanted(card.root()));
}

/// The command is killed while its repairer works, which lives on.
fn killed_at_work(card: &Card) {
    let mut before = card.fake().special.take().unwrap();
    card.fake().lives = Some(Duration::from_secs(1 << 20));
    card.special(move |argv, timeout| {
        if argv.starts_with(&["fsck.fat", "-a"]) {
            panic!("killed");
        }
        before(argv, timeout)
    });
    assert!(repair_during(card, || ()).result.is_err());
    card.fake.clear_poison();
}

#[test]
fn the_card_of_a_killed_repair_comes_back_however_long_its_repairer_works() {
    let card = damaged_card(Some(1));
    killed_at_work(&card);
    // However often the service looks: none is counted.
    let asked = json!(lifecycle(card.root()));
    for _ in 0..50 {
        assert!(wanted(card.root()), "the service gave up");
        assert!(reconcile(card.root()).is_err());
    }
    assert_eq!(json!(lifecycle(card.root())), asked);
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (0, 0));
    card.fake().held = None;
    reconcile(card.root()).unwrap();
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
    assert!(!wanted(card.root()));
}

#[test]
fn a_repair_that_stops_before_its_work_leaves_nothing_to_the_service() {
    let card = damaged_card(Some(1));
    card.swapped_during("umount");
    assert_eq!(
        repair_during(&card, || ()).result.unwrap()["reason"],
        "card_changed"
    );
    assert_eq!(json!(lifecycle(card.root()))["retry"], false);
}

/// `damaged_card` whose repairer ends for `reason`, without a status, after `seconds`.
fn cut_short(reason: &'static str, seconds: u64) -> Card {
    let card = damaged_card(None);
    let clock = Arc::clone(&card.clock);
    let mut before = card.fake().special.take().unwrap();
    card.special(move |argv, timeout| {
        if argv.starts_with(&["fsck.fat", "-a"]) {
            y2p_core::clock::Clock::sleep(&*clock, Duration::from_secs(seconds));
            return Some(answer(false, Some(reason), None));
        }
        before(argv, timeout)
    });
    card
}

#[test]
fn a_repair_that_was_cut_short_keeps_the_card_away() {
    for (reason, state) in [
        ("command_failed", json!(["Degraded", "read_only"])), // killed by a signal
        ("command_output_limit", json!(["Degraded", "read_only"])),
        ("command_timeout", json!(["Failed", "repair_timed_out"])),
    ] {
        let card = cut_short(reason, 5);
        let run = repair_during(&card, || ());
        assert_eq!(pair(&run.result.unwrap(), "state", "reason"), state);
        assert_eq!(run.waited, AWAY - Duration::from_secs(5), "{reason}");
        assert_eq!(run.told.len(), 1);
        assert_eq!(place(&card, "/media/sd"), 1);
        assert!(!wanted(card.root()));
    }
}

#[test]
fn a_repair_stopped_at_its_limit_was_away_long_enough() {
    let card = cut_short("command_timeout", 1800);
    let run = repair_during(&card, || ());
    assert_eq!(run.result.unwrap()["reason"], "repair_timed_out");
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
    assert_eq!(place(&card, "/media/sd"), 1);
    assert!(!wanted(card.root()));
}

#[test]
fn a_repair_that_never_started_brings_the_card_back_at_once() {
    let card = cut_short("command_unavailable", 0);
    let run = repair_during(&card, || ());
    assert_eq!(
        pair(&run.result.unwrap(), "state", "reason"),
        json!(["Degraded", "read_only"])
    );
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
    assert_eq!(place(&card, "/media/sd"), 1);
    // Another card in the slot, seen before the repairer starts.
    let card = damaged_card(Some(1));
    card.swapped_during("umount");
    let run = repair_during(&card, || ());
    assert_eq!(run.result.unwrap()["reason"], "card_changed");
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
    assert!(!card.fixed());
}

/// `cut_short` at the limit, where the killed repairer lives on for `lives` seconds.
pub(super) fn stuck(lives: u64) -> Card {
    let card = cut_short("command_timeout", 1800);
    card.fake().lives = Some(Duration::from_secs(lives));
    card
}

fn mounts(card: &Card) -> usize {
    card.names().iter().filter(|name| *name == "mount").count()
}

#[test]
fn a_killed_repairer_is_gone_before_the_card_comes_back() {
    let card = stuck(9);
    let mountinfo = card.path("/proc/self/mountinfo");
    let away = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&away);
    let run = repair_during(&card, move || {
        saw.store(
            fs::read_to_string(mountinfo).unwrap().is_empty(),
            Ordering::SeqCst,
        );
    });
    assert_eq!(run.result.unwrap()["reason"], "repair_timed_out");
    assert!(run.waited >= Duration::from_secs(9), "{:?}", run.waited);
    assert!(run.waited < Duration::from_secs(10), "{:?}", run.waited);
    assert!(away.load(Ordering::SeqCst));
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
    assert!(!wanted(card.root()));
}

#[test]
fn a_card_is_not_mounted_under_a_repairer_that_lives_on() {
    let card = stuck(1 << 20);
    let run = repair_during(&card, || ());
    let result = run.result.unwrap();
    assert_eq!(
        pair(&result, "state", "reason"),
        json!(["Failed", "repairer_still_in_progress"])
    );
    assert_eq!(result["repair"]["reason"], "command_timeout");
    assert_eq!(run.waited, Duration::from_secs(30));
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (0, 0));
    // The service wants the card and does not get it before the repairer is gone.
    assert!(wanted(card.root()));
    assert!(reconcile(card.root()).is_err());
    assert!(operation(card.root(), "mount").is_err());
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (0, 0));
    card.fake().held = None;
    reconcile(card.root()).unwrap();
    assert_eq!((mounts(&card), place(&card, "/media/sd")), (1, 1));
    assert!(!wanted(card.root()));
}

#[test]
fn nobody_mounts_the_card_under_the_repairer_of_a_killed_command() {
    let card = stuck(1 << 20);
    card.special(|argv, _| {
        if argv.starts_with(&["fsck.fat", "-a"]) {
            panic!("killed");
        }
        argv.starts_with(&["umount"]).then(|| done(""))
    });
    fs::write(card.path("/proc/self/mountinfo"), "").unwrap();
    card.fixture
        .put_json("/run/y2/media.json", &refused_card(&card));
    let run = repair_during(&card, || ());
    assert!(run.result.is_err());
    card.fake.clear_poison();
    assert!(!wanted(card.root()), "it was not in the player before");
    assert!(operation(card.root(), "mount").is_err());
    card.fake().held = None;
    card.fake().special = None;
    assert_eq!(card.operation("mount")["state"], "Ready");
}

#[test]
fn a_refused_card_under_a_living_repairer_is_left_out() {
    let card = stuck(1 << 20);
    fs::write(card.path("/proc/self/mountinfo"), "").unwrap();
    card.fixture
        .put_json("/run/y2/media.json", &refused_card(&card));
    let run = repair_during(&card, || ());
    assert_eq!(run.result.unwrap()["reason"], "repairer_still_in_progress");
    assert!(!wanted(card.root()), "it was not in the player before");
}

/// The record of a mount that refused this card.
fn refused_card(card: &Card) -> Value {
    let mut record: Value =
        serde_json::from_str(&card.fixture.read("/run/y2/media-mount.json")).unwrap();
    record["state"] = json!("Degraded");
    record["reason"] = json!("filesystem_check_failed");
    record
}
