//! The player's requests over a real socket below a fixture root, with a script there in place of
//! `y2-platform`. A script that waits does so for a file, and ends when its fixture is removed.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use std::{os::unix::fs::PermissionsExt, path::Path, process::Command};

/// Longer than anything here takes, on a busy machine too.
const PATIENCE: Duration = Duration::from_secs(20);
/// Waits for the file `go` in the fixture; `$here` is the fixture's root.
const WAIT: &str = "while [ -d $here ] && [ ! -e $here/go ]; do sleep 0.02; done";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

/// A service below a fixture root, whose `y2-platform` is a shell script with this body.
fn service_with(body: &str, limits: Limits) -> Fixture {
    let fixture = Fixture::new();
    fixture.mkdir("/usr/sbin").mkdir("/run/y2");
    let script = format!("#!/bin/sh\nhere=${{0%/usr/sbin/y2-platform}}\n{body}\n");
    // By another process: one forked here meanwhile would hold the script open for writing.
    let written = Command::new("/bin/sh")
        .args(["-c", "printf %s \"$1\" > \"$2\" && chmod 755 \"$2\"", "sh"])
        .arg(script)
        .arg(fixture.path(PLATFORM))
        .status()
        .unwrap();
    assert!(written.success());
    start(&fixture.root, limits);
    fixture
}

fn service(body: &str) -> Fixture {
    service_with(body, Limits::default())
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(ms(5));
    }
}

fn until_file(fixture: &Fixture, name: &str) {
    until(name, || fixture.exists(name));
}

fn connect(fixture: &Fixture) -> UnixStream {
    let client = UnixStream::connect(fixture.path(SOCKET)).expect("nothing listens");
    client.set_read_timeout(Some(PATIENCE)).unwrap();
    client
}

/// A connection that has sent `request`.
fn sent(fixture: &Fixture, request: &Value) -> UnixStream {
    let mut client = connect(fixture);
    // Whoever is turned away may be so before it has written.
    let _ = client.write_all(format!("{request}\n").as_bytes());
    client
}

/// Everything up to the end of the connection.
fn raw(mut client: UnixStream) -> Vec<u8> {
    let mut data = Vec::new();
    let _ = client.read_to_end(&mut data);
    data
}

/// The answer and the output after it.
fn answer(client: UnixStream) -> (Answer, Vec<u8>) {
    let mut line = raw(client);
    let end = line.iter().position(|b| *b == b'\n').expect("no answer");
    let output = line.split_off(end + 1);
    (serde_json::from_slice(&line).unwrap(), output)
}

fn ask(fixture: &Fixture, request: &Value) -> (Answer, Vec<u8>) {
    answer(sent(fixture, request))
}

fn op(name: &str) -> Value {
    json!({"op": name})
}

fn ended(exit: i32, output: &str) -> (Answer, Vec<u8>) {
    let exit = Some(exit);
    let failure = None;
    (Answer { exit, failure }, output.into())
}

fn failed(failure: &str) -> (Answer, Vec<u8>) {
    let (exit, failure) = (None, Some(failure.to_owned()));
    (Answer { exit, failure }, Vec::new())
}

/// What the daemon does itself has no exit code.
fn done() -> (Answer, Vec<u8>) {
    (Answer::default(), Vec::new())
}

#[test]
fn a_request_runs_exactly_its_command_line() {
    let fixture = service("printf '<%s>' \"$@\"; cat; echo unseen >&2");
    for (request, line) in [
        (op("status"), "<status><--reborn><--pss>"),
        (op("media_repair"), "<media><repair>"),
        (
            json!({"op": "update_stage", "sequence": 7}),
            "<update><stage><--sequence><7>",
        ),
        (json!({"op": "time_set", "epoch": -5}), "<time-set><-5>"),
        (json!({"op": "rtc_alarm", "seconds": 0}), "<rtc-alarm><0>"),
        (
            json!({"op": "codec", "setting": {"sbc_abr": "on"}}),
            "<codec-settings><--sbc-abr><on>",
        ),
    ] {
        assert_eq!(ask(&fixture, &request), ended(0, line), "{request}");
    }
    for request in [op("shutdown"), json!({"op": "status", "x": 1}), json!([])] {
        assert_eq!(ask(&fixture, &request), failed("invalid_request"));
    }
}

#[test]
fn the_answer_is_one_line_and_then_the_output() {
    let fixture = service("printf 'a\\n\\000\\377 b\\n\\nend'");
    let data = raw(sent(&fixture, &op("status")));
    let expected = b"{\"exit\":0,\"failure\":null}\na\n\0\xff b\n\nend";
    assert_eq!(data, expected, "{}", String::from_utf8_lossy(&data));
}

