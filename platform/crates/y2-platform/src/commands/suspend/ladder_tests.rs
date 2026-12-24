//! The wait and the retries after unproven sleeps, through the whole helper: which requests are
//! admitted, how often the kernel is entered, what the guard holds at each point.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;

const HOUR: u64 = 3600 * 1_000_000_000;
const BACKSTOP: &str = "/sys/firmware/y2_pm/backstop_s";
const JOURNAL: &str = "/data/system/platform/power-journal.jsonl";

/// Ready for another try: a fresh battery sample, the backstop file as sysfs reads.
fn ready_again(p: &Player) {
    p.tree.power();
    p.write(BACKSTOP, "provider=1 armed_s=0 running=0");
}

fn asked(p: &Player) -> Result<(), E> {
    ready_again(p);
    admission(&p.root)
}

/// Each kernel entry fails without proof; how often it was entered.
fn failing(p: &Player) -> Rc<Cell<u32>> {
    let entries = Rc::new(Cell::new(0));
    let n = entries.clone();
    p.enter(move || {
        n.set(n.get() + 1);
        Err(io::Error::other("failed after kernel entry"))
    });
    entries
}

/// A player on its next boot, with the guard as the boot before left it.
fn next_boot(guard: &str) -> Player {
    let p = Player::new();
    p.write(GUARD, &guard.replace("same-boot", "boot-before"));
    p
}

/// The guard as a hang in the kernel leaves it: its text at the kernel entry.
fn hang(p: &Player) -> String {
    let (seen, path) = (Rc::new(RefCell::new(String::new())), p.fixture.path(GUARD));
    let s = seen.clone();
    p.enter(move || {
        *s.borrow_mut() = fs::read_to_string(&path).unwrap();
        Err(io::Error::other("the test goes on"))
    });
    ready_again(p);
    assert_eq!(p.run_sleep(), 1);
    let text = seen.borrow().clone();
    text
}

#[test]
fn a_failed_sleep_is_tried_again_after_1_h_then_4_h_then_never() {
    let p = Player::new();
    let entries = failing(&p);
    for (attempt, hours) in [(1, 1), (2, 4)] {
        ready_again(&p);
        assert_eq!(p.run_sleep(), 1);
        assert_eq!(entries.get(), attempt);
        assert_eq!(asked(&p), refused("sleep_recovery_required"));
        p.clock.advance(hours * HOUR - 1);
        assert_eq!(asked(&p), refused("sleep_recovery_required"), "{attempt}");
        p.clock.advance(1);
        assert_eq!(asked(&p), Ok(()), "{attempt}");
    }
    assert_eq!(p.run_sleep(), 1);
    for _ in 0..20 {
        assert_eq!(asked(&p), refused("sleep_retries_exhausted"));
        assert_eq!(p.run_sleep(), 2);
        p.clock.advance(24 * HOUR);
    }
    assert_eq!(entries.get(), 3);
    // An older build reads these two fields and refuses.
    let guard = p.guard();
    assert_eq!(
        (&guard["pending"], &guard["kernel_entry"]),
        (&json!(true), &json!(true))
    );
    // A new image starts clean.
    p.write(
        "/etc/y2linux/versions.json",
        r#"{"build_git_commit":"next-source"}"#,
    );
    assert_eq!(asked(&p), Ok(()));
}

#[test]
fn an_attempt_is_counted_before_the_kernel_is_entered() {
    let p = Player::new();
    let first: Value = serde_json::from_str(&hang(&p)).unwrap();
    assert_eq!(first["attempts"], 1);
    p.clock.advance(HOUR);
    let second: Value = serde_json::from_str(&hang(&p)).unwrap();
    assert_eq!(second["attempts"], 2);
    for guard in [first, second] {
        assert_eq!(
            (&guard["pending"], &guard["kernel_entry"]),
            (&json!(true), &json!(true))
        );
        assert_eq!(guard["boot_id"], "same-boot");
    }
}

