//! The rules alone: the order of the checks and the steps of the ladder.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;

fn text(value: &str) -> Option<String> {
    Some(value.to_owned())
}

/// Facts that admit in every section.
fn good() -> Facts {
    Facts {
        admission: Some(Admission {
            now_ns: 10 * HOUR_NS,
            battery_status: text("Discharging"),
            sleep_abi: text("1"),
            broken: text("0"),
            taint: Some(0),
            mem: true,
            pm_test_none: true,
            backstop_provider: text("1"),
            backstop_armed_s: text("0"),
            backstop_running: text("0"),
            retry_not_before_ns: None,
            unproven: None,
        }),
        battery: Some(Battery {
            status: text("Discharging"),
            cable: text("0"),
            policy: Some(Thresholds {
                schema2: true,
                critical_uv: 3_400_000,
                shutdown_soc: 5,
            }),
            voltage_uv: Some(3_900_000),
            safety_this_boot: true,
            sample_age_ns: Some(0),
            safety_state: text("Normal"),
            ..Battery::default()
        }),
        operation: Some(Operation {
            update_done: true,
            maintenance_pending: false,
            leases: Some(Leases {
                readable: true,
                held: Vec::new(),
            }),
        }),
    }
}

type Change = fn(&mut Admission, &mut Battery, &mut Operation);

#[test]
fn the_first_failing_check_names_the_refusal() {
    // In the gates' order: each change stays while the ones before it are added.
    let checks: [(Change, &str); 17] = [
        (
            |_, _, o| lease(o, "Playback", 5, false),
            "workload_Playback",
        ),
        (
            |_, _, o| o.maintenance_pending = true,
            "maintenance_recovery",
        ),
        (|_, _, o| o.update_done = false, "firmware_update"),
        (
            |_, b, _| b.shutdown = text("Executing"),
            "shutdown_in_progress",
        ),
        (|_, b, _| b.filtered_uv = Some(3_400_000), "battery_reserve"),
        (|_, b, _| b.sample_age_ns = None, "battery_safety_owner"),
        (
            |_, b, _| b.status = text("Full"),
            "battery_state_unavailable",
        ),
        (
            |_, b, _| (b.cable, b.usb_host) = (None, true),
            "charger_or_usb_active",
        ),
        (
            |a, _, _| a.unproven = Some(tried(3, false, None)),
            "sleep_retries_exhausted",
        ),
        (
            |a, _, _| a.unproven = Some(tried(1, false, None)),
            "sleep_recovery_required",
        ),
        (
            |a, _, _| a.retry_not_before_ns = Some(a.now_ns + 1),
            "kernel_prepare_retry_wait",
        ),
        (
            |a, _, _| a.backstop_running = text("1"),
            "pm_test_in_progress",
        ),
        (
            |a, _, _| a.backstop_provider = None,
            "kernel_sleep_unavailable",
        ),
        (|a, _, _| a.pm_test_none = false, "pm_test_in_progress"),
        (|a, _, _| a.mem = false, "kernel_sleep_unavailable"),
        (
            |a, _, _| a.sleep_abi = None,
            "physical_qualification_required",
        ),
        (
            |a, _, _| a.battery_status = text("Charging"),
            "charger_active",
        ),
    ];
    let mut facts = good();
    assert_eq!(decide(&facts), Decision::default());
    for (change, reason) in checks {
        let Facts {
            admission: Some(a),
            battery: Some(b),
            operation: Some(o),
        } = &mut facts
        else {
            unreachable!()
        };
        change(a, b, o);
        assert_eq!(decide(&facts).refused.as_deref(), Some(reason));
    }
}

fn lease(operation: &mut Operation, class: &str, remaining_ms: u64, readable: bool) {
    operation.leases = Some(Leases {
        readable,
        held: vec![Lease {
            class: class.to_owned(),
            remaining_ms,
        }],
    });
}

#[test]
fn a_lease_that_ended_or_is_idle_holds_nothing() {
    for (class, remaining, readable, reason) in [
        ("Idle", 9, true, None),
        ("Playback", 0, true, None),
        ("Playback", 0, false, Some("workload_owner_unavailable")),
    ] {
        let mut facts = good();
        lease(
            facts.operation.as_mut().unwrap(),
            class,
            remaining,
            readable,
        );
        assert_eq!(decide(&facts).refused.as_deref(), reason);
    }
}

fn tried(attempts: u64, rebooted: bool, not_before_ns: Option<u64>) -> Unproven {
    Unproven {
        attempts,
        rebooted,
        not_before_ns,
        trial: false,
    }
}

#[test]
fn the_ladder_ends() {
    let now = 10 * HOUR_NS;
    let start = |hours| Ladder::Wait {
        until_ns: now + hours * HOUR_NS,
        start: true,
    };
    let over = Some(now);
    for (unproven, step) in [
        (tried(1, false, None), start(1)),
        (tried(2, false, None), start(4)),
        (tried(1, true, None), start(4)),
        (tried(1, false, over), Ladder::Retry),
        (tried(2, false, over), Ladder::Retry),
        (tried(1, true, over), Ladder::Retry),
        (tried(3, false, over), Ladder::Exhausted),
        (tried(2, true, over), Ladder::Exhausted),
        (tried(u64::MAX, false, None), Ladder::Exhausted),
        (tried(1, false, Some(now + HOUR_NS + 1)), start(1)),
    ] {
        assert_eq!(ladder(&unproven, now), step, "{unproven:?}");
    }
    let until_ns = now + 5;
    let waiting = Ladder::Wait {
        until_ns,
        start: false,
    };
    assert_eq!(ladder(&tried(1, false, Some(until_ns)), now), waiting);
}
