//! The player's Wi-Fi requests over a real socket below a fixture root, with a made-up supplicant
//! on datagram sockets there. Every name and password is made up.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use serde_json::{json, Value};
use std::{
    fs,
    io::{BufRead, BufReader, Read, Write},
    os::unix::{
        fs::PermissionsExt,
        net::{UnixDatagram, UnixStream},
    },
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread::{self, JoinHandle},
    time::Instant,
};
use y2p_contract::wifi::{MAX_NETWORKS, MAX_REQUEST, SOCKET};

/// Longer than anything here takes, on a busy machine too.
const PATIENCE: Duration = Duration::from_secs(20);
const WLAN: &str = "/run/wpa_supplicant/wlan0";
const GLOBAL: &str = "/run/wpa_supplicant/global";
const HEAD: &str = "network id / ssid / bssid / flags\n";

fn ms(n: u64) -> Duration {
    Duration::from_millis(n)
}

fn until(what: &str, mut holds: impl FnMut() -> bool) {
    let end = Instant::now() + PATIENCE;
    while !holds() {
        assert!(Instant::now() < end, "never: {what}");
        thread::sleep(ms(5));
    }
}

/// One socket of a made-up supplicant. Its file goes with it.
struct Supplicant {
    path: PathBuf,
    socket: Arc<UnixDatagram>,
    /// What came, but not a watcher's `DETACH`.
    got: Arc<Mutex<Vec<String>>>,
    watchers: Arc<Mutex<Vec<PathBuf>>>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Supplicant {
    /// `None` as an answer is silence.
    fn start(
        fixture: &Fixture,
        name: &str,
        mut answer: impl FnMut(&str) -> Option<String> + Send + 'static,
    ) -> Supplicant {
        fixture.mkdir("/run/wpa_supplicant");
        let path = fixture.path(name);
        let socket = Arc::new(UnixDatagram::bind(&path).unwrap());
        socket.set_read_timeout(Some(ms(20))).unwrap();
        let got = Arc::new(Mutex::new(Vec::new()));
        let watchers = Arc::new(Mutex::new(Vec::<PathBuf>::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let (all, clients) = (got.clone(), watchers.clone());
        let (ears, end) = (socket.clone(), stop.clone());
        let thread = thread::spawn(move || {
            let mut data = [0; 8192];
            while !end.load(Ordering::SeqCst) {
                let Ok((n, from)) = ears.recv_from(&mut data) else {
                    continue;
                };
                let command = String::from_utf8(data[..n].to_vec()).unwrap();
                let from = from.as_pathname().unwrap().to_owned();
                match command.as_str() {
                    "ATTACH" => clients.lock().unwrap().push(from.clone()),
                    "DETACH" => {
                        let mut clients = clients.lock().unwrap();
                        let before = clients.len();
                        clients.retain(|client| *client != from);
                        if clients.len() < before {
                            continue;
                        }
                    }
                    _ => {}
                }
                all.lock().unwrap().push(command.clone());
                if let Some(answer) = answer(&command) {
                    let _ = ears.send_to(answer.as_bytes(), from);
                }
            }
        });
        Supplicant {
            path,
            socket,
            got,
            watchers,
            stop,
            thread: Some(thread),
        }
    }

    /// Everything since the last look.
    fn got(&self) -> Vec<String> {
        std::mem::take(&mut *self.got.lock().unwrap())
    }

    fn watchers(&self) -> usize {
        self.watchers.lock().unwrap().len()
    }

    /// To every watcher, as the supplicant does it: without waiting.
    fn event(&self, text: &str) {
        self.socket.set_nonblocking(true).unwrap();
        for client in &*self.watchers.lock().unwrap() {
            let _ = self.socket.send_to(text.as_bytes(), client);
        }
        self.socket.set_nonblocking(false).unwrap();
    }
}

impl Drop for Supplicant {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        let _ = self.thread.take().unwrap().join();
        let _ = fs::remove_file(&self.path);
    }
}

/// Drops `server`, whose socket is at `path`, and waits for the socket's real end: a program that
/// another test starts just then has a copy of it for a moment.
fn end<T>(path: PathBuf, server: T) {
    let probe = UnixDatagram::unbound().unwrap();
    probe.connect(path).unwrap();
    probe.set_nonblocking(true).unwrap();
    drop(server);
    until("the socket's end", || {
        probe
            .send(b"")
            .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
    });
}

/// What a supplicant without networks says.
fn usual(command: &str) -> Option<String> {
    let text = match command {
        "PING" => "PONG\n",
        "LIST_NETWORKS" => HEAD,
        "ADD_NETWORK" => "0\n",
        _ => "OK\n",
    };
    Some(text.into())
}

fn service_with(change: impl FnOnce(&mut Limits)) -> Fixture {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    let mut limits = Limits::default();
    change(&mut limits);
    start(&fixture.root, limits);
    fixture
}

fn service() -> Fixture {
    service_with(|_| {})
}

struct Client(BufReader<UnixStream>);

impl Client {
    fn new(fixture: &Fixture) -> Client {
        let stream = UnixStream::connect(fixture.path(SOCKET)).expect("nothing listens");
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        Client(BufReader::new(stream))
    }

    fn send(&mut self, text: &str) {
        // Whoever is turned away may be so before it has written.
        let _ = self.0.get_mut().write_all(text.as_bytes());
    }

    /// The next line; empty at the end of the connection.
    fn line(&mut self) -> String {
        let mut line = String::new();
        if let Err(e) = self.0.read_line(&mut line) {
            assert_eq!(e.kind(), std::io::ErrorKind::ConnectionReset, "{e}");
        }
        line
    }

    fn next(&mut self) -> Value {
        serde_json::from_str(&self.line()).expect("no answer")
    }

    fn ask(&mut self, request: &Value) -> Value {
        self.send(&format!("{request}\n"));
        self.next()
    }

    fn ended(&mut self) -> bool {
        self.line().is_empty()
    }
}

fn op(name: &str) -> Value {
    json!({"op": name})
}

fn good(text: &str) -> Value {
    json!({"ok": true, "text": text})
}

fn bad(reason: &str) -> Value {
    json!({"ok": false, "reason": reason})
}

fn ask(fixture: &Fixture, request: &Value) -> Value {
    Client::new(fixture).ask(request)
}

/// A connection that watches.
fn watch(fixture: &Fixture) -> Client {
    let mut client = Client::new(fixture);
    assert_eq!(client.ask(&op("watch")), good("OK\n"));
    client
}

/// The connections' own sockets.
fn own_sockets(fixture: &Fixture) -> Vec<String> {
    fs::read_dir(fixture.path("/run/y2"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .filter(|name| name.starts_with("wpa-"))
        .collect()
}

#[test]
fn each_request_becomes_exactly_its_command() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let global = Supplicant::start(&fixture, GLOBAL, usual);
    let one = |name: &str| json!({"op": name, "id": 4});
    let set_name = json!({"op": "set_name", "id": 4, "name": [72, 105, 32, 10, 0, 255]});
    let set_password = json!({"op": "set_password", "id": 4, "password": "made-up 1"});
    let list: [(Value, &[&str]); 16] = [
        (op("status"), &["STATUS"]),
        (op("scan"), &["SCAN"]),
        (op("scan_results"), &["SCAN_RESULTS"]),
        (op("list_networks"), &["LIST_NETWORKS"]),
        (one("network_name"), &["GET_NETWORK 4 ssid"]),
        (op("add_network"), &["LIST_NETWORKS", "ADD_NETWORK"]),
        (set_name, &["SET_NETWORK 4 ssid 4869200a00ff"]),
        (one("set_hidden"), &["SET_NETWORK 4 scan_ssid 1"]),
        (one("set_open"), &["SET_NETWORK 4 key_mgmt NONE"]),
        (
            set_password,
            &[
                "SET_NETWORK 4 psk \"made-up 1\"",
                "SET_NETWORK 4 key_mgmt WPA-PSK",
            ],
        ),
        (one("select"), &["SELECT_NETWORK 4"]),
        (one("remove"), &["REMOVE_NETWORK 4"]),
        (op("enable_all"), &["ENABLE_NETWORK all"]),
        (op("disconnect"), &["DISCONNECT"]),
        (op("save"), &["SET update_config 1", "SAVE_CONFIG"]),
        (op("watch"), &["ATTACH"]),
    ];
    let mut client = Client::new(&fixture);
    for (request, commands) in &list {
        let text = usual(commands[commands.len() - 1]).unwrap();
        assert_eq!(client.ask(request), good(&text), "{request}");
        assert_eq!(wlan.got(), *commands, "{request}");
    }
    assert_eq!(global.got(), [""; 0]);
    assert_eq!(ask(&fixture, &op("ping")), good("PONG\n"));
    assert_eq!(global.got(), ["PING"]);
    assert_eq!(wlan.got(), [""; 0]);
}

/// `request` is refused, and the supplicant hears nothing; the connection goes on.
fn refused(fixture: &Fixture, supplicant: &Supplicant, request: &Value) {
    let mut client = Client::new(fixture);
    assert_eq!(client.ask(request), bad("invalid_request"), "{request}");
    assert_eq!(supplicant.got(), [""; 0], "{request}");
    assert_eq!(client.ask(&op("status")), good("OK\n"));
    assert_eq!(supplicant.got(), ["STATUS"]);
}

fn set_password(password: &str) -> Value {
    json!({"op": "set_password", "id": 0, "password": password})
}

#[test]
fn a_name_of_33_bytes_is_refused() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let named = |length: usize| json!({"op": "set_name", "id": 0, "name": vec![200; length]});
    assert_eq!(ask(&fixture, &named(32)), good("OK\n"));
    let command = format!("SET_NETWORK 0 ssid {}", "c8".repeat(32));
    assert_eq!(wlan.got(), [command]);
    refused(&fixture, &wlan, &named(33));
    refused(&fixture, &wlan, &named(0));
}

#[test]
fn a_password_of_7_or_64_bytes_is_refused() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    for length in [8, 63] {
        let password = "x".repeat(length);
        assert_eq!(ask(&fixture, &set_password(&password)), good("OK\n"));
        assert_eq!(wlan.got().len(), 2);
    }
    // Bytes and not characters.
    for password in ["x".repeat(7), "x".repeat(64), "ä".repeat(32)] {
        refused(&fixture, &wlan, &set_password(&password));
    }
}

#[test]
fn a_control_character_in_a_password_is_refused() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    for control in ['\n', '\r', '\0', '\t', '\x1b', '\x7f', '\u{85}'] {
        let password = format!("made-up{control}SAVE_CONFIG");
        refused(&fixture, &wlan, &set_password(&password));
    }
}