#[test]
fn a_player_that_hung_gets_one_retry_4_h_into_a_boot() {
    let p = next_boot(&hang(&Player::new()));
    // The time since the boot, however long, is no wait: it starts with the first request.
    p.clock.advance(100 * HOUR);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    p.clock.advance(4 * HOUR - 1);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    // Another restart: the wait of the boot before does not count here.
    let p = next_boot(&fs::read_to_string(p.fixture.path(GUARD)).unwrap());
    p.clock.advance(200 * HOUR);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    p.clock.advance(4 * HOUR);
    assert_eq!(asked(&p), Ok(()));
    // The retry hangs too.
    let p = next_boot(&hang(&p));
    p.clock.advance(100 * HOUR);
    assert_eq!(asked(&p), refused("sleep_retries_exhausted"));
}

#[test]
fn a_retry_after_a_hang_that_only_fails_is_the_last_one() {
    let p = next_boot(&hang(&Player::new()));
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    p.clock.advance(4 * HOUR);
    failing(&p);
    ready_again(&p);
    assert_eq!(p.run_sleep(), 1);
    assert_eq!(asked(&p), refused("sleep_retries_exhausted"));
}

#[test]
fn a_proven_sleep_clears_the_count() {
    let p = Player::new();
    failing(&p);
    assert_eq!(p.run_sleep(), 1);
    p.clock.advance(HOUR);
    ready_again(&p);
    p.enter_returning();
    assert_eq!(p.run_sleep(), 0);
    assert_eq!(p.guard()["pending"], false);
    assert!(p.guard().get("attempts").is_none());
    // The next failure is a first one again.
    p.write("/sys/firmware/y2_pm/state", "valid=0 stage=EXIT error=0");
    let guard: Value = serde_json::from_str(&hang(&p)).unwrap();
    assert_eq!(guard["attempts"], 1);
}

#[test]
fn a_retry_that_proves_nothing_keeps_the_count() {
    let p = Player::new();
    failing(&p);
    assert_eq!(p.run_sleep(), 1);
    p.clock.advance(HOUR);
    let before = p.guard();
    // Reborn refuses.
    ready_again(&p);
    p.reborn.handle(Box::new(|_, _| refusal("playback_active")));
    assert_eq!(p.run_sleep(), 2);
    assert_eq!(p.guard(), before);
    // The kernel refuses and undoes it.
    p.reborn.handle(Box::new(ready));
    ready_again(&p);
    p.enter(|| Err(os_error(libc::EBUSY)));
    assert_eq!(p.run_sleep(), 2);
    assert_eq!(p.guard(), before);
    // A radio does not go off, and a battery refusal before the preparation.
    ready_again(&p);
    p.command(|argv| Outcome {
        ok: argv[1..] != ["bluetooth", "off-runtime"],
        ..done()
    });
    assert_eq!(p.run_sleep(), 1);
    assert_eq!(p.guard(), before);
    p.answer_commands();
    p.write("/sys/class/power_supply/BAT0/voltage_now", "3390000");
    assert_eq!(p.run_sleep(), 2);
    assert_eq!(p.guard(), before);
    p.write("/sys/class/power_supply/BAT0/voltage_now", "3900000");
    let guard: Value = serde_json::from_str(&hang(&p)).unwrap();
    assert_eq!(guard["attempts"], 2);
}

/// A wakeup source stays busy after each return from the kernel: that read of the count is refused.
/// How often the kernel was entered; `proven` leaves the record of a whole sleep.
fn busy_after_return(p: &Player, proven: bool) -> Rc<Cell<u32>> {
    let entries = Rc::new(Cell::new(0));
    let returned = Rc::new(Cell::new(false));
    let (n, r, tree) = (entries.clone(), returned.clone(), p.tree.clone());
    p.enter(move || {
        n.set(n.get() + 1);
        r.set(true);
        if proven {
            tree.returned(false, false);
        }
        Ok(())
    });
    p.hooks.borrow_mut().count = Some(Box::new(move || match returned.replace(false) {
        true => Err(E::refused("wakeup_count_busy")),
        false => Ok(()),
    }));
    entries
}

