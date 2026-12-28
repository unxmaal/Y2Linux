//! The switch, and what is said of the login.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::tests::{clock, player, WIFI};
use super::*;
use crate::testing::{failed, ok};
use serde_json::{json, Value};
use std::collections::VecDeque;

fn printed(outcome: Outcome) -> Value {
    serde_json::from_str(&outcome.map_err(|e| e.message()).unwrap().stdout).unwrap()
}
fn refused(outcome: Outcome) -> String {
    outcome.map(|r| r.stdout).unwrap_err().message()
}
fn asked(args: &[&str], answer: &Value) -> (Vec<String>, command::Outcome) {
    ok(&[&CLIENT, args].concat(), &answer.to_string())
}
const STATUS: [&str; 3] = ["status", "--json", "--peers=false"];

#[test]
fn it_is_not_switched_on_when_it_cannot_run() {
    let fixture =
        player(&clock()).with_answers(vec![failed(&[SERVICE, "start"], "command_failed")]);
    assert_eq!(refused(on(&fixture.root, None)), "tailnet_not_started");
    fixture.remove(DAEMON);
    assert_eq!(refused(on(&fixture.root, None)), "tailnet_not_installed");
    assert_eq!(status(&fixture.root).state, "Unavailable");
}

#[test]
fn a_login_gives_its_address_and_a_name_only_when_in() {
    let url = "https://login.example/a/1";
    let up = [
        "up",
        "--reset",
        "--accept-dns=false",
        "--hostname=y2",
        "--timeout=8s",
    ];
    let own = [&up[..], &["--login-server=https://own.example"]].concat();
    let mut answers = VecDeque::from([
        asked(
            &STATUS,
            &json!({"BackendState": "NeedsLogin", "AuthURL": "",
            "Self": {"DNSName": "", "TailscaleIPs": null}}),
        ),
        failed(&[&CLIENT[..], &own].concat(), "command_failed"),
        asked(
            &STATUS,
            &json!({"BackendState": "NeedsLogin", "AuthURL": url}),
        ),
        asked(
            &STATUS,
            &json!({"BackendState": "Running", "AuthURL": "", "Self":
            {"DNSName": "y2.tail.example.", "TailscaleIPs": ["100.64.0.2", "fd7a::2"]}}),
        ),
        asked(&STATUS, &json!({"BackendState": "NeedsLogin"})),
        failed(&[&CLIENT[..], &up].concat(), "command_failed"),
        asked(&STATUS, &json!({"BackendState": "NeedsLogin"})),
    ]);
    let fixture = player(&clock()).responding(move |argv, _| {
        let (expected, answer) = answers.pop_front().unwrap();
        assert_eq!(argv, expected);
        answer
    });
    fixture.put(ALWAYS, "{}");
    let root = &fixture.root;
    assert_eq!(refused(login(root, Some("--ssh"))), "server_not_an_address");
    let waiting = printed(login(root, Some("https://own.example")));
    assert_eq!(
        (&waiting["state"], &waiting["login_url"]),
        (&json!("NeedsLogin"), &json!(url))
    );
    let online = status(root);
    assert_eq!(online.state, "Online");
    assert_eq!(online.name.as_deref(), Some("y2.tail.example"));
    assert_eq!(online.address.as_deref(), Some("100.64.0.2"));
    assert_eq!(online.login_url, None);
    assert_eq!(refused(login(root, None)), "no_login_address");
    fixture.put(WIFI, "down");
    assert_eq!(refused(login(root, None)), "tailnet_not_running");
}

#[test]
fn signing_out_leaves_nothing_of_the_login() {
    let fixture = player(&clock());
    fixture.put(ALWAYS, "{}").put(WIFI, "down");
    fixture.put("/data/tailnet/tailscaled.state", "secret");
    let answer = printed(logout(&fixture.root));
    assert_eq!(answer, json!({"state": "SignedOut", "network_told": false}));
    assert!(!fixture.exists("/data/tailnet"));
    assert_eq!(choice(&fixture.root), Choice::Off);
    printed(logout(&fixture.root));
}

#[test]
fn an_answer_it_cannot_read_is_not_taken_for_a_start() {
    let answer = asked(&STATUS, &json!({"BackendState": "Running", "Self": 5}));
    let fixture = player(&clock()).responding(move |_, _| answer.1.clone());
    fixture.put(ALWAYS, "{}");
    assert_eq!(status(&fixture.root).state, "Unknown");
}

#[test]
fn off_until_asked_and_a_timed_switch_ends() {
    let time = clock();
    let fixture = player(&time).with_answers(vec![
        ok(&[SERVICE, "start"], ""),
        failed(&[&CLIENT[..], &STATUS].concat(), "command_failed"),
        ok(&[SERVICE, "start"], ""),
        failed(&[&CLIENT[..], &STATUS].concat(), "command_failed"),
    ]);
    let root = &fixture.root;
    assert_eq!(printed(Reply::unsorted(&status(root), 0))["state"], "Off");
    assert_eq!(refused(on(root, Some(0))), "minutes_out_of_range");
    assert_eq!(
        refused(on(root, Some(7 * 24 * 60 + 1))),
        "minutes_out_of_range"
    );
    assert_eq!(choice(root), Choice::Off);
    assert_eq!(printed(on(root, None))["state"], "Starting");
    assert_eq!(choice(root), Choice::On);
    // A time replaces "always": the player is not left open after it.
    assert_eq!(printed(on(root, Some(30)))["ends_in"], 1800);
    assert_eq!(choice(root), Choice::For(1800.0));
    *time.0.lock().unwrap() = 1900.0;
    assert_eq!(choice(root), Choice::Off);
}

#[test]
fn the_start_script_looks_at_the_same_switch() {
    let overlay = "../../../buildroot/board/y2/production-overlay";
    let script = fs::read_to_string(format!("{overlay}{SERVICE}")).unwrap();
    for file in [ALWAYS, TIMED] {
        assert!(script.contains(&format!("[ -e {file} ]")), "{file}");
    }
}
