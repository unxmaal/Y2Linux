//! `Request::Strengths`: what is heard, how often it is told, and who else gets the radio.
use super::hostile::{address, ready, stranger, turn};
use super::*;
use y2p_contract::radiod::{Device, Heard, Scan};

const OTHER: &str = "/org/bluez/hci0/dev_00_00_00_00_00_00";
const ON: Request = Request::Strengths { on: true };
const OFF: Request = Request::Strengths { on: false };
const SOON: Duration = Duration::from_secs(8);

fn heard(state: &Bluetooth, address: &str) -> Option<Heard> {
    let device: Option<&Device> = state.devices.iter().find(|d| d.address == address);
    device.and_then(|d| d.heard)
}

fn hear(h: &Harness, dbm: i16) {
    let _ = h.control.send(Control::Heard(DEVICE, dbm));
}

fn searching(h: &Harness) {
    h.done(ON);
    fake_until(h, SOON, |f| f.discovering).expect("searching");
}

fn boottime() -> u64 {
    y2p_core::clock::boottime_ns() / 1_000_000_000
}

#[test]
fn every_sighting_counts_and_a_steady_device_stays_young() {
    let _turn = turn();
    let Some(h) = stranger("strengths", Fake::default()) else {
        return;
    };
    let from = boottime();
    searching(&h);
    assert_eq!(h.fake().searches, ["every", "start"]);
    assert!(!h.fake().discoverable, "it shows the player to nobody");
    hear(&h, -61);
    let state = h
        .until(SOON, |s| heard(s, ADDRESS).is_some())
        .expect("told");
    let first = heard(&state, ADDRESS).expect("heard");
    assert!(state.strengths && first.dbm == -61);
    assert!((from..=boottime()).contains(&first.boottime_s));
    // The same value again, a real second later.
    std::thread::sleep(Duration::from_millis(1100));
    hear(&h, -61);
    let again = h.until(SOON, |s| {
        heard(s, ADDRESS).is_some_and(|h| h.boottime_s > first.boottime_s)
    });
    assert!(again.is_some(), "a steady device looks lost");
    // Silent: nothing is told, and its time stays.
    hear(&h, 127);
    assert!(
        h.until(SOON, |_| true).is_none(),
        "a sighting without a strength"
    );
    let _ = h.control.send(Control::Appears(OTHER, -80));
    let new = h
        .until(SOON, |s| heard(s, "00:00:00:00:00:00").is_some())
        .expect("a new device has its strength at once");
    assert_eq!(heard(&new, "00:00:00:00:00:00").map(|h| h.dbm), Some(-80));
    h.done(OFF);
    let ended = h.until(SOON, |s| !s.strengths).expect("ended");
    assert!(ended.devices.iter().all(|d| d.heard.is_none()));
    let fake = fake_until(&h, SOON, |f| !f.discovering).expect("stopped");
    assert_eq!(fake.searches, ["every", "start", "plain", "stop"]);
}

#[test]
fn a_crowded_place_is_told_once_a_second_and_costs_few_passes() {
    let _turn = turn();
    let Some(h) = stranger("strengthflood", Fake::default()) else {
        return;
    };
    searching(&h);
    pass(Duration::from_secs(2));
    while h.events.try_recv().is_ok() {}
    let (from, before) = (pace::now(), waking::PASSES.load(Ordering::Relaxed));
    for n in 0..1_000 {
        hear(&h, -40 - (n % 50));
        std::thread::sleep(Duration::from_millis(1));
    }
    let seconds = since(from).as_secs() as usize;
    let told = h.events.try_iter().count();
    let passes = waking::PASSES.load(Ordering::Relaxed) - before;
    assert!(told >= 2 && told <= seconds + 2, "{told} in {seconds} s");
    assert!(
        passes as usize <= seconds * 6 + 6,
        "{passes} in {seconds} s"
    );
    h.done(OFF);
}

