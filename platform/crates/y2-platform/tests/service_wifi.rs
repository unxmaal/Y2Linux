//! The real `service-daemon` below a fixture root and the player's Wi-Fi requests: what it costs
//! while nobody asks, what clients that say nothing leave behind, and what it writes down.
// SPDX-License-Identifier: GPL-2.0-only
mod common;

use common::{Fixture, BINARY};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::FileTypeExt,
        net::{UnixDatagram, UnixStream},
    },
    path::Path,
    process::{Child, Command, Stdio},
    thread,
    time::{Duration, Instant},
};

const SOCKET: &str = "/run/y2/wifi.sock";
const PATIENCE: Duration = Duration::from_secs(20);
const SECRET: &str = "made-up-secret";

/// A daemon this test started, and ends.
struct Daemon(Child);

impl Daemon {
    fn start(fixture: &Fixture) -> Daemon {
        fixture.put("/proc/sys/kernel/random/boot_id", "boot-a\n");
        let daemon = Command::new(BINARY)
            .arg("service-daemon")
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            .env("LC_ALL", "C")
            .env("Y2_ROOT", &fixture.root)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let daemon = Daemon(daemon);
        until("a client (nothing listens)", || connect(fixture).is_some());
        daemon
    }

    /// How often each thread of this name gave up the processor to wait.
    fn waits(&self, thread: &str) -> Vec<String> {
        let tasks = fs::read_dir(format!("/proc/{}/task", self.0.id())).unwrap();
        tasks
            .flatten()
            .filter_map(|task| fs::read_to_string(task.path().join("status")).ok())
            .filter(|status| status.starts_with(&format!("Name:\t{thread}\n")))
            .filter_map(|status| {
                let mut lines = status.lines();
                lines.find(|l| l.starts_with("volun")).map(Into::into)
            })
            .collect()
    }