#[test]
fn a_quote_in_a_password_arrives_unchanged() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    for password in ["made\"up\"", "\"\"\"\"\"\"\"\"", "a\\\"b\\n \\", "grün € ü"] {
        assert_eq!(ask(&fixture, &set_password(password)), good("OK\n"));
        let command = format!("SET_NETWORK 0 psk \"{password}\"");
        assert_eq!(wlan.got()[0], command);
    }
}

#[test]
fn an_unknown_request_never_reaches_the_supplicant() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    for text in [
        "INTERFACE_ADD",
        "SET ctrl_interface",
        "SET_NETWORK 0 engine 1",
        "PING",
        "ping",
    ] {
        for request in [json!(text), op(text), json!([text]), json!({text: null})] {
            if request != op("ping") {
                refused(&fixture, &wlan, &request);
            }
        }
        let mut client = Client::new(&fixture);
        client.send(&format!("{text}\n"));
        assert_eq!(client.next(), bad("invalid_request"));
    }
    for request in [
        json!({"op": "status", "x": 1}),
        json!({"op": "remove", "id": "all"}),
        json!({"op": "remove", "id": "0 engine 1"}),
        json!({"op": "select", "id": -1}),
    ] {
        refused(&fixture, &wlan, &request);
    }
}

#[test]
fn a_request_over_4096_bytes_is_refused() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let padded = |length: usize| {
        let request = op("status").to_string();
        request.clone() + &" ".repeat(length - request.len() - 1) + "\n"
    };
    let mut client = Client::new(&fixture);
    // Two at once, each of them as long as may be.
    client.send(&(padded(MAX_REQUEST) + &padded(MAX_REQUEST)));
    assert_eq!(client.next(), good("OK\n"));
    assert_eq!(client.next(), good("OK\n"));
    assert_eq!(wlan.got().len(), 2);
    for length in [MAX_REQUEST + 1, 300_000] {
        let mut client = Client::new(&fixture);
        client.send(&padded(length));
        assert_eq!(client.next(), bad("invalid_request"));
        assert!(client.ended());
    }
    assert_eq!(wlan.got(), [""; 0]);
}

