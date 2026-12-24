//! The radio daemon's socket against clients that misbehave.
use super::*;
use std::{
    io::Read,
    sync::mpsc::{channel, Receiver},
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
    assert!(matches!(served.event(), Event::Gone(_)));
    let mut other = served.connect();
    other.write_all(b"{\"op\":\"state\"}\n").expect("sent");
    assert!(matches!(served.event(), Event::Request(Request::State, _)));
}

#[test]
fn silent_clients_and_half_a_line_keep_nobody_waiting() {
    let served = Served::new("silent");
    let mut silent: Vec<UnixStream> = (0..60).map(|_| served.connect()).collect();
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
    for _ in 0..60 {
        assert!(matches!(served.event(), Event::Gone(_)));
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
