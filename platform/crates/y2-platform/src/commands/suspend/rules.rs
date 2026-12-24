//! The sleep gates' rules: recorded facts in, one decision out. Nothing here reads a file or a clock,
//! so a journal line replays to the same decision. The facts hold no names of networks or music.
// SPDX-License-Identifier: GPL-2.0-only
use serde::{Deserialize, Serialize};

const HOUR_NS: u64 = 3600 * 1_000_000_000;
// TAINT_WARN alone: a kernel WARN this boot (F26: one cfg80211 WARN kept the player awake for
// hours). Every other bit (probe modules, forced loads, a machine check) still marks the kernel as
// not trusted for sleep or deep idle.
const TAINT_WARN: i64 = 1 << 9;

/// What one gate read, section by section in the order it judges them; an absent section was not
/// reached or is not this gate's.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Facts {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub admission: Option<Admission>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub battery: Option<Battery>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<Operation>,
}

/// The kernel's readiness, the refusal retry gate and the guard.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Admission {
    /// CLOCK_BOOTTIME.
    pub now_ns: u64,
    pub battery_status: Option<String>,
    pub sleep_abi: Option<String>,
    pub broken: Option<String>,
    pub taint: Option<i64>,
    /// `/sys/power/state` offers `mem`.
    pub mem: bool,
    /// `/sys/power/pm_test` is `[none]`.
    pub pm_test_none: bool,
    pub backstop_provider: Option<String>,
    pub backstop_armed_s: Option<String>,
    pub backstop_running: Option<String>,
    /// The kernel-refusal retry gate of this boot.
    pub retry_not_before_ns: Option<u64>,
    /// None: no unproven attempt on this image.
    pub unproven: Option<Unproven>,
}

/// The unproven kernel attempts in a row on this image, as the guard keeps them.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Unproven {
    pub attempts: u64,
    /// Another boot followed one of them: the player probably hung and was reset.
    pub rebooted: bool,
    /// The end of the wait (CLOCK_BOOTTIME), none unless it was set on this boot.
    pub not_before_ns: Option<u64>,
    /// A clean explicit owner trial followed on this boot.
    pub trial: bool,
}

/// The cable, the battery and its safety owner.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Battery {
    pub status: Option<String>,
    pub cable: Option<String>,
    /// A host has configured the gadget (SSH/MTP in use).
    pub usb_host: bool,
    /// The power daemon's thresholds; none without a valid policy.
    pub policy: Option<Thresholds>,
    pub voltage_uv: Option<i64>,
    pub filtered_uv: Option<i64>,
    pub percent: Option<i64>,
    pub confidence: Option<String>,
    pub safety_this_boot: bool,
    pub sample_age_ns: Option<i64>,
    pub safety_state: Option<String>,
    pub shutdown: Option<String>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Thresholds {
    pub schema2: bool,
    pub critical_uv: i64,
    pub shutdown_soc: i64,
}

/// Work a sleep must not cut off.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Operation {
    pub update_done: bool,
    pub maintenance_pending: bool,
    /// None: this gate does not look at the workload leases.
    pub leases: Option<Leases>,
}

/// The kernel's workload leases in their order, up to the first line that does not read.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Leases {
    pub readable: bool,
    pub held: Vec<Lease>,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
pub struct Lease {
    pub class: String,
    pub remaining_ms: u64,
}

/// What the guard needs after a decision.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum GuardStep {
    #[default]
    Keep,
    /// The owner's trial recovered the image.
    Clear,
    /// The wait before the next attempt starts now.
    StartWait,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Decision {
    /// The refusal's reason; none admits.
    pub refused: Option<String>,
    pub guard: GuardStep,
    /// When the next attempt after an unproven one may come (CLOCK_BOOTTIME).
    pub not_before_ns: Option<u64>,
}

/// The next step after unproven attempts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Ladder {
    Retry,
    Wait { until_ns: u64, start: bool },
    Exhausted,
}

/// Two retries, 1 h and 4 h after the failures; once another boot followed an attempt, one retry in
/// all, 4 h into a boot. A wait counts only on the boot that set it, and one that ends later than a
/// whole wait from now was never set by this rule: it starts again.
pub fn ladder(unproven: &Unproven, now_ns: u64) -> Ladder {
    let (retries, hours) = match (unproven.rebooted, unproven.attempts) {
        (true, _) => (1, 4),
        (false, 0 | 1) => (2, 1),
        (false, _) => (2, 4),
    };
    if unproven.attempts > retries {
        return Ladder::Exhausted;
    }
    let latest = now_ns.saturating_add(hours * HOUR_NS);
    match unproven.not_before_ns.filter(|until| *until <= latest) {
        Some(until) if until <= now_ns => Ladder::Retry,
        Some(until_ns) => Ladder::Wait {
            until_ns,
            start: false,
        },
        None => Ladder::Wait {
            until_ns: latest,
            start: true,
        },
    }
}

