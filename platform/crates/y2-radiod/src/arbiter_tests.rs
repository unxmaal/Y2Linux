//! What the arbiter tells the Bluetooth controller about its clients.
use super::*;
use crate::bt::{Handle, Order};
use std::os::unix::net::UnixStream;
use y2p_contract::radiod::Device;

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
        asleep_with: Vec::new(),
        subscribers: Vec::new(),
        sequence: 0,
        streaming: false,
        quiet: None,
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
    arbiter.asleep_with = vec!["12:34:56:78:90:AB".into()];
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
    assert!(!arbiter.asleep_with.is_empty());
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

/// Wi-Fi's switch as the test's root has it: on, wanted and with a network interface.
fn with_wifi(arbiter: &mut Arbiter, dir: &std::path::Path) -> std::path::PathBuf {
    let device = dir.join("sys/class/rfkill/rfkill0");
    std::fs::create_dir_all(&device).expect("rfkill");
    std::fs::write(device.join("type"), "wlan\n").expect("type");
    std::fs::write(device.join("soft"), "0\n").expect("soft");
    arbiter.wifi.wanted = true;
    arbiter.refresh_wifi();
    assert!(arbiter.wifi.on, "the fixture's switch is read");
    device.join("soft")
}

fn plays(arbiter: &mut Arbiter, running: bool) {
    let pcm = y2p_contract::radiod::Pcm {
        running: Some(running),
        ..Default::default()
    };
    arbiter.event(Event::Bluetooth(Box::new(Bluetooth {
        pcms: vec![pcm],
        ..Bluetooth::default()
    })));
}

#[test]
fn a_wifi_restart_during_bluetooth_music_leaves_wifi_off_until_the_music_has_ended() {
    let (mut arbiter, _told, dir) = arbiter("quiet");
    let soft = with_wifi(&mut arbiter, &dir);
    let blocked = || std::fs::read_to_string(&soft).expect("soft").trim() == "1";
    plays(&mut arbiter, true);
    let (asking, _platform) = client();
    arbiter.event(Event::Request(Request::WifiRestart, asking));
    assert!(blocked() && arbiter.wifi.held && arbiter.wifi.wanted);
    let now = Instant::now();
    arbiter.release_quiet(now + QUIET_AFTER * 10);
    assert!(blocked(), "still playing");
    // The gap between two songs is no end.
    plays(&mut arbiter, false);
    arbiter.release_quiet(now + QUIET_AFTER / 2);
    plays(&mut arbiter, true);
    arbiter.release_quiet(now + QUIET_AFTER * 10);
    assert!(blocked(), "the next song plays");
    plays(&mut arbiter, false);
    arbiter.release_quiet(Instant::now() + QUIET_AFTER);
    assert!(!blocked() && arbiter.wifi.on && !arbiter.wifi.held);
    assert!(arbiter.next_wake().is_none());
    std::fs::remove_dir_all(dir).expect("cleanup");
}

#[test]
fn wifi_held_for_the_music_obeys_the_owners_switch_and_sleep() {
    for (request, on) in [
        (
            Request::WifiPower {
                on: true,
                persist: false,
            },
            true,
        ),
        (
            Request::WifiPower {
                on: false,
                persist: false,
            },
            false,
        ),
        (Request::Quiesce { radio: Radio::Wifi }, false),
    ] {
        let (mut arbiter, _told, dir) = arbiter(&format!("owner-{on}-{}", request_name(&request)));
        with_wifi(&mut arbiter, &dir);
        plays(&mut arbiter, true);
        let ((first, _a), (second, _b)) = (client(), client());
        arbiter.event(Event::Request(Request::WifiRestart, first));
        arbiter.event(Event::Request(request, second));
        plays(&mut arbiter, false);
        arbiter.release_quiet(Instant::now() + QUIET_AFTER * 2);
        assert_eq!((arbiter.wifi.on, arbiter.wifi.held), (on, false));
        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}

fn request_name(request: &Request) -> &'static str {
    match request {
        Request::Quiesce { .. } => "sleep",
        _ => "switch",
    }
}

#[test]
fn wifi_restarts_at_once_without_music_and_for_the_players_join() {
    for (name, music, uid) in [("silent", false, 0), ("join", true, server::PLAYER)] {
        let (mut arbiter, _told, dir) = arbiter(name);
        with_wifi(&mut arbiter, &dir);
        plays(&mut arbiter, music);
        let (ours, _theirs) = UnixStream::pair().expect("pair");
        let asking = Client::for_tests_as(ours, uid);
        arbiter.event(Event::Request(Request::WifiRestart, asking));
        assert!(arbiter.wifi.on && !arbiter.wifi.held, "{name}");
        std::fs::remove_dir_all(dir).expect("cleanup");
    }
}

#[test]
fn the_streams_path_names_its_link() {
    let link = |path| music_link(path);
    assert_eq!(
        link("/org/bluez/hci0/dev_12_34_56_78_90_AB"),
        Some((0, "12:34:56:78:90:AB".to_owned()))
    );
    assert_eq!(link("/org/bluez/hci0"), None);
    assert_eq!(link("/org/bluez/x/dev_12_34_56_78_90_AB"), None);
    assert_eq!(link(""), None);
}

/// Two headsets were connected before the sleep. One that is back does not let Wi-Fi power up
/// while the other still connects.
#[test]
fn wifi_waits_at_a_wake_for_every_headset_that_was_connected() {
    let (mut arbiter, _told, dir) = arbiter("two-headsets");
    let device = |address: &str| Device {
        address: address.into(),
        connected: true,
        audio: true,
        link: Link::Ready,
        ..Device::default()
    };
    arbiter.wifi.wanted = true;
    arbiter.bluetooth.wanted = true;
    arbiter.bluetooth.devices = vec![device("12:34:56:78:90:AB"), device("12:34:56:78:90:CD")];
    let ask = |arbiter: &mut Arbiter, request: Request| {
        let (ours, _theirs) = UnixStream::pair().expect("pair");
        arbiter.event(Event::Request(request, Client::for_tests_as(ours, 0)));
    };
    ask(
        &mut arbiter,
        Request::Quiesce {
            radio: Radio::Bluetooth,
        },
    );
    for d in &mut arbiter.bluetooth.devices {
        d.link = Link::Waiting;
    }
    ask(&mut arbiter, Request::Restore { radio: Radio::Wifi });
    for (headset, held) in [(0, true), (1, false)] {
        arbiter.bluetooth.devices[headset].link = Link::Ready;
        arbiter.release_hold(Instant::now());
        assert_eq!(arbiter.hold.is_some(), held, "headset {headset} is back");
    }
    std::fs::remove_dir_all(dir).expect("cleanup");
}
