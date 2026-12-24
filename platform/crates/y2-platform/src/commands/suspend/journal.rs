//! The power journal row every suspend receipt writes (`PowerJournal(ctx).observe('Suspend', battery,
//! event='suspend_<stage>')` in `suspend_record.record`): bounded incident history on Y2DATA, compact
//! JSON in insertion order (not sorted), one durable row per stage.
//!
//! A fresh `PowerJournal` changes nothing in `observe_usb` (its first call only takes the UDC
//! signature) and always writes, because an event is given. Every failure is counted and dropped:
//! a journal failure must never delay or disable battery protection.
//!
//! The sleep gates' decisions go to the same file, each with its facts (`decision`).
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    rules::{Decision, Facts},
    E,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use y2p_core::{lenient, Root};

/// A plain value in a row: its objects sorted (a dict that came from a sorted record).
pub fn plain(value: Value) -> Value {
    y2p_core::json::sorted(value)
}

/// One `suspend_<stage>` row. `battery` is `/run/y2/power.json`'s `battery` (or `{}`).
pub fn suspend(root: &Root, battery: &Value, event: &str) -> Result<bool, E> {
    let now = super::monotonic();
    // signature = (state, battery.get('status'), battery.get('charging')): outside the try.
    if !battery.is_object() {
        return Err(E::Invalid("invalid_battery_record".to_owned()));
    }
    match row(root, battery, event, now) {
        Ok(written) => Ok(written),
        Err(error) if error.is_recorded_failure() => Ok(false),
        Err(error) => Err(error),
    }
}

fn row(root: &Root, battery: &Value, event: &str, now: f64) -> Result<bool, E> {
    // Do not create persistent state on an unverified/missing data mount.
    if !y2p_core::mounts::data_ready(root) {
        return Ok(false);
    }
    use crate::commands::power::journal;
    // A row that cannot be made or written is counted and dropped, as an OS error is.
    let written = journal::row(root, event, "Suspend", battery, None, now)
        .and_then(|row| journal::append(root, &row, true));
    written
        .map(|()| true)
        .map_err(|_| E::value("power_journal_row_dropped"))
}

/// One gate's decision with the facts it was made from: `rules::decide` on them gives it again.
#[derive(Serialize, Deserialize, Debug, PartialEq)]
pub struct Decided {
    pub schema: i64,
    pub event: String,
    pub wall_time: f64,
    pub monotonic_s: f64,
    pub boottime_s: f64,
    pub boot_id: Option<String>,
    /// `request`, `helper` or `entry`.
    pub gate: String,
    /// `admitted`, or the refusal's reason.
    pub outcome: String,
    /// When the next attempt after an unproven one may come (CLOCK_BOOTTIME).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_before_ns: Option<u64>,
    /// The same refusals since the last line of it.
    pub repeats: u64,
    pub facts: Facts,
}

pub const DECISION: &str = "sleep_decision";
pub const ADMITTED: &str = "admitted";
/// When each refusal was last written on this boot (tmpfs).
const WRITTEN: &str = "/run/y2/sleep-decisions.json";
// A refusal repeats at every request; its line comes once an hour.
const REPEAT_NS: u64 = 3600 * 1_000_000_000;

#[derive(Serialize, Deserialize, Default)]
struct Written {
    #[serde(default, deserialize_with = "lenient::count")]
    boottime_ns: Option<u64>,
    #[serde(default)]
    repeats: u64,
}

/// Keep a decision. It never fails a sleep: a line that cannot be written is dropped.
pub fn decision(root: &Root, gate: &str, facts: &Facts, decision: &Decision) {
    if !y2p_core::mounts::data_ready(root) {
        return;
    }
    let now = root.clock().boottime_ns();
    let mut row = Decided {
        schema: 1,
        event: DECISION.to_owned(),
        wall_time: super::wall(),
        monotonic_s: root.clock().monotonic(),
        boottime_s: now as f64 / 1e9,
        boot_id: root.boot_id(),
        gate: gate.to_owned(),
        outcome: decision.refused.clone().unwrap_or(ADMITTED.to_owned()),
        not_before_ns: decision.not_before_ns,
        repeats: 0,
        facts: facts.clone(),
    };
    if decision.refused.is_none() {
        let _ = power(root, &row);
        return;
    }
    let mut written: BTreeMap<String, Written> = lenient::read(root.json_object(WRITTEN));
    let last = written
        .entry(format!("{gate}:{}", row.outcome))
        .or_default();
    let recent = last
        .boottime_ns
        .is_some_and(|at| at <= now && now - at < REPEAT_NS);
    row.repeats = last.repeats;
    if recent {
        last.repeats += 1;
    } else if power(root, &row).is_ok() {
        *last = Written {
            boottime_ns: Some(now),
            repeats: 0,
        };
    }
    let _ = E::atomic_json(&root.path(WRITTEN), &written, false);
}

// Not synced: the stage row that follows every decision syncs the same file.
fn power(root: &Root, row: &Decided) -> Result<(), crate::commands::power::journal::Dropped> {
    crate::commands::power::journal::append(root, row, false)
}