#[test]
fn events_arrive_in_order_after_watch() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let mut client = watch(&fixture);
    for n in 0..50 {
        let text = format!("<3>CTRL-EVENT-CONNECTED - \"{n}\" \\xc3 [id={n}]");
        wlan.event(&text);
        assert_eq!(client.next(), json!({"event": text}));
    }
    // Not one at a time either.
    for n in 0..5 {
        wlan.event(&n.to_string());
    }
    for n in 0..5 {
        assert_eq!(client.next(), json!({"event": n.to_string()}));
    }
}

#[test]
fn the_supplicants_end_is_an_error_and_not_a_wait() {
    // A wait would be longer than the test's patience.
    let fixture = service_with(|l| l.command = |_| PATIENCE * 2);
    let first = Supplicant::start(&fixture, WLAN, usual);
    let mut client = Client::new(&fixture);
    assert_eq!(client.ask(&op("status")), good("OK\n"));
    let copy = first.socket.try_clone().unwrap();
    let started = thread::spawn(move || {
        thread::sleep(ms(200));
        drop(copy);
    });
    end(fixture.path(WLAN), first);
    started.join().unwrap();
    assert_eq!(client.ask(&op("status")), bad("unavailable"));
    assert!(client.ended());
    // Between the two, and with the next one.
    let mut client = Client::new(&fixture);
    assert_eq!(client.ask(&op("status")), bad("no_interface"));
    let second = Supplicant::start(&fixture, WLAN, usual);
    assert_eq!(client.ask(&op("status")), good("OK\n"));
    assert_eq!(second.got(), ["STATUS"]);
}

