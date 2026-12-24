//! Recorded decisions judged again by the rules as they are now. `tools/reports/sleep_replay.py` runs
//! `the_journal_given_replays` on the journal of an error report (`Y2_SLEEP_JOURNAL`).
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    journal::{Decided, ADMITTED, DECISION},
    rules::decide,
};
use serde_json::Value;

/// How many decisions `text` holds, and a line for each that the rules now answer differently.
fn replay(text: &str) -> (usize, Vec<String>) {
    let (mut count, mut different) = (0, Vec::new());
    for (number, line) in text.lines().enumerate() {
        // The first line of a report's journal may be cut.
        let Ok(row) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if row["event"] != DECISION {
            continue;
        }
        count += 1;
        let at = number + 1;
        let Ok(recorded) = serde_json::from_value::<Decided>(row) else {
            different.push(format!("line {at}: the facts do not read"));
            continue;
        };
        let now = decide(&recorded.facts);
        let outcome = now.refused.as_deref().unwrap_or(ADMITTED);
        if (outcome, now.not_before_ns) != (&recorded.outcome, recorded.not_before_ns) {
            let (gate, was) = (&recorded.gate, &recorded.outcome);
            different.push(format!("line {at}: {gate}: {was} -> {outcome}"));
        }
    }
    (count, different)
}

const RECORDED: &str = include_str!("fixtures/sleep-decisions.jsonl");

#[test]
fn a_recorded_journal_replays_to_the_same_decisions() {
    assert_eq!(replay(RECORDED), (9, Vec::new()));
    for reason in ["sleep_recovery_required", "sleep_retries_exhausted"] {
        assert!(RECORDED.contains(reason));
    }
}

#[test]
fn a_replay_names_what_changed() {
    let changed = RECORDED.replace("charger_active", "battery_reserve");
    let (_, different) = replay(&changed);
    assert_eq!(
        different,
        ["line 9: request: battery_reserve -> charger_active"]
    );
    let (_, unread) = replay(&RECORDED.replace("\"now_ns\"", "\"then_ns\""));
    assert!(unread.iter().all(|line| line.ends_with("do not read")));
    assert!(!unread.is_empty());
}

#[test]
fn the_journal_given_replays() {
    let Some(path) = std::env::var_os("Y2_SLEEP_JOURNAL") else {
        return;
    };
    let (count, different) = replay(&std::fs::read_to_string(path).unwrap());
    println!("sleep decisions replayed: {count}");
    assert!(different.is_empty(), "\n{}", different.join("\n"));
}