#[test]
fn exit_1_is_passed_on() {
    let fixture = service("echo '{\"healthy\": false}'; exit 1");
    let expected = ended(1, "{\"healthy\": false}\n");
    assert_eq!(ask(&fixture, &op("health")), expected);
}

#[test]
fn only_the_listed_users_are_served() {
    assert!(admitted(0, 0) && admitted(991, 0));
    assert!(!admitted(990, 0) && !admitted(1000, 0));
}

#[test]
fn a_request_that_dribbles_is_cut_off() {
    let request = ms(300);
    let fixture = service_with("echo ran", limits(|l| l.request = request));
    let mut client = connect(&fixture);
    client.set_read_timeout(Some(ms(30))).unwrap();
    let start = Instant::now();
    let mut data = [0; 100];
    // A space at a time would take half a minute to be too long.
    let n = loop {
        let _ = client.write_all(b" ");
        if let Ok(n) = client.read(&mut data) {
            break n;
        }
        assert!(start.elapsed() < PATIENCE, "still served");
    };
    assert!(start.elapsed() >= request);
    let text = String::from_utf8_lossy(&data[..n]).into_owned();
    assert_eq!(text, "{\"exit\":null,\"failure\":\"invalid_request\"}\n");
}

/// The usual limits with a change.
fn limits(change: impl FnOnce(&mut Limits)) -> Limits {
    let mut limits = Limits::default();
    change(&mut limits);
    limits
}

#[test]
fn a_long_request_is_refused() {
    let fixture = service("echo ran >> $here/ran; echo ran");
    let padded = |length: usize| {
        let request = op("health").to_string();
        let mut client = connect(&fixture);
        let text = request.clone() + &" ".repeat(length - request.len() - 1) + "\n";
        client.write_all(text.as_bytes()).unwrap();
        answer(client)
    };
    assert_eq!(padded(MAX_REQUEST), ended(0, "ran\n"));
    assert_eq!(padded(MAX_REQUEST + 1), failed("invalid_request"));
    assert_eq!(padded(300_000), failed("invalid_request"));
    assert_eq!(fixture.read("/ran"), "ran\n");
}

#[test]
fn stop_download_ends_only_a_download() {
    let trap = "trap 'echo stopped > $here/stopped; echo cancelled; exit 3' TERM";
    let fixture = service(&format!("{trap}; echo > $here/began; {WAIT}; echo whole"));
    let download = sent(&fixture, &op("update_stage"));
    until_file(&fixture, "/began");
    assert_eq!(ask(&fixture, &op("stop_download")), done());
    assert_eq!(answer(download), ended(3, "cancelled\n"));
    assert!(fixture.exists("/stopped"));

    fixture.remove("/began").remove("/stopped");
    let repair = sent(&fixture, &op("media_repair"));
    until_file(&fixture, "/began");
    assert_eq!(ask(&fixture, &op("stop_download")), done());
    fixture.put("/go", "");
    assert_eq!(answer(repair), ended(0, "whole\n"));
    assert!(!fixture.exists("/stopped"));
}

#[test]
fn a_client_that_goes_away_stops_nothing() {
    for name in ["media_repair", "update_stage"] {
        let trap = "trap 'echo > $here/stopped' TERM HUP INT PIPE";
        let fixture = service(&format!(
            "{trap}; echo > $here/began; {WAIT}; echo whole; echo > $here/ended"
        ));
        let client = sent(&fixture, &op(name));
        until_file(&fixture, "/began");
        drop(client);
        // The service goes on, and this one is still counted as running.
        assert_eq!(ask(&fixture, &op("report_send")), failed("busy"));
        fixture.put("/go", "");
        until_file(&fixture, "/ended");
        assert!(!fixture.exists("/stopped"), "{name}");
    }
}

/// A service on which `media repair` and `health` wait for `go`; anything else answers at once.
fn occupied() -> (Fixture, UnixStream) {
    let fixture = service(&format!(
        "case \"$1 $2\" in
        'media repair') echo > $here/long; {WAIT};;
        'health ') echo > $here/short; {WAIT};;
        esac; echo $1"
    ));
    let long = sent(&fixture, &op("media_repair"));
    until_file(&fixture, "/long");
    (fixture, long)
}

#[test]
fn a_second_long_request_is_busy() {
    let (fixture, long) = occupied();
    for name in ["update_stage", "report_send", "media_repair"] {
        assert_eq!(ask(&fixture, &op(name)), failed("busy"), "{name}");
    }
    fixture.put("/go", "");
    assert_eq!(answer(long), ended(0, "media\n"));
    // The place is free as soon as the answer is there.
    for _ in 0..20 {
        assert_eq!(ask(&fixture, &op("report_send")), ended(0, "report\n"));
    }
}