#[test]
fn a_supplicant_that_left_its_socket_file_is_unavailable() {
    let fixture = service_with(|l| l.command = |_| PATIENCE * 2);
    fixture.mkdir("/run/wpa_supplicant");
    for name in [WLAN, GLOBAL] {
        let path = fixture.path(name);
        end(path.clone(), UnixDatagram::bind(path).unwrap());
    }
    assert_eq!(ask(&fixture, &op("status")), bad("unavailable"));
    assert_eq!(ask(&fixture, &op("ping")), bad("unavailable"));
    until("no socket", || own_sockets(&fixture).is_empty());
}

#[test]
fn only_the_listed_users_are_served() {
    let fixture = service();
    let _global = Supplicant::start(&fixture, GLOBAL, usual);
    assert_eq!(ask(&fixture, &op("ping")), good("PONG\n"));
    // The rule itself, and that a connection is held to it.
    let admitted = Limits::default().admitted;
    assert!(admitted(0, 0) && admitted(991, 0));
    assert!(!admitted(990, 0) && !admitted(1000, 0));
    let closed = service_with(|l| l.admitted = |_, _| false);
    let global = Supplicant::start(&closed, GLOBAL, usual);
    let mut client = Client::new(&closed);
    client.send("{\"op\":\"ping\"}\n");
    assert!(client.ended());
    assert_eq!(global.got(), [""; 0]);
}

#[test]
fn the_ninth_connection_is_refused() {
    let fixture = service();
    let _wlan = Supplicant::start(&fixture, WLAN, usual);
    let mut clients: Vec<_> = (0..8).map(|_| Client::new(&fixture)).collect();
    for client in &mut clients {
        assert_eq!(client.ask(&op("status")), good("OK\n"));
    }
    let mut ninth = Client::new(&fixture);
    assert_eq!(ninth.ask(&op("status")), bad("busy"));
    assert!(ninth.ended());
    for client in &mut clients {
        assert_eq!(client.ask(&op("status")), good("OK\n"));
    }
    clients.pop();
    until("a place", || ask(&fixture, &op("status")) == good("OK\n"));
}

