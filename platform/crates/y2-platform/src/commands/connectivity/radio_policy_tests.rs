//! The Wi-Fi power-save policy: what tests/test_radio_policy.py checked of the Python platform
//! (radio_policy.wifi_policy). The fixture's `iw` answers are fixed per call, so cfg80211's flag is
//! given as it reads before and after the set.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::{failed, ok, Fixture};
use serde_json::{json, Value};

const GET: [&str; 5] = ["/usr/sbin/iw", "dev", "wlan0", "get", "power_save"];

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    fixture
}

/// `wifi_policy(root, activity)` with cfg80211's flag reading `enabled`; the record and whether a
/// set was sent.
fn policy(fixture: &Fixture, enabled: bool, activity: Option<Value>) -> (Value, bool) {
    let state = if enabled { "on" } else { "off" };
    let answers = vec![
        ok(&GET, &format!("Power save: {state}")),
        ok(
            &["/usr/sbin/iw", "dev", "wlan0", "set", "power_save", "on"],
            "",
        ),
        ok(
            &["/usr/sbin/iw", "dev", "wlan0", "set", "power_save", "off"],
            "",
        ),
    ];
    let heavy = activity.is_some_and(|a| a["wifi_heavy_transfer"] == json!(true));
    let root = fixture.root.clone().with_answers(answers);
    let value = json!(wifi_policy(&root, heavy).unwrap());
    let set = root
        .calls()
        .iter()
        .any(|(argv, _)| argv.iter().any(|a| a == "set"));
    (value, set)
}

fn applied(value: &Value) -> bool {
    value.get("applied") == Some(&json!(true))
}

#[test]
fn standard_ps_has_readback_and_failure_is_not_success() {
    let fixture = fixture();
    fixture.put_json(
        "/data/network/power-save.json",
        &json!({"schema": 1, "mode": "standard"}),
    );
    let (value, _) = policy(&fixture, true, None);
    assert_eq!(value.get("enabled"), Some(&json!(true)));
    assert_eq!(value.get("state"), Some(&json!("Ready")));
    let root = fixture
        .root
        .clone()
        .with_answers(vec![failed(&GET, "timeout")]);
    let value = wifi_policy(&root, false).unwrap();
    assert_eq!(value.enabled, None);
}

#[test]
fn set_only_on_change_and_reestablish_after_epoch_or_interface_change() {
    let fixture = fixture();
    fixture.put_json(
        "/data/network/power-save.json",
        &json!({"schema": 1, "mode": "standard"}),
    );
    assert!(applied(&policy(&fixture, true, None).0));
    let (value, set) = policy(&fixture, true, None);
    assert!(!applied(&value));
    assert_eq!(
        value.get("requested_driver_profile"),
        Some(&json!("FAST_PSP"))
    );
    assert!(!set);
    // An external change, new association or interface recreation requires a fresh firmware command
    // even when the cfg80211 flag already agrees.
    assert!(applied(&policy(&fixture, false, None).0));
    // (The fixture's flag still read off after that set: established again, then left alone.)
    assert!(applied(&policy(&fixture, true, None).0));
    assert!(!applied(&policy(&fixture, true, None).0));
    fixture.put("/run/y2/wifi-epoch", "new-lease");
    assert!(applied(&policy(&fixture, true, None).0));
    assert!(!applied(&policy(&fixture, true, None).0));
    fixture.put("/sys/class/net/wlan0/ifindex", "5");
    assert!(applied(&policy(&fixture, true, None).0));
    assert!(!applied(&policy(&fixture, true, None).0));
}

#[test]
fn automatic_ps_conservative_default_and_heavy_transfer_hook() {
    // The Coexistence half (the heavy-transfer observation) is the service daemon's
    // (service/daemon_connectivity_tests.rs).
    let fixture = fixture();
    assert_eq!(
        policy(&fixture, false, None).0.get("enabled"),
        Some(&json!(false))
    );
    fixture.put_json(
        "/data/network/power-save.json",
        &json!({"schema": 1, "mode": "automatic", "automatic_standard": true}),
    );
    let (value, _) = policy(&fixture, true, None);
    assert_eq!(value.get("requested"), Some(&json!(true)));
    assert_eq!(value.get("enabled"), Some(&json!(true)));
    let (value, _) = policy(&fixture, false, Some(json!({"wifi_heavy_transfer": true})));
    assert_eq!(value.get("requested"), Some(&json!(false)));
    assert_eq!(value.get("enabled"), Some(&json!(false)));
}

/// `/run/y2/radiod-state.json` with one Bluetooth stream, playing or not.
pub(crate) fn radiod_state(running: bool) -> Value {
    use y2p_contract::radiod::{Bluetooth, Pcm, State};
    let pcm = Pcm {
        running: Some(running),
        ..Pcm::default()
    };
    json!(State {
        schema: y2p_contract::radiod::SCHEMA.into(),
        sequence: 1,
        bluetooth: Bluetooth {
            pcms: vec![pcm],
            ..Bluetooth::default()
        },
        wifi: Default::default(),
    })
}

#[test]
fn a_new_wlan0_gets_its_power_save_while_music_plays_and_no_network_is_there() {
    let fixture = fixture();
    let root = &fixture.root;
    let mut timer = PolicyTimer::default();
    let searching = Some("SCANNING");
    fixture.put("/sys/class/net/wlan0/ifindex", "4");
    assert!(!timer.due(root, searching, 100.0), "silent and searching");
    fixture.put_json("/run/y2/radiod-state.json", &radiod_state(true));
    assert!(bluetooth_streams(root), "the fixture's state is read");
    assert!(timer.due(root, searching, 100.0));
    assert!(!timer.due(root, searching, 129.0));
    fixture.put("/sys/class/net/wlan0/ifindex", "5");
    assert!(timer.due(root, searching, 129.0), "a new interface");
    assert!(timer.due(root, searching, 159.0));
    fixture.put_json("/run/y2/radiod-state.json", &radiod_state(false));
    assert!(!timer.due(root, searching, 300.0));
    assert!(timer.due(root, Some("COMPLETED"), 300.0));
}
