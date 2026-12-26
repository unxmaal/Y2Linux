//! The real `service-daemon` below a fixture root and the player's requests: what its end, a second
//! one and a missing socket do. A script in the fixture stands in for the `y2-platform` it starts.
// SPDX-License-Identifier: GPL-2.0-only
mod common;

use common::{Fixture, BINARY};
use std::{
    fs,
    io::{Read, Write},
    os::unix::net::UnixStream,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/y2/request.sock";
const PATIENCE: Duration = Duration::from_secs(20);

/// A daemon this test started, and ends.
struct Daemon(Child);

impl Daemon {
    fn start(fixture: &Fixture) -> Daemon {
        let daemon = Command::new(BINARY)
            .arg("service-daemon")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("Y2_ROOT", &fixture.root)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        Daemon(daemon)
    }

    fn terminate(&mut self, fixture: &Fixture) {
        // A whole pass, so its handlers are there.
        until("a pass", || fixture.exists("/run/y2/time-status.json"));
        // Not waited for yet, so the pid is still its own.
        let _ = y2p_core::sys::kill(self.0.id() as i32, libc::SIGTERM);
        assert!(self.0.wait().unwrap().success());
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(Duration::from_millis(5));
    }
}

/// A fixture whose `y2-platform` says what becomes of it: `began`, then `stopped` at a SIGTERM or
/// `ended` once there is a file `go`.
fn fixture() -> Fixture {
    let fixture = Fixture::new();
    fixture.put("/proc/sys/kernel/random/boot_id", "boot-a\n");
    fixture.put_mode(
        "/usr/sbin/y2-platform",
        "#!/bin/sh
        here=${0%/usr/sbin/y2-platform}
        [ $1 = status ] && echo here && exit
        trap 'echo > $here/stopped; exit' TERM
        echo > $here/began
        while [ -d $here ] && [ ! -e $here/go ]; do sleep 0.02; done
        echo > $here/ended\n",
        0o755,
    );
    fixture
}

fn send(fixture: &Fixture, request: &str) -> Option<UnixStream> {
    let mut client = UnixStream::connect(fixture.path(SOCKET)).ok()?;
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    writeln!(client, "{{\"op\":\"{request}\"}}").ok()?;
    Some(client)
}

fn status(fixture: &Fixture) -> Option<String> {
    let mut answer = String::new();
    send(fixture, "status")?.read_to_string(&mut answer).ok()?;
    Some(answer)
}

fn until_served(fixture: &Fixture) {
    let expected = "{\"exit\":0,\"failure\":null}\nhere\n";
    until("an answer (nothing listens)", || {
        status(fixture).as_deref() == Some(expected)
    });
}

/// A daemon that runs `request`; the connection stays open.
fn running(request: &str) -> (Fixture, Daemon, UnixStream) {
    let fixture = fixture();
    let daemon = Daemon::start(&fixture);
    until_served(&fixture);
    let client = send(&fixture, request).unwrap();
    until("began", || fixture.exists("/began"));
    (fixture, daemon, client)
}

#[test]
fn a_second_daemon_leaves_the_first_ones_socket() {
    let fixture = fixture();
    let _first = Daemon::start(&fixture);
    until_served(&fixture);
    let mut second = Daemon::start(&fixture);
    assert_eq!(second.0.wait().unwrap().code(), Some(1));
    assert!(status(&fixture).is_some_and(|answer| answer.ends_with("here\n")));
}

#[test]
fn a_download_ends_with_the_daemon() {
    for killed in [true, false] {
        let (fixture, mut daemon, _client) = running("update_stage");
        if killed {
            daemon.0.kill().unwrap();
        } else {
            daemon.terminate(&fixture);
        }
        until("stopped", || fixture.exists("/stopped"));
        assert!(!fixture.exists("/ended"));
    }
}

#[test]
fn a_repair_does_not() {
    for killed in [true, false] {
        let (fixture, mut daemon, _client) = running("media_repair");
        if killed {
            daemon.0.kill().unwrap();
            daemon.0.wait().unwrap();
        } else {
            daemon.terminate(&fixture);
        }
        fixture.put("/go", "");
        until("ended", || fixture.exists("/ended"));
        assert!(!fixture.exists("/stopped"));
    }
}

#[test]
fn the_listener_sleeps_until_a_client_comes() {
    let fixture = fixture();
    let daemon = Daemon::start(&fixture);
    until_served(&fixture);
    let tasks = format!("/proc/{}/task", daemon.0.id());
    // How often each thread of this name gave up the processor to wait.
    let waits = |thread: &str| -> Vec<String> {
        let tasks = fs::read_dir(&tasks).unwrap().flatten();
        tasks
            .filter_map(|task| fs::read_to_string(task.path().join("status")).ok())
            .filter(|status| status.starts_with(&format!("Name:\t{thread}\n")))
            .filter_map(|status| {
                status
                    .lines()
                    .find(|l| l.starts_with("volun"))
                    .map(Into::into)
            })
            .collect()
    };
    until("the last connection's end", || waits("request").is_empty());
    let before = waits("requests");
    assert_eq!(before.len(), 1);
    thread::sleep(Duration::from_millis(300));
    assert_eq!(waits("requests"), before);
    assert!(status(&fixture).is_some());
    until("a wake", || waits("requests") != before);
}

#[test]
fn a_socket_that_cannot_be_made_does_not_end_the_daemon() {
    let fixture = fixture();
    fixture.put(SOCKET, "not a socket");
    let mut daemon = Daemon::start(&fixture);
    daemon.terminate(&fixture);
    let mut said = String::new();
    let mut stderr = daemon.0.stderr.take().unwrap();
    stderr.read_to_string(&mut said).unwrap();
    let expected = "service-daemon: requests: unsafe_request_socket_path\n";
    assert_eq!(said, expected);
    assert_eq!(fixture.read(SOCKET), "not a socket");
}