#[test]
fn silent_clients_do_not_keep_the_player_out() {
    let fixture = service_with(|l| l.idle = ms(500));
    let _wlan = Supplicant::start(&fixture, WLAN, usual);
    let mut silent: Vec<_> = (0..CLIENTS).map(|_| Client::new(&fixture)).collect();
    // One that dribbles gets no more time for it.
    silent[0].send("{\"op\":");
    assert_eq!(ask(&fixture, &op("status")), bad("busy"));
    until("a place", || ask(&fixture, &op("status")) == good("OK\n"));
    for client in &mut silent {
        assert!(client.ended());
    }
    until("no socket", || own_sockets(&fixture).is_empty());
}

#[test]
fn ping_is_answered_without_an_interface() {
    let fixture = service();
    let mut client = Client::new(&fixture);
    assert_eq!(client.ask(&op("ping")), bad("unavailable"));
    let global = Supplicant::start(&fixture, GLOBAL, usual);
    assert_eq!(client.ask(&op("ping")), good("PONG\n"));
    assert_eq!(global.got(), ["PING"]);
}

#[test]
fn any_other_request_without_an_interface_says_no_interface() {
    let fixture = service();
    let mut client = Client::new(&fixture);
    assert_eq!(client.ask(&op("status")), bad("no_interface"));
    let global = Supplicant::start(&fixture, GLOBAL, usual);
    // Not a socket, so not an interface either.
    fixture.put("/run/wpa_supplicant/notes", "");
    for name in [
        "status",
        "scan",
        "scan_results",
        "list_networks",
        "add_network",
        "enable_all",
        "disconnect",
        "save",
        "watch",
    ] {
        assert_eq!(client.ask(&op(name)), bad("no_interface"), "{name}");
    }
    for name in ["network_name", "set_hidden", "set_open", "select", "remove"] {
        let request = json!({"op": name, "id": 0});
        assert_eq!(client.ask(&request), bad("no_interface"), "{name}");
    }
    let named = json!({"op": "set_name", "id": 0, "name": [1]});
    assert_eq!(client.ask(&named), bad("no_interface"));
    assert_eq!(client.ask(&set_password("made-up 1")), bad("no_interface"));
    assert_eq!(global.got(), [""; 0]);
}

#[test]
fn a_closed_watch_frees_its_place() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let mut watches: Vec<_> = (0..CLIENTS).map(|_| watch(&fixture)).collect();
    assert_eq!(ask(&fixture, &op("status")), bad("busy"));
    assert_eq!(wlan.watchers(), CLIENTS);
    watches.pop();
    until("a place", || ask(&fixture, &op("status")) == good("OK\n"));
    until("DETACH", || wlan.watchers() == CLIENTS - 1);
    drop(watches);
    until("DETACH", || wlan.watchers() == 0);
    until("no socket", || own_sockets(&fixture).is_empty());
}

#[test]
fn a_watch_ends_when_the_interface_goes() {
    let fixture = service_with(|l| l.look = ms(50));
    let first = Supplicant::start(&fixture, WLAN, usual);
    let mut client = watch(&fixture);
    // It is looked for several times, and there.
    thread::sleep(ms(200));
    first.event("still here");
    assert_eq!(client.next(), json!({"event": "still here"}));
    drop(first);
    assert!(client.ended());

    // Another one in its place is not the same one.
    let first = Supplicant::start(&fixture, WLAN, usual);
    let mut client = watch(&fixture);
    let (old, new) = (fixture.path(WLAN), fixture.path("/run/new"));
    let _second = UnixDatagram::bind(&new).unwrap();
    fs::rename(&new, &old).unwrap();
    assert!(client.ended());
    drop(first);
    until("no socket", || own_sockets(&fixture).is_empty());
    let next = Supplicant::start(&fixture, WLAN, usual);
    let mut client = watch(&fixture);
    next.event("again");
    assert_eq!(client.next(), json!({"event": "again"}));
}

#[test]
fn a_watch_that_is_never_read_is_let_go() {
    let fixture = service_with(|l| l.answer = ms(200));
    let wlan = Supplicant::start(&fixture, WLAN, usual);
    let _client = watch(&fixture);
    let text = "x".repeat(4000);
    until("DETACH", || {
        wlan.event(&text);
        // Nobody else waits for it.
        assert_eq!(ask(&fixture, &op("status")), good("OK\n"));
        wlan.watchers() == 0
    });
    until("no socket", || own_sockets(&fixture).is_empty());
}