#[test]
fn a_busy_wakeup_source_after_a_proven_return_is_a_whole_sleep() {
    let p = Player::new();
    let entries = busy_after_return(&p, true);
    assert_eq!(p.run_sleep(), 0);
    assert_eq!(entries.get(), 1);
    assert_eq!(p.product()["kernel_completed"], true);
    assert_eq!(p.product()["state"], "restored");
    assert_eq!(p.guard()["pending"], false);
}

#[test]
fn a_busy_wakeup_source_after_an_unproven_return_hides_no_attempt() {
    let p = Player::new();
    let entries = busy_after_return(&p, false);
    for _ in 0..6 {
        ready_again(&p);
        p.run_sleep();
    }
    assert_eq!(entries.get(), 1);
    assert_eq!(p.guard()["attempts"], 1);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
}

#[test]
fn a_guard_cut_by_a_power_loss_waits_and_then_retries_once() {
    for text in ["", "{\"identity\":{\"build_g", "\0\0\0\0", "[1]"] {
        let p = Player::new();
        p.write(GUARD, text);
        p.clock.advance(100 * HOUR);
        assert_eq!(asked(&p), refused("sleep_recovery_required"), "{text:?}");
        let guard = p.guard();
        assert_eq!(
            (&guard["pending"], &guard["attempts"]),
            (&json!(true), &json!(1))
        );
        p.clock.advance(4 * HOUR);
        assert_eq!(asked(&p), Ok(()), "{text:?}");
        failing(&p);
        assert_eq!(p.run_sleep(), 1);
        assert_eq!(asked(&p), refused("sleep_retries_exhausted"), "{text:?}");
    }
}

#[test]
fn a_guard_without_the_count_is_one_attempt() {
    let old = |p: &Player, boot: &str| {
        let guard = json!({"identity": identity(&p.root), "pending": true, "kernel_entry": true,
                           "boot_id": boot, "updated": wall()});
        p.write(GUARD, &guard.to_string());
    };
    for (boot, hours) in [("same-boot", 1), ("boot-before", 4)] {
        let p = Player::new();
        old(&p, boot);
        assert_eq!(asked(&p), refused("sleep_recovery_required"), "{boot}");
        p.clock.advance(hours * HOUR - 1);
        assert_eq!(asked(&p), refused("sleep_recovery_required"), "{boot}");
        p.clock.advance(1);
        assert_eq!(asked(&p), Ok(()), "{boot}");
    }
}

#[test]
fn no_clock_gives_an_instant_retry_or_an_endless_wait() {
    // The wall clock plays no part; a wait that ends beyond any this rule sets starts again.
    for (updated, not_before) in [
        (0.0, json!(u64::MAX)),
        (4e9, json!(null)),
        (4e9, json!("soon")),
        (0.0, json!(1_000_000 * HOUR)),
    ] {
        let p = Player::new();
        failing(&p);
        assert_eq!(p.run_sleep(), 1);
        let mut guard = p.guard();
        guard["updated"] = json!(updated);
        guard["not_before_ns"] = not_before.clone();
        p.write(GUARD, &guard.to_string());
        assert_eq!(
            asked(&p),
            refused("sleep_recovery_required"),
            "{not_before}"
        );
        p.clock.advance(HOUR);
        assert_eq!(asked(&p), Ok(()), "{not_before}");
    }
}

#[test]
fn hours_asleep_before_the_failure_are_no_wait() {
    let p = Player::new();
    let clock = p.clock.clone();
    p.enter(move || {
        clock.suspend(5 * HOUR);
        Err(io::Error::other("no proof of the return"))
    });
    assert_eq!(p.run_sleep(), 1);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    p.clock.advance(HOUR);
    assert_eq!(asked(&p), Ok(()));
}

