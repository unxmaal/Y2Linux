//! The shutdown intent as the live state `shutdown`.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;

const OLD: &str = "/run/y2/shutdown.json";
const STATE: &str = "/run/y2-live/shutdown.json";

fn player() -> Fixture {
    let fixture = Fixture::new();
    fixture
        .put("/proc/sys/kernel/random/boot_id", "one")
        .put("/run/y2/player/process.pid", "123")
        .put(
            "/proc/123/stat",
            &format!("123 (reborn) S {} 900", ["0"; 18].join(" ")),
        );
    std::os::unix::fs::symlink(
        fixture.path("/usr/bin/reborn"),
        fixture.path("/proc/123/exe"),
    )
    .unwrap();
    fixture
}

fn text(fixture: &Fixture, path: &str) -> String {
    std::fs::read_to_string(fixture.path(path)).expect(path)
}

#[test]
fn a_request_and_its_answer_are_states() {
    let fixture = player();
    let mut c = Coordinator::new(&fixture.root);
    let intent = c.request(Some("reboot"), Some("update"), 10).unwrap();
    assert_eq!(text(&fixture, STATE), text(&fixture, OLD));
    c.ack(Some(&intent.id), 123, Some("Ready")).unwrap();
    assert!(text(&fixture, OLD).contains("Ready"));
    assert_eq!(text(&fixture, STATE), text(&fixture, OLD));
}

#[test]
fn a_state_that_cannot_be_written_does_not_stop_a_shutdown() {
    let fixture = player();
    fixture.put("/run/y2-live", "in the way");
    let mut c = Coordinator::new(&fixture.root);
    let intent = c.request(Some("poweroff"), Some("user"), 10).unwrap();
    assert!(text(&fixture, OLD).contains(&intent.id));
}
