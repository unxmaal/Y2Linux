//! Whom a yes is for: a stranger's device in reach while the owner lets a device in, and what the
//! owner is asked.
use super::hostile::{address, turn};
use super::*;
use y2p_contract::radiod::{Bluetooth, Pairing};

const STRANGER: &str = "/org/bluez/hci0/dev_00_00_00_00_00_00";
/// What BlueZ asks for when a device opens its sound or its buttons (a2dp.c, avctp.c).
const SOUND: &str = "0000110d-0000-1000-8000-00805f9b34fb";
const BUTTONS: &str = "0000110e-0000-1000-8000-00805f9b34fb";
const DIAL_UP: &str = "00001103-0000-1000-8000-00805f9b34fb";
const SOON: Duration = Duration::from_secs(5);

/// BlueZ asks the agent about `device` and waits: whether it got a yes.
fn asks(
    h: &Harness,
    device: &'static str,
    member: &'static str,
    service: &'static str,
) -> mpsc::Receiver<bool> {
    let (bus, agent) = (h._bus.address.clone(), h.fake().agent.expect("agent"));
    let (told, answer) = mpsc::channel();
    std::thread::spawn(move || {
        let mut channel = Channel::open_private(&bus).expect("bus");
        channel.register().expect("register");
        let asking = Connection::from(channel);
        let proxy = asking.with_proxy(agent, super::super::agent::PATH, LONG);
        let path = DbusPath::from(device);
        let call = ("org.bluez.Agent1", member);
        let yes = if service.is_empty() {
            proxy
                .method_call::<(), _, _, _>(call.0, call.1, (path,))
                .is_ok()
        } else {
            proxy
                .method_call::<(), _, _, _>(call.0, call.1, (path, service))
                .is_ok()
        };
        let _ = told.send(yes);
    });
    answer
}

fn said(answer: &mpsc::Receiver<bool>) -> Option<bool> {
    answer.recv_timeout(patience(SOON)).ok()
}

fn shown(h: &Harness) -> Pairing {
    h.until(SOON, |s| s.pairing.is_some())
        .expect("asked")
        .pairing
        .expect("question")
}

/// The owner searches: the player is visible, and the stranger's device is in reach too.
fn searching(name: &str) -> Option<Harness> {
    let fake = Fake {
        crowd: 1,
        pair_waits: true,
        ..Fake::default()
    };
    let h = hostile::stranger(name, fake)?;
    h.done(Request::Scan { on: true });
    fake_until(&h, SOON, |f| f.discoverable && f.pairable).expect("visible");
    Some(h)
}

/// The owner taps their own headphones, which take their time.
fn pairing(h: &Harness) -> Bluetooth {
    h.done(Request::Pair { address: address() });
    h.link(SOON, Link::Pairing).expect("pairing")
}

#[test]
fn the_player_hides_once_the_owner_chose_their_headphones() {
    let _turn = turn();
    let Some(h) = searching("chosen") else { return };
    pairing(&h);
    let hidden = fake_until(&h, SOON, |f| !f.discoverable).expect("hidden while pairing");
    assert!(
        hidden.pairable,
        "its own pairing is saved only while Pairable"
    );
    // A search by an app or a second page does not show the player again meanwhile.
    h.done(Request::Scan { on: true });
    fake_until(&h, SOON, |f| {
        f.discoveries.iter().filter(|on| **on).count() > 1
    })
    .expect("search");
    pass(Duration::from_millis(300));
    assert!(!h.fake().discoverable, "shown again during the pairing");
    h.change(|f| f.pair_waits = false);
    fake_until(&h, LONG, |f| f.trusted && !f.pairable).expect("paired, no longer pairable");
}

#[test]
fn a_stranger_is_refused_while_the_owner_pairs_their_headphones() {
    let _turn = turn();
    let Some(h) = searching("other") else { return };
    pairing(&h);
    for member in ["RequestAuthorization", "RequestPinCode"] {
        let answer = asks(&h, STRANGER, member, "");
        assert_eq!(said(&answer), Some(false), "{member} waits for a yes");
    }
    // The question of the headphones themselves is still the owner's.
    let answer = asks(&h, DEVICE, "RequestAuthorization", "");
    assert_eq!(shown(&h).device, DEVICE);
    h.done(say(true));
    assert_eq!(said(&answer), Some(true));
}

#[test]
fn a_strangers_open_question_ends_when_the_owner_picks_their_headphones() {
    let _turn = turn();
    let Some(h) = searching("before") else { return };
    let answer = asks(&h, STRANGER, "RequestAuthorization", "");
    assert_eq!(shown(&h).device, STRANGER);
    let now = pairing(&h);
    assert_eq!(said(&answer), Some(false), "it waits for the next yes");
    assert!(now.pairing.is_none(), "still shown");
}