#[test]
fn after_a_timeout_the_connection_is_closed() {
    let fixture = service_with(|l| l.command = |_| ms(200));
    let wlan = Supplicant::start(&fixture, WLAN, |command| {
        (command != "SCAN").then(|| "OK\n".into())
    });
    let global = Supplicant::start(&fixture, GLOBAL, |_| None);
    for name in ["scan", "ping"] {
        let mut client = Client::new(&fixture);
        client.send(&format!("{}\n{}\n", op(name), op("status")));
        assert_eq!(client.next(), bad("timeout"), "{name}");
        assert!(client.ended());
    }
    assert_eq!(wlan.got(), ["SCAN"]);
    assert_eq!(global.got(), ["PING"]);
    until("no socket", || own_sockets(&fixture).is_empty());
}

#[test]
fn a_silent_supplicant_holds_up_only_who_asked_it() {
    let fixture = service_with(|l| l.command = |_| PATIENCE * 2);
    let wlan = Supplicant::start(&fixture, WLAN, |command| {
        (command == "STATUS").then(|| "OK\n".into())
    });
    let mut waiting = Client::new(&fixture);
    waiting.send(&format!("{}\n", op("add_network")));
    until("asked", || !wlan.got.lock().unwrap().is_empty());
    assert_eq!(ask(&fixture, &op("status")), good("OK\n"));
    // Two that count at the same time could both find room for the last one.
    assert_eq!(ask(&fixture, &op("add_network")), bad("busy"));
}

#[test]
fn the_second_command_is_not_sent_when_the_first_fails() {
    let fixture = service_with(|l| l.command = |_| ms(200));
    for silent in [false, true] {
        let wlan = Supplicant::start(&fixture, WLAN, move |command| match command {
            "STATUS" => Some("OK\n".into()),
            _ => (!silent).then(|| "FAIL-BUSY\n".into()),
        });
        let reason = if silent { "timeout" } else { "rejected" };
        for (request, first) in [
            (set_password("made-up 1"), "SET_NETWORK 0 psk \"made-up 1\""),
            (op("save"), "SET update_config 1"),
            (op("add_network"), "LIST_NETWORKS"),
        ] {
            let mut client = Client::new(&fixture);
            assert_eq!(client.ask(&request), bad(reason), "{request}");
            assert_eq!(wlan.got(), [first]);
            // Only a late answer ends the connection.
            if silent {
                assert!(client.ended());
            } else {
                assert_eq!(client.ask(&op("status")), good("OK\n"));
                wlan.got();
            }
        }
    }
}

#[test]
fn a_long_scan_result_arrives_whole() {
    let fixture = service();
    let line = "02:00:00:00:00:01\t2412\t-50\t[WPA2-PSK-CCMP][ESS]\tCaf\\xc3\\xa9 \\\"x\\\"\n";
    let mut text = line.repeat(32 * 1024 / line.len() + 1);
    text.truncate(32 * 1024);
    let answer = text.clone();
    let _wlan = Supplicant::start(&fixture, WLAN, move |_| Some(answer.clone()));
    assert_eq!(ask(&fixture, &op("scan_results")), good(&text));
}

/// A supplicant with `count` networks of this name; like the real one it says at most 4 KiB and
/// goes on after `LAST_ID`.
fn many(fixture: &Fixture, count: usize, name: &'static str) -> Supplicant {
    Supplicant::start(fixture, WLAN, move |command| {
        let first = match command.strip_prefix("LIST_NETWORKS") {
            None => return usual(command),
            Some("") => 0,
            Some(rest) => 1 + rest.strip_prefix(" LAST_ID=")?.parse::<usize>().ok()?,
        };
        let mut text = HEAD.to_owned();
        for n in first..count {
            let line = format!("{n}\t{name}\tany\t[DISABLED]\n");
            if text.len() + line.len() >= 4096 {
                break;
            }
            text += &line;
        }
        Some(text)
    })
}

