//! The radio daemon's socket against clients that misbehave.
use super::*;
use std::{
    io::Read,
    sync::mpsc::{RecvTimeoutError, Sender},
    time::Instant,
};

struct Served {
    dir: std::path::PathBuf,
    events: Receiver<Event>,
}

impl Served {
    fn new(name: &str) -> Served {
        let dir =
            std::env::temp_dir().join(format!("y2-radiod-server-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("fixture");
        let (sender, events) = channel();
        spawn(&Root::new(&dir), "/s", sender).expect("listening");
        Served { dir, events }
    }

    /// A served socket whose connections are, in turn, of the users sent on the channel.
    fn naming(name: &str) -> (Served, Sender<u32>) {
        let dir =
            std::env::temp_dir().join(format!("y2-radiod-server-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).expect("fixture");
        let (sender, events) = channel();
        let (uids, named) = channel::<u32>();
        let peer = move |_: &UnixStream| match named.recv() {
            // The kernel does not say who it is.
            Ok(u32::MAX) | Err(_) => Err(io::ErrorKind::NotConnected.into()),
            Ok(uid) => Ok(uid),
        };
        spawn_with(&dir.join("s"), sender, peer).expect("listening");
        (Served { dir, events }, uids)
    }

    /// Whether a connection's request arrives; the event is taken at once.
    fn serves(&self, mut client: &UnixStream) -> bool {
        client.write_all(b"{\"op\":\"state\"}\n").is_ok()
            && matches!(
                self.events.recv_timeout(Duration::from_secs(3)),
                Ok(Event::Request(Request::State, _))
            )
    }

    fn connect(&self) -> UnixStream {
        let stream = UnixStream::connect(self.dir.join("s")).expect("connected");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .expect("timeout");
        stream
    }

    fn event(&self) -> Event {
        self.events
            .recv_timeout(Duration::from_secs(3))
            .expect("an event")
    }
}

impl Drop for Served {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The user these tests run as.
fn own() -> u32 {
    use std::os::unix::fs::MetadataExt;
    fs::metadata("/proc/self").expect("proc").uid()
}

/// Whether the daemon closed this connection without a word.
fn closed(mut stream: &UnixStream) -> bool {
    matches!(stream.read(&mut [0u8; 64]), Ok(0))
}

fn answer(stream: &UnixStream) -> String {
    let mut line = String::new();
    let _ = BufReader::new(stream).read_line(&mut line);
    line
}

#[test]
fn a_request_that_makes_no_sense_is_refused_and_the_next_one_works() {
    let served = Served::new("nonsense");
    let mut client = served.connect();
    let deep = "[".repeat(4000);
    for line in [
        "",
        "{}",
        "null",
        "[]",
        "{\"op\":\"scan\"",
        r#"{"op":"scan"}"#,
        r#"{"op":"scan","on":"yes"}"#,
        r#"{"op":"scan","on":1}"#,
        r#"{"op":"scan","on":true,"on":false}"#,
        r#"{"op":"fly"}"#,
        r#"{"op":"pair","address":null}"#,
        r#"{"op":"pair","address":["AA"]}"#,
        r#"{"op":"volume","address":"AA","volume":-1}"#,
        r#"{"op":"volume","address":"AA","volume":256}"#,
        r#"{"op":"volume","address":"AA","volume":4294967360}"#,
        r#"{"op":"volume","address":"AA","volume":64.5}"#,
        r#"{"op":"volume","address":"AA","volume":1e400}"#,
        r#"{"op":"quiesce","radio":"fm"}"#,
        r#"{"op":"device_name","name":"\ud800"}"#,
        deep.as_str(),
    ] {
        client.write_all(line.as_bytes()).expect("sent");
        client.write_all(b"\n").expect("sent");
        let refused = answer(&client);
        assert!(
            refused.contains("request_not_understood"),
            "{line:.60}: {refused}"
        );
    }
    client
        .write_all(b"{\"op\":\"scan\",\"on\":true,\"later\":1}\n")
        .expect("sent");
    match served.event() {
        Event::Request(request, _) => assert_eq!(request, Request::Scan { on: true }),
        _ => panic!("a request"),
    }
}

#[test]
fn an_overlong_request_is_refused_and_ends_only_its_client() {
    let served = Served::new("overlong");
    let mut client = served.connect();
    let name = "x".repeat(5000);
    let line = format!("{{\"op\":\"device_name\",\"name\":\"{name}\"}}\n");
    client.write_all(line.as_bytes()).expect("sent");
    assert!(answer(&client).contains("request_too_long"));
    assert!(matches!(served.event(), Event::Gone(..)));
    let mut other = served.connect();
    other.write_all(b"{\"op\":\"state\"}\n").expect("sent");
    assert!(matches!(served.event(), Event::Request(Request::State, _)));
}

#[test]
fn silent_clients_and_half_a_line_keep_nobody_waiting() {
    let served = Served::new("silent");
    let mut silent: Vec<UnixStream> = (0..15).map(|_| served.connect()).collect();
    for client in &mut silent {
        client
            .write_all(b"{\"op\":\"wifi_power\",\"on\":fal")
            .expect("sent");
    }
    let mut player = served.connect();
    let started = Instant::now();
    player.write_all(b"{\"op\":\"state\"}\n").expect("sent");
    assert!(matches!(served.event(), Event::Request(Request::State, _)));
    assert!(started.elapsed() < Duration::from_secs(2));
    // Half a request from a client that dies is no request.
    drop(silent);
    for _ in 0..15 {
        assert!(matches!(served.event(), Event::Gone(..)));
    }
}

#[test]
fn a_subscriber_given_up_as_too_slow_is_told_by_a_closed_connection() {
    let served = Served::new("slow");
    let mut player = served.connect();
    player.write_all(b"{\"op\":\"subscribe\"}\n").expect("sent");
    let Event::Request(Request::Subscribe, client) = served.event() else {
        panic!("a subscriber");
    };
    // The player hangs for a while; the arbiter drops a subscriber whose send fails.
    let state = Message::State(Box::default());
    assert!((0..100_000).any(|_| !client.send(&state)), "never too slow");
    drop(client);
    let mut buffer = vec![0u8; 65_536];
    loop {
        match player.read(&mut buffer) {
            Ok(0) => break,
            Ok(_) => {}
            Err(error) => panic!("no more states and no end of the connection: {error}"),
        }
    }
}

#[test]
fn the_socket_is_for_the_group() {
    let dir = std::env::temp_dir().join(format!("y2-radiod-group-{}", std::process::id()));
    fs::create_dir_all(&dir).expect("fixture");
    let path = dir.join("s");
    let mode = || fs::metadata(&path).expect("a socket").permissions().mode() & 0o777;
    let listened = |result: io::Result<()>| {
        let mut before = 0;
        let done = listen_for(&path, |_| {
            before = mode();
            result
        });
        (before, mode(), done.is_ok())
    };
    let error = io::Error::from_raw_os_error;
    for passed in [Ok(()), Err(error(libc::EPERM)), Err(error(libc::EINVAL))] {
        let text = format!("{passed:?}");
        let (before, after, done) = listened(passed);
        assert_eq!(format!("{after:o}"), "660", "{text}");
        assert!(before != 0 && before != 0o660, "{text}: {before:o}");
        assert!(done, "{text}");
    }
    // Any other error ends the start, and the socket is not opened to a group.
    let (_, after, done) = listened(Err(error(libc::EIO)));
    assert!(!done);
    assert_ne!(after, 0o660);
    fs::remove_dir_all(&dir).expect("cleanup");
}

#[test]
fn only_root_and_the_player_are_served() {
    for own in [0, 1000] {
        assert!(admitted(own, own) && admitted(PLAYER, own));
        assert!(!admitted(990, own) && !admitted(992, own));
    }
    assert!(!admitted(1000, 0));
    // The kernel names this test's own user.
    let real = Served::new("own-user");
    assert!(real.serves(&real.connect()));
    let (served, uids) = Served::naming("users");
    for (uid, yes) in [
        (own(), true),
        (990, false),
        (PLAYER, true),
        (u32::MAX, false),
    ] {
        uids.send(uid).expect("named");
        let client = served.connect();
        if yes {
            assert!(served.serves(&client), "{uid}");
            drop(client);
            assert!(matches!(served.event(), Event::Gone(..)));
        } else {
            assert!(closed(&client), "{uid}");
        }
    }
    let more = served.events.recv_timeout(Duration::from_millis(200));
    assert!(more.is_err(), "nobody hears of the ones refused");
}

#[test]
fn a_line_without_an_end_is_cut_off_at_4096_bytes() {
    let served = Served::new("endless");
    let mut client = served.connect();
    client
        .set_write_timeout(Some(Duration::from_secs(3)))
        .expect("timeout");
    // The daemon stops reading: the rest may not get through.
    let _ = client.write_all(&vec![b'x'; 1 << 20]);
    assert!(answer(&client).contains("request_too_long"));
    // The longest line there may be, and one byte more.
    for (length, reason) in [(4096, "request_not_understood"), (4097, "request_too_long")] {
        let mut client = served.connect();
        let mut line = vec![b'x'; length];
        line.push(b'\n');
        client.write_all(&line).expect("sent");
        assert!(answer(&client).contains(reason), "{length}");
    }
}

#[test]
fn the_17th_connection_of_the_player_is_closed_and_root_still_gets_in() {
    let (served, uids) = Served::naming("places");
    let connect = |uid: u32| {
        uids.send(uid).expect("named");
        served.connect()
    };
    let mut players: Vec<UnixStream> = (0..16).map(|_| connect(PLAYER)).collect();
    for player in &players {
        assert!(served.serves(player));
    }
    assert!(closed(&connect(PLAYER)));
    let roots: Vec<UnixStream> = (0..20).map(|_| connect(own())).collect();
    for root in &roots {
        assert!(served.serves(root));
    }
    // The place is free once the arbiter took the end of its connection.
    players.pop();
    let gone = served.event();
    assert!(matches!(gone, Event::Gone(..)));
    assert!(closed(&connect(PLAYER)), "not yet");
    drop(gone);
    let next = connect(PLAYER);
    assert!(served.serves(&next));
    assert!(closed(&connect(PLAYER)));
}

#[test]
fn a_flood_of_requests_waits_in_the_socket() {
    let served = Served::new("flood");
    let mut client = served.connect();
    client
        .set_write_timeout(Some(Duration::from_millis(500)))
        .expect("timeout");
    let lines = b"{\"op\":\"state\"}\n".repeat(1024);
    assert!(
        (0..256).any(|_| client.write_all(&lines).is_err()),
        "4 MiB of requests were read"
    );
    let first = served.event();
    let more = served.events.recv_timeout(Duration::from_millis(300));
    assert!(
        matches!(more, Err(RecvTimeoutError::Timeout)),
        "one at a time"
    );
    // Another client does not wait for it.
    let other = served.connect();
    assert!(served.serves(&other));
    drop(first);
    for _ in 0..100 {
        assert!(matches!(served.event(), Event::Request(Request::State, _)));
    }
}

#[test]
fn silent_clients_wake_nobody() {
    let (served, uids) = Served::naming("asleep");
    let mut held = Vec::new();
    for uid in [PLAYER; 16].into_iter().chain([own(), own()]) {
        uids.send(uid).expect("named");
        let mut client = served.connect();
        client.write_all(b"{\"op\":\"sc").expect("sent");
        held.push(client);
    }
    let event = served.events.recv_timeout(Duration::from_millis(700));
    assert!(matches!(event, Err(RecvTimeoutError::Timeout)));
}

#[test]
fn a_client_that_never_reads_holds_the_daemon_up_once() {
    let served = Served::new("deaf");
    let mut deaf = served.connect();
    deaf.write_all(b"{\"op\":\"state\"}\n").expect("sent");
    let Event::Request(Request::State, client) = served.event() else {
        panic!("a request");
    };
    let state = Message::State(Box::default());
    let started = Instant::now();
    assert!((0..100_000).any(|_| !client.send(&state)), "never too slow");
    assert!(started.elapsed() < Duration::from_secs(4));
    let again = Instant::now();
    assert!(!client.send(&state));
    assert!(again.elapsed() < Duration::from_millis(500));
}