#[test]
fn status_is_answered_during_a_long_request() {
    let (fixture, _long) = occupied();
    assert_eq!(ask(&fixture, &op("status")), ended(0, "status\n"));
    let short = sent(&fixture, &op("health"));
    until_file(&fixture, "/short");
    assert_eq!(ask(&fixture, &op("status")), failed("busy"));
    fixture.put("/go", "");
    assert_eq!(answer(short), ended(0, "health\n"));
}

/// A sign-in takes many seconds: nothing else is refused for it, and only another of its kind is.
#[test]
fn a_tailnet_request_keeps_nobody_else_waiting() {
    let fixture = service(&format!(
        "case $2 in login) echo > $here/login; {WAIT};; esac; echo $1"
    ));
    let login = sent(&fixture, &op("tailnet_login"));
    until_file(&fixture, "/login");
    assert_eq!(ask(&fixture, &op("status")), ended(0, "status\n"));
    assert_eq!(ask(&fixture, &op("tailnet_status")), failed("busy"));
    fixture.put("/go", "");
    assert_eq!(answer(login), ended(0, "tailnet\n"));
}

#[test]
fn media_write_never_waits() {
    let (fixture, _long) = occupied();
    let _short = sent(&fixture, &op("health"));
    until_file(&fixture, "/short");
    for release in [false, true] {
        let request = json!({"op": "media_write", "release": release});
        assert_eq!(ask(&fixture, &request), ended(0, "media\n"));
    }
}

/// The player asks for it while its own sleep request still runs.
#[test]
fn rtc_alarm_never_waits() {
    let fixture = service(&format!(
        "case $1 in sleep) echo > $here/sleep; {WAIT};; esac; echo $1"
    ));
    let _sleep = sent(&fixture, &op("sleep"));
    until_file(&fixture, "/sleep");
    let request = json!({"op": "rtc_alarm", "seconds": 60});
    assert_eq!(ask(&fixture, &request), ended(0, "rtc-alarm\n"));
}

#[test]
fn silent_clients_do_not_keep_the_player_out() {
    let fixture = service("echo $1");
    let silent: Vec<_> = (0..CLIENTS).map(|_| connect(&fixture)).collect();
    assert_eq!(ask(&fixture, &op("status")), failed("busy"));
    until("a place", || {
        ask(&fixture, &op("status")) == ended(0, "status\n")
    });
    for client in silent {
        assert_eq!(answer(client), failed("invalid_request"));
    }
}

/// Almost as much output as there may be, and little time to write it.
fn talkative() -> Fixture {
    let answer = ms(300);
    service_with("head -c 1000000 /dev/zero", limits(|l| l.answer = answer))
}

#[test]
fn a_client_that_never_reads_is_let_go() {
    let fixture = talkative();
    let mut client = sent(&fixture, &op("status"));
    client.set_write_timeout(Some(ms(20))).unwrap();
    // The other end is closed.
    let gone = |e: io::Error| e.kind() == io::ErrorKind::BrokenPipe;
    until("let go", || client.write(b" ").is_err_and(gone));
    assert!(raw(client).len() < 1_000_000);
}

#[test]
fn a_client_that_reads_slowly_is_let_go() {
    let fixture = talkative();
    let mut client = sent(&fixture, &op("status"));
    let (mut part, mut all) = (vec![0; 20_000], 0);
    while let Ok(n @ 1..) = client.read(&mut part) {
        all += n;
        thread::sleep(ms(20));
    }
    assert!(all < 1_000_000, "{all}");
}

#[test]
fn a_command_over_its_limit_is_killed() {
    let fixture = service_with(
        &format!("trap '' TERM; echo $$ > $here/pid.new; mv $here/pid.new $here/pid; {WAIT}"),
        limits(|l| l.command = |_| ms(1000)),
    );
    let client = sent(&fixture, &op("status"));
    until_file(&fixture, "/pid");
    let pid = fixture.root.integer("/pid").unwrap();
    assert!(sys::alive(pid));
    assert_eq!(answer(client), failed("timeout"));
    assert!(!sys::alive(pid));
}

