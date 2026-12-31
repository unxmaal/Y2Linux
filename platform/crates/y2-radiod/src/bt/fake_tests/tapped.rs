//! A tap on headphones is over once it was carried out or its tries are used up: a car that connects
//! after that keeps its link (y2r-qtme).
use super::hostile::turn;
use super::*;

const SOON: Duration = Duration::from_secs(5);

/// The headphones were tapped and connected; a paired car is not here yet.
fn tapped(name: &str) -> Option<Harness> {
    let car = Fake {
        car: true,
        ..Fake::default()
    };
    let h = Harness::start(name, car)?;
    h.link(LONG, Link::Ready).expect("ready");
    tap(&h);
    Some(h)
}

fn done(h: &Harness, request: Request) {
    let answer = h.ask(request);
    assert!(answer.contains("\"ok\":true"), "{answer}");
}

fn tap(h: &Harness) {
    let address = ADDRESS.into();
    done(h, Request::Connect { address });
}

fn go_away(h: &Harness) {
    h.fake.lock().expect("fake").host_down = true;
    let _ = h.control.send(Control::Drop("org.bluez.Reason.Remote"));
    h.link(LONG, Link::Parked).expect("one look, then parked");
}

/// The car connects by itself.
fn car(h: &Harness) {
    h.fake.lock().expect("fake").car_connected = true;
    let _ = h.control.send(Control::Changed);
}

fn car_has_its_stream(s: &Bluetooth) -> bool {
    s.pcms.iter().any(|p| p.object == CAR_PCM)
}

fn headphones_ready(s: &Bluetooth) -> bool {
    let mut devices = s.devices.iter();
    devices.any(|d| d.address == ADDRESS && d.link == Link::Ready)
}

fn car_stays(h: &Harness) {
    car(h);
    h.until(SOON, car_has_its_stream).expect("the car's stream");
    pass(Duration::from_secs(30));
    let fake = h.fake();
    assert_eq!((fake.car_ended, fake.car_connected), (0, true));
}

#[test]
fn a_car_keeps_its_link_after_the_tapped_headphones_went_away() {
    let _turn = turn();
    let Some(h) = tapped("tapgone") else { return };
    go_away(&h);
    car_stays(&h);
}

#[test]
fn headphones_just_paired_do_not_keep_a_car_out_once_they_went_away() {
    let _turn = turn();
    let new = Fake {
        car: true,
        stranger: true,
        ..Fake::default()
    };
    let Some(h) = Harness::start("pairgone", new) else {
        return;
    };
    h.until(LONG, |s| s.powered).expect("powered");
    let address = ADDRESS.into();
    done(&h, Request::Pair { address });
    h.link(LONG, Link::Ready).expect("paired and connected");
    go_away(&h);
    car_stays(&h);
}

#[test]
fn a_tap_that_never_worked_ends_with_its_third_try() {
    let _turn = turn();
    let closed = Fake {
        car: true,
        host_down: true,
        ..Fake::default()
    };
    let Some(h) = Harness::start("tapfail", closed) else {
        return;
    };
    h.link(LONG, Link::Parked).expect("parked");
    let before = h.fake().connects;
    tap(&h);
    h.until(LONG, |s| s.failure.is_some()).expect("told");
    assert_eq!(h.fake().connects - before, 3, "tries of a tap");
    car_stays(&h);
}

#[test]
fn a_tap_still_brings_the_headphones_while_the_car_is_connected() {
    let _turn = turn();
    let Some(h) = tapped("tapcar") else { return };
    go_away(&h);
    car(&h);
    h.until(SOON, car_has_its_stream).expect("the car's stream");
    let before = h.fake().car_ended;
    h.fake.lock().expect("fake").host_down = false;
    tap(&h);
    h.until(LONG, headphones_ready)
        .expect("the tapped headphones");
    let fake = h.fake();
    assert_eq!((fake.connected, fake.car_connected), (true, false));
    assert!(fake.car_ended > before, "the tap ended the car's link");
}

#[test]
fn headphones_that_come_back_leave_the_car_connected() {
    let _turn = turn();
    let Some(h) = tapped("tapback") else { return };
    go_away(&h);
    car_stays(&h);
    let _ = h.control.send(Control::Arrive);
    h.until(LONG, headphones_ready).expect("both are connected");
    pass(Duration::from_secs(10));
    let fake = h.fake();
    assert_eq!((fake.connected, fake.car_connected), (true, true));
    assert_eq!(fake.car_ended, 0);
}

#[test]
fn a_car_keeps_its_link_after_a_sleep_and_after_a_start() {
    let _turn = turn();
    let Some(h) = tapped("tapsleep") else { return };
    go_away(&h);
    let radio = Radio::Bluetooth;
    done(&h, Request::Quiesce { radio });
    done(&h, Request::Restore { radio });
    car_stays(&h);
    drop(h);
    let away = Fake {
        car: true,
        host_down: true,
        ..Fake::default()
    };
    let Some(h) = Harness::start("tapstart", away) else {
        return;
    };
    h.until(LONG, |s| s.powered).expect("powered");
    car_stays(&h);
}
