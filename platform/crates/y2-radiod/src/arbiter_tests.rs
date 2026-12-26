//! What the arbiter tells the Bluetooth controller about its clients.
use super::*;
use crate::bt::{Handle, Order};
use std::os::unix::net::UnixStream;

fn client() -> (Client, UnixStream) {
    let (ours, theirs) = UnixStream::pair().expect("pair");
    (Client::for_tests(ours), theirs)
}

/// An arbiter over an empty root, what the Bluetooth controller was told, and the root's folder.
fn arbiter(name: &str) -> (Arbiter, Receiver<Order>, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("y2-radiod-arbiter-{name}-{}", std::process::id()));
    std::fs::create_dir_all(dir.join("run/y2")).expect("fixture");
    let root = Root::new(&dir);
    let (bt, told) = Handle::for_tests().expect("handle");
    let arbiter = Arbiter {
        root: root.clone(),
        journal: Journal::new(&root),
        bt,
        desired_wifi: false,
        bluetooth: Bluetooth::default(),
        wifi: WifiPower::default(),
        hold: None,
        asleep_with: None,
        subscribers: Vec::new(),
        sequence: 0,
        streaming: false,
        rate: rate::Watch::default(),
    };
    (arbiter, told, dir)
}

/// The lines the daemon has sent so far.
fn lines(mut stream: &UnixStream) -> Vec<String> {
    use std::io::Read;
    stream.set_nonblocking(true).expect("nonblocking");
    let mut text = Vec::new();
    let _ = stream.read_to_end(&mut text);
    let text = String::from_utf8(text).expect("text");
    text.lines().map(str::to_owned).collect()
}

#[test]
fn only_a_subscribers_end_is_told_and_the_last_one_named() {
    let (mut arbiter, told, dir) = arbiter("ends");
    let ((asking, _a), (first, _b), (second, _c)) = (client(), client(), client());
    let ids = (asking.id, first.id, second.id);
    arbiter.event(Event::Request(Request::State, asking));
    arbiter.event(Event::Request(Request::Subscribe, first));
    arbiter.event(Event::Request(Request::Subscribe, second));
    for id in [ids.0, ids.1, ids.2, ids.2] {
        arbiter.event(Event::Gone(id, None));
    }
    let gone: Vec<(u64, bool)> = told
        .try_iter()
        .filter_map(|order| match order {
            Order::Gone { client, last } => Some((client, last)),
            Order::Request(..) => None,
        })
        .collect();
    assert_eq!(gone, [(ids.1, false), (ids.2, true)]);
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn a_second_subscribe_on_one_connection_adds_no_listener() {
    let (mut arbiter, _told, dir) = arbiter("twice");
    let (client, player) = client();
    for _ in 0..2 {
        arbiter.event(Event::Request(Request::Subscribe, client.clone()));
        assert_eq!(lines(&player).len(), 1, "each one is answered");
    }
    assert_eq!(arbiter.subscribers.len(), 1);
    arbiter.publish();
    assert_eq!(lines(&player).len(), 1, "one line for one state");
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn only_root_may_quiesce_restore_restart_and_reload() {
    let (mut arbiter, told, dir) = arbiter("kept");
    arbiter.wifi.wanted = true;
    arbiter.asleep_with = Some("12:34:56:78:90:AB".into());
    let kept = || {
        let (wifi, bluetooth) = (Radio::Wifi, Radio::Bluetooth);
        [
            Request::Quiesce { radio: wifi },
            Request::Quiesce { radio: bluetooth },
            Request::Restore { radio: wifi },
            Request::Restore { radio: bluetooth },
            Request::RestartBluetooth,
            Request::ReloadCodecs,
        ]
    };
    let ask = |arbiter: &mut Arbiter, request: Request, uid: u32| {
        let (ours, theirs) = UnixStream::pair().expect("pair");
        arbiter.event(Event::Request(request, Client::for_tests_as(ours, uid)));
        lines(&theirs).concat()
    };
    for request in kept() {
        let answer = ask(&mut arbiter, request.clone(), server::PLAYER);
        assert!(answer.contains("not_allowed"), "{request:?}: {answer}");
    }
    assert_eq!(told.try_iter().count(), 0, "the controller hears nothing");
    assert_eq!(arbiter.sequence, 0, "and nothing is published");
    assert!(arbiter.asleep_with.is_some());
    // The player's own requests go on, and root's four.
    ask(&mut arbiter, Request::Scan { on: true }, server::PLAYER);
    assert_eq!(told.try_iter().count(), 1);
    for request in kept() {
        let answer = ask(&mut arbiter, request.clone(), 0);
        assert!(!answer.contains("not_allowed"), "{request:?}: {answer}");
    }
    assert_eq!(told.try_iter().count(), 4);
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn a_connections_next_line_waits_for_whoever_carries_the_request_out() {
    use std::sync::mpsc::TryRecvError;
    let (mut arbiter, told, dir) = arbiter("turns");
    let (client, _player) = client();
    let (asking, taken) = client.asking();
    arbiter.event(Event::Request(Request::Scan { on: true }, asking));
    assert_eq!(taken.try_recv(), Err(TryRecvError::Empty), "still queued");
    drop(told.try_recv());
    assert_eq!(taken.try_recv(), Err(TryRecvError::Disconnected));
    // The subscriber stays, its request does not.
    let (asking, taken) = client.asking();
    arbiter.event(Event::Request(Request::Subscribe, asking));
    assert_eq!(taken.try_recv(), Err(TryRecvError::Disconnected));
    assert_eq!(arbiter.subscribers.len(), 1);
    std::fs::remove_dir_all(dir).expect("cleanup");
}