/// The gate's decision over every section it reached.
pub fn decide(facts: &Facts) -> Decision {
    let mut decision = facts.admission.as_ref().map(admission).unwrap_or_default();
    if decision.refused.is_none() {
        let battery = facts.battery.as_ref().and_then(battery).map(str::to_owned);
        decision.refused = battery.or_else(|| facts.operation.as_ref().and_then(operation));
    }
    decision
}

fn admission(facts: &Admission) -> Decision {
    if let Some(reason) = kernel(facts) {
        return Decision {
            refused: Some(reason.to_owned()),
            ..Decision::default()
        };
    }
    let Some(unproven) = &facts.unproven else {
        return Decision::default();
    };
    if unproven.trial {
        return Decision {
            guard: GuardStep::Clear,
            ..Decision::default()
        };
    }
    match ladder(unproven, facts.now_ns) {
        Ladder::Retry => Decision::default(),
        Ladder::Wait { until_ns, start } => Decision {
            refused: Some("sleep_recovery_required".to_owned()),
            guard: if start {
                GuardStep::StartWait
            } else {
                GuardStep::Keep
            },
            not_before_ns: Some(until_ns),
        },
        Ladder::Exhausted => Decision {
            refused: Some("sleep_retries_exhausted".to_owned()),
            ..Decision::default()
        },
    }
}

/// Why this kernel cannot sleep now.
fn kernel(facts: &Admission) -> Option<&'static str> {
    let is = |value: &Option<String>, wanted: &str| value.as_deref() == Some(wanted);
    let trusted = facts.taint.is_some_and(|taint| taint & !TAINT_WARN == 0);
    if is(&facts.battery_status, "Charging") {
        Some("charger_active")
    } else if !is(&facts.sleep_abi, "1") {
        Some("physical_qualification_required")
    } else if !trusted || !is(&facts.broken, "0") || !facts.mem {
        Some("kernel_sleep_unavailable")
    } else if !facts.pm_test_none {
        Some("pm_test_in_progress")
    } else if !is(&facts.backstop_provider, "1") {
        Some("kernel_sleep_unavailable")
    } else if !is(&facts.backstop_armed_s, "0") || !is(&facts.backstop_running, "0") {
        Some("pm_test_in_progress")
    } else if facts
        .retry_not_before_ns
        .is_some_and(|until| facts.now_ns < until)
    {
        Some("kernel_prepare_retry_wait")
    } else {
        None
    }
}

fn battery(facts: &Battery) -> Option<&'static str> {
    let status = facts.status.as_deref();
    if facts.cable.as_deref() != Some("0") {
        // POWER-FINAL-16 Defect C (archive 109): VBUS from a powered-off or sleeping PC with
        // nothing charging must not hold the Y2 awake. Sleep while the cable is in only when no
        // host uses the gadget and the charger is idle (Full, or inhibited/paused).
        if !matches!(status, Some("Full" | "Not charging")) || facts.usb_host {
            return Some("charger_or_usb_active");
        }
    } else if status != Some("Discharging") {
        return Some("battery_state_unavailable");
    }
    // F55: Low (20 %) and Critical (10 %) may sleep; asleep drains ~8 mA, awake and dark far more.
    // Every sleep returns within the 30-min SPM maintenance timer and admits again here, so a
    // sleeping player still reaches the low-battery power-off (shutdown_soc / critical_uv) awake.
    if !facts.safety_this_boot
        || !facts
            .sample_age_ns
            .is_some_and(|age| (0..=10_000_000_000).contains(&age))
        || !matches!(
            facts.safety_state.as_deref(),
            Some("Normal" | "Low" | "Critical")
        )
    {
        return Some("battery_safety_owner");
    }
    if reserve(facts) {
        return Some("battery_reserve");
    }
    matches!(
        facts.shutdown.as_deref(),
        Some("ShutdownPending" | "Executing" | "Failed")
    )
    .then_some("shutdown_in_progress")
}

/// F55 (189640af): one loaded sample at 3.56-3.58 V (37 %) refused every sleep below recover_uv.
/// Judge the filtered voltage and refuse only where the low-battery owner is about to power off
/// (power.LowBattery).
fn reserve(facts: &Battery) -> bool {
    let (Some(policy), Some(voltage)) = (&facts.policy, facts.voltage_uv) else {
        return true;
    };
    let level = facts.filtered_uv.filter(|f| *f > 0).unwrap_or(voltage);
    let trusted = matches!(
        facts.confidence.as_deref(),
        Some("hardware" | "calibrated_estimate")
    );
    let flat = policy.schema2
        && trusted
        && facts
            .percent
            .is_some_and(|percent| percent <= policy.shutdown_soc);
    level <= policy.critical_uv || flat
}

fn operation(facts: &Operation) -> Option<String> {
    if !facts.update_done {
        return Some("firmware_update".to_owned());
    }
    if facts.maintenance_pending {
        return Some("maintenance_recovery".to_owned());
    }
    let leases = facts.leases.as_ref()?;
    leases
        .held
        .iter()
        .find(|lease| lease.class != "Idle" && lease.remaining_ms > 0)
        .map(|lease| format!("workload_{}", lease.class))
        .or_else(|| (!leases.readable).then(|| "workload_owner_unavailable".to_owned()))
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod rules_tests;