#[test]
fn output_over_1_mib_is_a_failure() {
    let fixture = service(
        "case $1 in health) n=1048577;; *) n=1048576;; esac
        head -c $n /dev/zero; echo > $here/ended",
    );
    let (whole, output) = ask(&fixture, &op("status"));
    assert_eq!((whole.exit, output.len()), (Some(0), 1_048_576));
    fixture.remove("/ended");
    assert_eq!(ask(&fixture, &op("health")), failed("output_limit"));
    assert!(fixture.exists("/ended"), "stopped for its output");
}

#[test]
fn output_held_open_by_a_grandchild_is_given_up() {
    let holder = format!("({WAIT}; echo > $here/survived) &");
    // After a normal end, and after the limit.
    for body in [format!("{holder} echo x"), format!("{holder} {WAIT}")] {
        let fixture = service_with(
            &body,
            limits(|l| {
                l.output = ms(300);
                l.command = |_| ms(1000);
            }),
        );
        assert_eq!(ask(&fixture, &op("status")), failed("timeout"));
        assert!(!fixture.exists("/go"));
        fixture.put("/go", "");
        until_file(&fixture, "/survived");
    }
}

#[test]
fn ready_is_taken_only_from_the_player_that_was_started() {
    let fixture = service("");
    let me = std::process::id();
    fixture
        .put("/proc/sys/kernel/random/boot_id", "one\n")
        .put("/usr/bin/reborn", "")
        .mkdir("/run/y2/player");
    let another = me + 1;
    for (pid, ticks) in [(me, 900), (another, 800)] {
        let stat = format!("{pid} (reborn) S {} {ticks}", ["0"; 18].join(" "));
        fixture.put(&format!("/proc/{pid}/stat"), &stat);
        let exe = fixture.path(&format!("/proc/{pid}/exe"));
        std::os::unix::fs::symlink(fixture.path("/usr/bin/reborn"), exe).unwrap();
    }
    const RECORD: &str = "/run/y2/application-ready.json";
    assert_eq!(ask(&fixture, &op("ready")), failed("not_yet"));
    fixture.put("/run/y2/player/process.pid", &another.to_string());
    assert_eq!(ask(&fixture, &op("ready")), failed("not_yet"));
    assert!(!fixture.exists(RECORD));

    fixture.put("/run/y2/player/process.pid", &me.to_string());
    let before = fixture.root.clock().monotonic();
    assert_eq!(ask(&fixture, &op("ready")), done());
    let mut record = fixture.json(RECORD);
    let at = record["monotonic_s"].take().as_f64().unwrap();
    assert!(before <= at && at <= fixture.root.clock().monotonic());
    let expected = json!({"schema": 1, "boot_id": "one", "pid": me, "start_ticks": 900,
        "first_frame": true, "monotonic_s": null});
    assert_eq!(record, expected);
}

#[test]
fn a_download_whose_daemon_is_gone_does_not_start() {
    let fixture = Fixture::new();
    let args = [
        "-c".to_owned(),
        format!("echo > {}/ran", fixture.base().display()),
    ];
    let mine = std::process::id();
    let (mut child, _output) = process::piped(Path::new("/bin/sh"), &args, Some(mine)).unwrap();
    assert!(child.wait(PATIENCE.as_secs_f64()));
    assert!(fixture.exists("/ran"));
    fixture.remove("/ran");
    assert!(process::piped(Path::new("/bin/sh"), &args, Some(mine + 1)).is_err());
    assert!(!fixture.exists("/ran"));
}

#[test]
fn awake_is_written_whole() {
    let fixture = service("");
    let ask = |reason: &str, output: &str| {
        let request = json!({"op": "awake", "reason": reason, "output": output});
        assert_eq!(super::requests_tests::ask(&fixture, &request), done());
    };
    ask("playing", "bluetooth");
    let mut reader = fs::File::open(fixture.path("/run/y2/awake.json")).unwrap();
    ask("busy", "");
    // Who has the old record open still reads all of it: the new one is another file.
    let mut old = String::new();
    reader.read_to_string(&mut old).unwrap();
    assert_eq!(old.trim(), r#"{"reason":"playing","output":"bluetooth"}"#);
    let new = fixture.json("/run/y2/awake.json");
    assert_eq!(new, json!({"reason": "busy", "output": ""}));
    let names = fs::read_dir(fixture.path("/run/y2")).unwrap();
    assert_eq!(names.count(), 2, "the socket and the record");
}

#[test]
fn a_stale_socket_is_replaced() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    drop(UnixListener::bind(fixture.path(SOCKET)).unwrap());
    assert!(fixture.exists(SOCKET));
    start(&fixture.root, Limits::default());
    // No `y2-platform` here.
    assert_eq!(ask(&fixture, &op("status")), failed("unavailable"));
    let mode = fs::metadata(fixture.path(SOCKET)).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o660);
}