#[test]
fn a_late_answer_does_not_hit_the_next_question() {
    let _turn = turn();
    let Some(h) = searching("late") else { return };
    let first = asks(&h, DEVICE, "RequestAuthorization", "");
    let old = shown(&h).question;
    h.done(say(false));
    assert_eq!(said(&first), Some(false));
    h.until(SOON, |s| s.pairing.is_none()).expect("over");
    let second = asks(&h, STRANGER, "RequestAuthorization", "");
    let new = shown(&h).question;
    assert!(
        old.is_some() && new.is_some() && old != new,
        "{old:?} {new:?}"
    );
    for accept in [true, false] {
        let answer = h.ask(Request::Confirm {
            accept,
            question: old,
        });
        assert!(answer.contains("pairing_question_over"), "{answer}");
    }
    assert!(second.try_recv().is_err(), "still the owner's to answer");
    h.done(Request::Confirm {
        accept: true,
        question: new,
    });
    assert_eq!(said(&second), Some(true));
}

#[test]
fn a_pairing_without_a_code_says_so() {
    let _turn = turn();
    let Some(h) = searching("words") else { return };
    let _answer = asks(&h, STRANGER, "RequestAuthorization", "");
    let asked = shown(&h);
    assert!(asked.without_code && asked.service.is_none(), "{asked:?}");
    assert!(asked.display.contains("without a code"), "{asked:?}");
}

/// A car that was let in opens its sound and its buttons without a second question; anything else
/// it asks for is the owner's to answer, and named.
#[test]
fn a_device_just_let_in_gets_only_its_audio_unasked() {
    let _turn = turn();
    let Some(h) = searching("letin") else { return };
    let paired = asks(&h, DEVICE, "RequestAuthorization", "");
    let _ = shown(&h);
    h.done(say(true));
    assert_eq!(said(&paired), Some(true));
    for service in [SOUND, BUTTONS] {
        let answer = asks(&h, DEVICE, "AuthorizeService", service);
        assert_eq!(said(&answer), Some(true), "{service}");
    }
    let other = asks(&h, DEVICE, "AuthorizeService", DIAL_UP);
    let asked = shown(&h);
    assert!(asked.without_code, "{asked:?}");
    assert_eq!(asked.service.as_deref(), Some("service 1103"));
    h.done(say(false));
    assert_eq!(said(&other), Some(false));
}

/// Headphones with a fixed PIN: a random one would not match, so BlueZ hears no and goes on.
#[test]
fn headphones_with_a_fixed_pin_pair_as_before() {
    let _turn = turn();
    let Some(h) = searching("fixedpin") else {
        return;
    };
    pairing(&h);
    let answer = asks(&h, DEVICE, "RequestPinCode", "");
    assert_eq!(said(&answer), Some(false));
    assert!(h
        .until(Duration::from_millis(300), |s| s.pairing.is_some())
        .is_none());
    h.change(|f| f.pair_waits = false);
    fake_until(&h, LONG, |f| f.trusted).expect("paired");
    h.link(LONG, Link::Ready).expect("and used");
}

// ---- recovery ----------------------------------------------------------------------------------

/// A device that got no yes may stay connected without its services. Its link is ended again and
/// again; the adapter, with the owner's pairing on it, stays on.
#[test]
fn a_refused_device_does_not_switch_the_adapter_off_during_the_pairing() {
    let _turn = turn();
    let fake = Fake {
        pair_waits: true,
        car: true,
        car_unknown: true,
        car_connected: true,
        ..Fake::default()
    };
    let Some(h) = hostile::stranger("refused", fake) else {
        return;
    };
    pairing(&h);
    let _ = h.control.send(Control::Changed);
    pass(Duration::from_secs(50));
    assert_eq!(h.fake().powers, [true], "switched under the pairing");
    assert!(
        h.fake().car_ended >= links::QUICK_DROPS,
        "its link is ended"
    );
}

/// The link of a device that was never let in is not one to protect from a recovery step.
#[test]
fn an_unknown_device_does_not_hold_up_the_recovery_of_the_owners_headphones() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "unknownlink",
        Fake {
            never_resolves: true,
            no_pcm: true,
            disconnect_takes: Duration::from_secs(600),
            car: true,
            car_unknown: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connected).expect("half connected");
    h.change(|f| f.car_connected = true);
    let _ = h.control.send(Control::Changed);
    fake_until(&h, Duration::from_secs(90), |f| f.powers.contains(&false))
        .expect("the adapter is switched for them");
}