    fn no_client_left(&self, fixture: &Fixture) {
        until("no thread", || self.waits("wifi-client").is_empty());
        let left: Vec<_> = fs::read_dir(fixture.path("/run/y2"))
            .unwrap()
            .flatten()
            .filter(|entry| {
                let name = entry.file_name().into_string().unwrap();
                name.starts_with("wpa-") && name != "wpa-events.sock"
            })
            .collect();
        assert!(left.is_empty(), "{left:?}");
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

fn connect(fixture: &Fixture) -> Option<UnixStream> {
    let client = UnixStream::connect(fixture.path(SOCKET)).ok()?;
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    Some(client)
}

fn ask(client: &mut UnixStream, request: &str) -> String {
    writeln!(client, "{request}").unwrap();
    let mut line = String::new();
    BufReader::new(client).read_line(&mut line).unwrap();
    line
}

/// A supplicant that says OK, or nothing at all, until the test's end.
fn supplicant(fixture: &Fixture, answers: bool) {
    fs::create_dir_all(fixture.path("/run/wpa_supplicant")).unwrap();
    let socket = UnixDatagram::bind(fixture.path("/run/wpa_supplicant/wlan0")).unwrap();
    thread::spawn(move || {
        let mut data = [0; 8192];
        while let Ok((_, from)) = socket.recv_from(&mut data) {
            if let (true, Some(from)) = (answers, from.as_pathname()) {
                let _ = socket.send_to(b"OK\n", from);
            }
        }
    });
}

#[test]
fn the_listener_sleeps_until_a_client_comes() {
    let fixture = Fixture::new();
    let daemon = Daemon::start(&fixture);
    daemon.no_client_left(&fixture);
    // On a busy machine it may not be back in `accept` yet.
    let mut before = Vec::new();
    until("rest", || {
        before = daemon.waits("wifi-clients");
        // Longer than the pause after an `accept` that failed.
        thread::sleep(Duration::from_millis(1500));
        daemon.waits("wifi-clients") == before
    });
    assert_eq!(before.len(), 1);
    assert!(connect(&fixture).is_some());
    until("a wake", || daemon.waits("wifi-clients") != before);
}

#[test]
fn clients_that_say_or_read_nothing_hold_up_nobody() {
    let fixture = Fixture::new();
    let daemon = Daemon::start(&fixture);
    supplicant(&fixture, false);
    let mut clients = Vec::new();
    // Again when a slow machine let the first two run out before the last came.
    until("eight", || {
        clients.clear();
        daemon.no_client_left(&fixture);
        clients.extend((0..8).map(|_| connect(&fixture).unwrap()));
        writeln!(clients[0], "{{\"op\":\"status\"}}").unwrap();
        writeln!(clients[1], "{{\"op\":\"watch\"}}").unwrap();
        let soon = Instant::now() + Duration::from_secs(1);
        while daemon.waits("wifi-client").len() != 8 && Instant::now() < soon {
            thread::sleep(Duration::from_millis(5));
        }
        daemon.waits("wifi-client").len() == 8
    });
    // The daemon's loop goes on with its passes.
    for _ in 0..2 {
        fs::remove_file(fixture.path("/run/y2/time-status.json")).unwrap_or_default();
        until("a pass", || {
            fixture.path("/run/y2/time-status.json").exists()
        });
    }
    drop(clients);
    daemon.no_client_left(&fixture);
}

/// Every plain file below `folder` that holds `text`.
fn holding(folder: &Path, text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for entry in fs::read_dir(folder).unwrap().flatten() {
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            found.extend(holding(&entry.path(), text));
        } else if !kind.is_socket() {
            let data = fs::read(entry.path()).unwrap_or_default();
            if String::from_utf8_lossy(&data).contains(text) {
                found.push(entry.path().display().to_string());
            }
        }
    }
    found
}

#[test]
fn a_password_is_in_nothing_the_daemon_writes() {
    let fixture = Fixture::new();
    let mut daemon = Daemon::start(&fixture);
    supplicant(&fixture, true);
    let mut client = connect(&fixture).unwrap();
    let set = |password: &str| {
        format!("{{\"op\":\"set_password\",\"id\":0,\"password\":\"{password}\"}}")
    };
    let good = ask(&mut client, &set(SECRET));
    assert_eq!(good, "{\"ok\":true,\"text\":\"OK\\n\"}\n");
    for wrong in [
        set(&SECRET.repeat(9)),
        SECRET.into(),
        format!("[\"{SECRET}\"]"),
    ] {
        let refused = ask(&mut client, &wrong);
        assert_eq!(refused, "{\"ok\":false,\"reason\":\"invalid_request\"}\n");
    }
    drop(client);
    until("a pass", || {
        fixture.path("/run/y2/time-status.json").exists()
    });
    // Not waited for yet, so the pid is still its own.
    let _ = y2p_core::sys::kill(daemon.0.id() as i32, libc::SIGTERM);
    assert!(daemon.0.wait().unwrap().success());
    let mut said = String::new();
    let (mut out, mut err) = (daemon.0.stdout.take(), daemon.0.stderr.take());
    out.as_mut().unwrap().read_to_string(&mut said).unwrap();
    err.as_mut().unwrap().read_to_string(&mut said).unwrap();
    assert!(!said.contains(SECRET), "{said}");
    assert_eq!(holding(&fixture.root, SECRET), [""; 0]);
}

#[test]
fn a_socket_that_cannot_be_made_does_not_end_the_daemon() {
    let fixture = Fixture::new();
    fixture.put(SOCKET, "not a socket");
    fixture.put("/proc/sys/kernel/random/boot_id", "boot-a\n");
    let mut daemon = Command::new(BINARY)
        .arg("service-daemon")
        .env_clear()
        .env("PATH", "/usr/bin:/bin")
        .env("Y2_ROOT", &fixture.root)
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map(Daemon)
        .unwrap();
    until("a pass", || {
        fixture.path("/run/y2/time-status.json").exists()
    });
    let _ = y2p_core::sys::kill(daemon.0.id() as i32, libc::SIGTERM);
    assert!(daemon.0.wait().unwrap().success());
    let mut said = String::new();
    let mut stderr = daemon.0.stderr.take().unwrap();
    stderr.read_to_string(&mut said).unwrap();
    assert_eq!(said, "service-daemon: wifi: unsafe_request_socket_path\n");
}
