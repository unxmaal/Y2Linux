//! A look at the radio, or work for a headset that is not there, never ends music that plays; and
//! what really ended is still seen in time.
use super::hostile::{address, ready, turn};
use super::*;

const CAR_ADDRESS: &str = "00:00:00:00:CA:12";

/// The player holds this stream open and BlueALSA runs it.
fn playing(h: &Harness, address: String) {
    h.change(|f| f.running = true);
    h.done(Request::Stream {
        address,
        open: true,
    });
    let _ = h.control.send(Control::Changed);
    h.until(LONG, runs).expect("playing");
}

fn runs(s: &Bluetooth) -> bool {
    s.pcms.iter().any(|p| p.running == Some(true))
}

/// The car connects by itself and plays.
fn car_plays(h: &Harness) {
    h.change(|f| f.car_connected = true);
    playing(h, CAR_ADDRESS.into());
}

fn restarts_bluez(s: &Bluetooth) -> bool {
    s.recovery.as_deref() == Some("bluez_restart")
}

/// BlueALSA takes half a second longer than the daemon waits (in real time).
fn one_slow_answer(h: &Harness) {
    h.change(|f| f.alsa_takes = Duration::from_millis(1500) * pace::SPEED);
    let _ = h.control.send(Control::Changed);
}

// ---- BlueALSA does not answer -----------------------------------------------------------------

#[test]
fn one_slow_look_does_not_show_a_playing_stream_as_gone() {
    let _turn = turn();
    let Some(h) = ready("slowalsa", Fake::default()) else {
        return;
    };
    playing(&h, address());
    one_slow_answer(&h);
    let gone = h.until(Duration::from_secs(50), |s| s.pcms.is_empty());
    assert!(gone.is_none(), "the playing stream is published as gone");
}

#[test]
fn a_stream_that_ended_behind_a_slow_look_is_seen_to_end() {
    let _turn = turn();
    let Some(h) = ready("slowend2", Fake::default()) else {
        return;
    };
    playing(&h, address());
    h.change(|f| f.no_pcm = true);
    one_slow_answer(&h);
    h.until(Duration::from_secs(50), |s| s.pcms.is_empty())
        .expect("the next look shows the end");
}

#[test]
fn headphones_that_leave_take_their_stream_along_although_bluealsa_is_silent() {
    let _turn = turn();
    let Some(h) = ready("leavesilent", Fake::default()) else {
        return;
    };
    playing(&h, address());
    h.change(|f| {
        f.alsa_deaf = true;
        f.host_down = true;
    });
    let _ = h.control.send(Control::Drop("org.bluez.Reason.Timeout"));
    let left = h
        .until(LONG, |s| s.devices.iter().all(|d| !d.connected))
        .expect("gone");
    assert!(left.pcms.is_empty(), "{:?}", left.pcms);
}

#[test]
fn the_streams_of_a_bluealsa_that_ended_are_gone_at_once() {
    let _turn = turn();
    let Some(h) = ready("alsaends", Fake::default()) else {
        return;
    };
    playing(&h, address());
    let _ = h.control.send(Control::AlsaEnds);
    let ended = h
        .until(Duration::from_secs(5), |s| s.pcms.is_empty())
        .expect("seen");
    assert!(!ended.bluealsa && ended.devices[0].connected);
}

#[test]
fn a_bluealsa_that_hangs_is_not_believed_for_ever_and_bluez_not_blamed() {
    let _turn = turn();
    let Some(h) = ready("alsahangs", Fake::default()) else {
        return;
    };
    playing(&h, address());
    h.change(|f| f.alsa_deaf = true);
    let _ = h.control.send(Control::Changed);
    let blamed = |s: &Bluetooth| assert!(!restarts_bluez(s), "counted as a silence of BlueZ");
    h.until(Duration::from_secs(90), |s| {
        blamed(s);
        s.pcms.is_empty()
    })
    .expect("its streams are given up");
    h.until(Duration::from_secs(60), |s| {
        blamed(s);
        false
    });
    h.change(|f| f.alsa_deaf = false);
    h.until(LONG, runs).expect("seen again once it answers");
}

// ---- recovery for one device --------------------------------------------------------------------

#[test]
fn a_page_for_absent_headphones_does_not_switch_the_adapter_off_under_the_car() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "pagecar",
        Fake {
            always_in_progress: true,
            car: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connects == 2).expect("the second page");
    car_plays(&h);
    pass(Duration::from_secs(40));
    let fake = h.fake();
    assert_eq!(fake.powers, [true], "switched under the car's music");
    assert!(fake.car_connected);
}

#[test]
fn a_link_that_cannot_be_ended_does_not_switch_the_adapter_off_under_the_car() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "linkcar",
        Fake {
            never_resolves: true,
            no_pcm: true,
            disconnect_takes: Duration::from_secs(600),
            car: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connected).expect("half connected");
    // Connected is enough: the car need not play.
    h.change(|f| f.car_connected = true);
    let _ = h.control.send(Control::Changed);
    pass(Duration::from_secs(90));
    assert_eq!(h.fake().powers, [true], "switched under the car");
}

#[test]
fn headphones_without_a_stream_do_not_restart_bluealsa_under_the_car() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "nopcmcar",
        Fake {
            no_pcm: true,
            car: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connected).expect("connected");
    car_plays(&h);
    let restarted = h.until(Duration::from_secs(50), |s| {
        matches!(
            s.recovery.as_deref(),
            Some("bluealsa_restart" | "bluez_restart" | "power_cycle")
        )
    });
    assert!(restarted.is_none(), "{restarted:?}");
    assert!(h.fake().car_connected);
}

// ---- BlueZ does not answer ------------------------------------------------------------------

/// Music plays and BlueZ hangs.
fn hangs_under_music(name: &str) -> Option<Harness> {
    let h = ready(name, Fake::default())?;
    playing(&h, address());
    h.change(|f| f.deaf = true);
    let _ = h.control.send(Control::Changed);
    Some(h)
}

#[test]
fn a_bluez_that_hangs_is_restarted_when_the_music_stops() {
    let _turn = turn();
    for (name, closes) in [("hangsclose", true), ("hangsends", false)] {
        let Some(h) = hangs_under_music(name) else {
            return;
        };
        let restarted = h.until(LONG, restarts_bluez);
        assert!(restarted.is_none(), "restarted while a stream ran");
        let stopped = pace::now();
        if closes {
            h.done(Request::Stream {
                address: address(),
                open: false,
            });
        } else {
            h.change(|f| f.running = false);
            let _ = h.control.send(Control::Changed);
        }
        h.until(LONG, restarts_bluez).expect("restarted");
        let took = since(stopped);
        assert!(took < Duration::from_secs(20), "{name}: {took:?}");
    }
}

#[test]
fn a_bluez_that_hangs_is_restarted_although_the_music_never_stops() {
    let _turn = turn();
    let Some(h) = hangs_under_music("hangslong") else {
        return;
    };
    h.until(Duration::from_secs(360), restarts_bluez)
        .expect("restarted in the end");
}