#[test]
fn the_usual_search_and_no_search_stay_quiet() {
    let _turn = turn();
    let Some(h) = stranger("strengthquiet", Fake::default()) else {
        return;
    };
    h.done(Request::Scan { on: true });
    h.until(SOON, |s| s.discovering).expect("searching");
    assert_eq!(h.fake().searches, ["start"], "no filter");
    pass(Duration::from_secs(1));
    while h.events.try_recv().is_ok() {}
    hear(&h, -50);
    hear(&h, -70);
    let told = h.until(Duration::from_secs(4), |s| s.scan == Scan::Scanning);
    assert!(told.is_none(), "{told:?}");
}

/// Whatever needs the radio ends it, and the search that follows is a plain one.
#[test]
fn everything_else_that_needs_the_radio_wins() {
    let _turn = turn();
    let fake = Fake {
        pair_waits: true,
        ..Fake::default()
    };
    let Some(h) = stranger("strengthyields", fake) else {
        return;
    };
    searching(&h);
    h.done(Request::Scan { on: true });
    h.until(SOON, |s| !s.strengths).expect("ended by a search");
    let fake = fake_until(&h, SOON, |f| f.searches.len() > 3).expect("goes on");
    assert_eq!(fake.searches, ["every", "start", "plain", "start"]);
    let answer = h.ask(ON);
    assert!(answer.contains("connecting"), "{answer}");
    h.done(Request::Scan { on: false });
    fake_until(&h, SOON, |f| !f.discovering).expect("stopped");
    searching(&h);
    h.done(Request::Pair { address: address() });
    h.until(SOON, |s| !s.strengths).expect("ended by a pairing");
    let answer = h.ask(ON);
    assert!(answer.contains("connecting"), "{answer}");
}

#[test]
fn it_ends_with_bluetooth_a_sleep_and_its_connection() {
    let _turn = turn();
    let Some(h) = stranger("strengthends", Fake::default()) else {
        return;
    };
    let (answer, player) = h.ask_as(ON);
    assert!(answer.contains("\"ok\":true"), "{answer}");
    fake_until(&h, SOON, |f| f.discovering).expect("searching");
    h.handle.gone(player + 1000, false);
    pass(Duration::from_secs(2));
    assert!(h.fake().discovering, "another client's end is none of it");
    h.handle.gone(player, false);
    fake_until(&h, SOON, |f| !f.discovering).expect("ended with its connection");
    searching(&h);
    h.done(Request::BluetoothPower {
        on: false,
        persist: true,
    });
    h.until(SOON, |s| !s.strengths && !s.powered).expect("off");
    let answer = h.ask(ON);
    assert!(answer.contains("bluetooth_off"), "{answer}");
    assert!(!h.fake().powered, "it switches nothing on");
    h.done(Request::BluetoothPower {
        on: true,
        persist: true,
    });
    h.until(LONG, |s| s.powered).expect("on");
    // The adapter goes off by itself: BlueZ takes no filter back then, so the next search does it.
    searching(&h);
    h.change(|f| {
        (f.powered, f.discovering) = (false, false);
        f.searches.clear();
    });
    let _ = h.control.send(Control::Changed);
    h.until(SOON, |s| !s.strengths).expect("ended");
    h.until(LONG, |s| s.powered).expect("on again");
    h.done(Request::Scan { on: true });
    let fake = fake_until(&h, SOON, |f| f.searches.len() > 1).expect("searching");
    assert_eq!(fake.searches, ["plain", "start"]);
    h.done(Request::Scan { on: false });
    fake_until(&h, SOON, |f| !f.discovering).expect("stopped");
    searching(&h);
    h.done(Request::Quiesce {
        radio: Radio::Bluetooth,
    });
    h.until(SOON, |s| !s.strengths).expect("ended by a sleep");
    let answer = h.ask(ON);
    assert!(answer.contains("bluetooth_not_ready"), "{answer}");
}

#[test]
fn sound_ends_it_and_refuses_it() {
    let _turn = turn();
    let Some(h) = ready("strengthsound", Fake::default()) else {
        return;
    };
    searching(&h);
    let stream = |open| Request::Stream {
        address: address(),
        open,
    };
    h.done(stream(true));
    h.until(SOON, |s| !s.strengths).expect("ended by sound");
    let answer = h.ask(ON);
    assert!(answer.contains("bluetooth_sound"), "{answer}");
    h.done(stream(false));
    searching(&h);
}