#[test]
fn an_owner_trial_recovers_the_image_at_every_step() {
    for attempts in 1..=3 {
        let p = Player::new();
        failing(&p);
        for _ in 0..attempts {
            ready_again(&p);
            assert_eq!(p.run_sleep(), 1);
            p.clock.advance(4 * HOUR);
        }
        failing(&p);
        let mut receipt = json!({"mode": "owner", "current_boot_id": "same-boot", "updated": 4e9,
            "product": {"state": "restored", "kernel_completed": true, "same_boot": true}});
        p.write(RECEIPT, &receipt.to_string());
        assert_eq!(asked(&p), Ok(()), "{attempts}");
        assert_eq!(p.guard()["pending"], false, "{attempts}");
        // A product sleep's receipt is no trial.
        receipt["mode"] = json!("product");
        p.write(RECEIPT, &receipt.to_string());
        ready_again(&p);
        assert_eq!(p.run_sleep(), 1);
        p.write(RECEIPT, &receipt.to_string());
        assert_eq!(asked(&p), refused("sleep_recovery_required"));
    }
}

/// A player whose journal is on its verified data mount.
fn journaling() -> Player {
    let p = Player::new();
    p.write("/run/y2-data-device", "/dev/mmcblk0p9\n");
    p.write(
        "/proc/self/mountinfo",
        "30 22 179:9 / /data rw - ext4 /dev/mmcblk0p9 rw\n",
    );
    p
}

/// The decision lines of the journal.
fn decisions(p: &Player) -> Vec<Value> {
    fs::read_to_string(p.fixture.path(JOURNAL))
        .unwrap_or_default()
        .lines()
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .filter(|row| row["event"] == "sleep_decision")
        .collect()
}

#[test]
fn each_decision_is_a_journal_line_with_its_facts() {
    let p = journaling();
    p.enter_returning();
    assert_eq!(p.run_sleep(), 0);
    let rows = decisions(&p);
    let seen: Vec<_> = rows.iter().map(|r| (&r["gate"], &r["outcome"])).collect();
    let admitted = json!("admitted");
    assert_eq!(
        seen,
        [(&json!("helper"), &admitted), (&json!("entry"), &admitted)]
    );
    assert_eq!(rows[0]["facts"]["battery"]["voltage_uv"], 3_900_000);
    ready_again(&p);
    p.write("/sys/class/power_supply/BAT0/status", "Charging");
    assert_eq!(p.run_sleep(), 2);
    let rows = decisions(&p);
    assert_eq!(rows[2]["outcome"], "charger_active");
    // What was not reached is not there.
    assert!(rows[2]["facts"].get("battery").is_none());
}

#[test]
fn a_waiting_refusal_says_when_the_next_try_may_come() {
    let p = journaling();
    failing(&p);
    assert_eq!(p.run_sleep(), 1);
    let failed = p.clock.boottime_ns();
    p.clock.advance(60_000_000_000);
    assert_eq!(asked(&p), refused("sleep_recovery_required"));
    let last = decisions(&p).pop().unwrap();
    assert_eq!(last["not_before_ns"], failed + HOUR);
    assert_eq!(p.guard()["not_before_ns"], failed + HOUR);
}

#[test]
fn a_refusal_every_minute_for_a_night_is_a_line_an_hour() {
    let p = journaling();
    p.write("/proc/sys/kernel/tainted", "1");
    for minute in 0..600 {
        // Two reasons in turn are each kept once an hour.
        let status = ["Discharging", "Charging"][minute % 2];
        p.write("/sys/class/power_supply/BAT0/status", status);
        assert!(admission(&p.root).is_err());
        p.clock.advance(60_000_000_000);
    }
    let rows = decisions(&p);
    assert_eq!(rows.len(), 20);
    let told: u64 = rows
        .iter()
        .map(|r| 1 + r["repeats"].as_u64().unwrap())
        .sum();
    assert!((540..=600).contains(&told), "{told}");
    let bytes = fs::metadata(p.fixture.path(JOURNAL)).unwrap().len();
    assert!(bytes < 32_768, "{bytes}");
}