#[test]
fn the_129th_network_is_refused() {
    let fixture = service();
    for name in ["n", "thirty-two bytes of a made-up na"] {
        let wlan = many(&fixture, MAX_NETWORKS - 1, name);
        assert_eq!(ask(&fixture, &op("add_network")), good("0\n"));
        assert_eq!(wlan.got().last().unwrap(), "ADD_NETWORK");
        drop(wlan);
        let wlan = many(&fixture, MAX_NETWORKS, name);
        let answer = ask(&fixture, &op("add_network"));
        assert_eq!(answer, bad("too_many_networks"));
        assert!(!wlan.got().contains(&"ADD_NETWORK".to_owned()));
    }
}

#[test]
fn the_password_is_in_no_output() {
    let secret = "made-up-secret";
    let fixture = service();
    // A supplicant that repeats what it was sent.
    for prefix in ["", "OK\n", "FAIL ", "UNKNOWN COMMAND "] {
        let _wlan = Supplicant::start(&fixture, WLAN, move |command| {
            Some(format!("{prefix}{command} {secret}\n"))
        });
        let mut client = Client::new(&fixture);
        let answer = client.ask(&set_password(secret));
        assert_eq!(answer, bad("rejected"), "{prefix}");
    }
    let _wlan = Supplicant::start(&fixture, WLAN, usual);
    for request in [
        set_password(&secret.repeat(5)),
        json!({"op": "set_password", "id": secret, "password": secret}),
        op(secret),
        json!(secret),
    ] {
        let answer = ask(&fixture, &request);
        assert_eq!(answer, bad("invalid_request"));
    }
    let request: Request = serde_json::from_value(set_password(secret)).unwrap();
    assert!(!format!("{request:?}").contains(secret));
}

#[test]
fn no_socket_file_is_left_behind() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    // An earlier daemon's, and what only looks like them.
    for name in ["wpa-1-2", "wpa-99999-7", "wpa-events.sock", "wpa-1-x"] {
        drop(UnixDatagram::bind(fixture.path(&format!("/run/y2/{name}"))).unwrap());
    }
    fixture.put("/run/y2/wpa-3-4", "not a socket");
    start(&fixture.root, Limits::default());
    let mut others = ["wpa-1-x", "wpa-3-4", "wpa-events.sock"].map(str::to_owned);
    others.sort();
    let mut client = Client::new(&fixture);
    let left = || {
        let mut names = own_sockets(&fixture);
        names.sort();
        names
    };
    assert_eq!(left(), others);

    let _wlan = Supplicant::start(&fixture, WLAN, usual);
    assert_eq!(client.ask(&op("status")), good("OK\n"));
    let own: Vec<_> = left().into_iter().filter(|n| !others.contains(n)).collect();
    let [own] = &own[..] else {
        panic!("{own:?}");
    };
    let start = format!("wpa-{}-", std::process::id());
    assert!(own.starts_with(&start), "{own}");
    // Nobody but root may send to it.
    let mode = fs::metadata(fixture.path(&format!("/run/y2/{own}"))).unwrap();
    assert_eq!(mode.permissions().mode() & 0o777, 0o600);
    drop(client);
    until("no socket", || left() == others);
}

#[test]
fn a_stale_socket_is_replaced() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    drop(std::os::unix::net::UnixListener::bind(fixture.path(SOCKET)).unwrap());
    start(&fixture.root, Limits::default());
    assert_eq!(ask(&fixture, &op("status")), bad("no_interface"));
    let mode = fs::metadata(fixture.path(SOCKET)).unwrap().permissions();
    assert_eq!(mode.mode() & 0o777, 0o660);
}

#[test]
fn a_client_that_leaves_before_its_answer_leaves_nothing() {
    let fixture = service();
    let wlan = Supplicant::start(&fixture, WLAN, |_| {
        thread::sleep(ms(100));
        Some("OK\n".into())
    });
    let mut client = Client::new(&fixture);
    client.send(&format!("{}\n", op("scan")));
    until("asked", || !wlan.got.lock().unwrap().is_empty());
    let mut stream = client.0.into_inner();
    stream.shutdown(std::net::Shutdown::Write).unwrap();
    let mut rest = String::new();
    stream.read_to_string(&mut rest).unwrap();
    assert_eq!(rest, "{\"ok\":true,\"text\":\"OK\\n\"}\n");
    until("no socket", || own_sockets(&fixture).is_empty());
}
