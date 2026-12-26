//! What each user may ask on the power socket, and for how long. Nothing here executes an intent.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use serde_json::json;
use std::io::{BufRead, BufReader, Write};

const ROOT: u32 = 0;
const PLAYER: u32 = 991;
const REBORN: i64 = 123;

/// A fixture on which Reborn runs as process 123.
fn player() -> (Fixture, Coordinator) {
    let fixture = Fixture::new();
    fixture
        .put("/proc/sys/kernel/random/boot_id", "one")
        .put("/run/y2/player/process.pid", "123")
        .put(
            "/proc/123/stat",
            &format!("123 (reborn) S {} 900", ["0"; 18].join(" ")),
        );
    let exe = fixture.path("/proc/123/exe");
    std::os::unix::fs::symlink(fixture.path("/usr/bin/reborn"), exe).unwrap();
    let coordinator = Coordinator::new(&fixture.root);
    (fixture, coordinator)
}

fn answer(client: &UnixStream) -> Value {
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).unwrap();
    serde_json::from_str(&line).expect(&line)
}

/// The answer to `request` from process `pid` of user `uid`, read only after it was served.
fn ask(c: &mut Coordinator, (pid, uid): (i64, u32), request: &Value) -> Value {
    let (mut client, server) = UnixStream::pair().unwrap();
    client.write_all(format!("{request}\n").as_bytes()).unwrap();
    serve(server, Ok((pid, uid)), c);
    answer(&client)
}

/// The answer to one request on a player of its own.
fn alone(uid: u32, request: &Value) -> Value {
    let (_fixture, mut c) = player();
    ask(&mut c, (REBORN, uid), request)
}

/// The answer to `text` written `size` bytes at a time with `pause` between, and the time it took.
fn in_parts(text: &str, size: usize, pause: Duration) -> (Value, Duration) {
    let (_fixture, mut c) = player();
    let (client, server) = UnixStream::pair().unwrap();
    let (mut writer, text) = (client.try_clone().unwrap(), text.to_owned());
    let start = Instant::now();
    let thread = std::thread::spawn(move || {
        for part in text.as_bytes().chunks(size) {
            if writer.write_all(part).is_err() {
                return;
            }
            std::thread::sleep(pause);
        }
        let _ = writer.shutdown(std::net::Shutdown::Write);
    });
    serve(server, Ok((REBORN, ROOT)), &mut c);
    let took = start.elapsed();
    thread.join().unwrap();
    (answer(&client), took)
}

#[test]
fn a_request_that_dribbles_does_not_hold_up_the_battery_check() {
    // A busy machine may be late once; a daemon that waits is late every time.
    let mut seen = Vec::new();
    for _ in 0..5 {
        let (answer, took) = in_parts(&"x".repeat(20), 1, Duration::from_millis(100));
        assert_eq!(answer["ok"], false);
        if answer["error"] == "timed out" && took <= Duration::from_millis(500) {
            return;
        }
        seen.push((answer, took));
    }
    panic!("held for too long: {seen:?}");
}

/// Guard: a request in two parts was served before there was a limit.
#[test]
fn a_request_in_two_parts_is_served() {
    let text = "{\"action\": \"reboot\", \"reason\": \"update\"}\n";
    let served = (0..5).any(|_| in_parts(text, 21, Duration::from_millis(100)).0["ok"] == true);
    assert!(served);
}

#[test]
fn the_player_may_ask_for_what_it_asks_today() {
    for action in ["poweroff", "reboot"] {
        let (_fixture, mut c) = player();
        let me = (REBORN, PLAYER);
        let asked = ask(&mut c, me, &json!({"action": action, "reason": "user"}));
        assert_eq!(asked["ok"], true, "{asked}");
        assert_eq!(asked["result"]["action"], action);
        let ready = json!({"operation": "ack", "id": asked["result"]["id"], "outcome": "Ready"});
        // Another process of the same user is not the one that was asked.
        let other = ask(&mut c, (REBORN + 1, PLAYER), &ready);
        assert_eq!(other["error"], "ack_client_identity_changed");
        let acknowledged = ask(&mut c, me, &ready);
        let outcome = &acknowledged["result"]["acknowledgement"]["outcome"];
        assert_eq!(outcome, "Ready", "{acknowledged}");
    }
    for (request, error) in [
        (json!({"action": "halt"}), "invalid_shutdown_request"),
        (json!({"action": "Poweroff"}), "invalid_shutdown_request"),
        (json!({"action": null}), "invalid_shutdown_request"),
        (json!({"reason": "user"}), "invalid_shutdown_request"),
        (json!({"operation": "status"}), "invalid_shutdown_request"),
        (json!({"operation": "ack"}), "missing_id"),
        (json!({"operation": "ack", "id": "x"}), "missing_outcome"),
        (json!(["poweroff"]), "invalid_request"),
    ] {
        assert_eq!(alone(PLAYER, &request)["error"], error, "{request}");
    }
}

#[test]
fn the_players_reason_is_always_user() {
    for reason in [
        json!("low_battery"),
        json!("update"),
        json!("service"),
        json!("nonsense"),
        json!(null),
    ] {
        let (fixture, mut c) = player();
        let request = json!({"action": "poweroff", "reason": reason});
        let answer = ask(&mut c, (REBORN, PLAYER), &request);
        assert_eq!(answer["result"]["reason"], "user", "{request}: {answer}");
        assert_eq!(fixture.json("/run/y2/shutdown.json")["reason"], "user");
    }
}

#[test]
fn another_user_is_refused() {
    let request = json!({"action": "poweroff"});
    for uid in [990, 992, 1000, u32::MAX] {
        let (fixture, mut c) = player();
        let answer = ask(&mut c, (REBORN, uid), &request);
        assert_eq!(answer["error"], "owner_privilege_required", "{uid}");
        assert!(!fixture.exists("/run/y2/shutdown.json"), "{uid}");
    }
    // The user makes the difference, not the request.
    assert_eq!(alone(PLAYER, &request)["ok"], true);
}

/// Guard: root's requests and refusals are what they were.
#[test]
fn root_may_ask_for_what_it_asked() {
    for reason in ["user", "low_battery", "update", "service"] {
        let answer = alone(ROOT, &json!({"action": "reboot", "reason": reason}));
        assert_eq!(answer["result"]["reason"], reason);
    }
    let unnamed = alone(ROOT, &json!({"action": "poweroff"}));
    assert_eq!(unnamed["result"]["reason"], "user");
    for request in [
        json!({"action": "poweroff", "reason": null}),
        json!({"action": "poweroff", "reason": "nonsense"}),
        json!({"action": "halt"}),
    ] {
        let answer = alone(ROOT, &request);
        assert_eq!(answer["error"], "invalid_shutdown_request", "{request}");
    }
}
