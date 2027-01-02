//! Attacks on the controller, each its own test named for what the owner is entitled to. They share
//! `TEST_BUS` and the CPU count, so one scenario runs at a time (`turn`).
use super::*;
use std::sync::MutexGuard;

/// Calls the fake has not answered yet, and when it does (none: when their flag clears).
pub(super) type Late = Arc<Mutex<Vec<(Option<Instant>, Message)>>>;

static TURN: Mutex<()> = Mutex::new(());

pub(super) fn turn() -> MutexGuard<'static, ()> {
    TURN.lock().unwrap_or_else(|e| e.into_inner())
}

fn member(message: &Message) -> String {
    message.member().map(|m| m.to_string()).unwrap_or_default()
}

/// BlueZ's object manager, not BlueALSA's.
fn path_is_root(message: &Message) -> bool {
    message.path().is_some_and(|p| &*p == "/")
}

/// Keep a call for later as BlueZ would; the call back when it is answered now.
pub(super) fn hold(
    fake: &Mutex<Fake>,
    late: &Late,
    message: Message,
    connection: &Connection,
) -> Option<Message> {
    let mut fake = fake.lock().expect("fake");
    let mut late = late.lock().expect("late");
    let waiting = |late: &[(Option<Instant>, Message)], name: &str| {
        late.iter().position(|(_, m)| member(m) == name)
    };
    let after = |wait: Duration| Some(pace::now() + wait);
    match member(&message).as_str() {
        // device.c pair_device: a second Pair while bonding is InProgress.
        "Pair" if waiting(&late, "Pair").is_some() => {
            fake.pairs += 1;
            let busy = message.error(&"org.bluez.Error.InProgress".into(), c"In Progress");
            let _ = connection.send(busy);
        }
        "Pair" if fake.pair_waits => late.push((None, message)),
        "CancelPairing" => {
            fake.pair_cancels += 1;
            if let Some(at) = waiting(&late, "Pair") {
                let (_, pair) = late.remove(at);
                let _ = connection.send(pair.error(
                    &"org.bluez.Error.AuthenticationCanceled".into(),
                    c"Authentication Canceled",
                ));
            }
            return Some(message);
        }
        "ConnectProfile" if fake.page_waits => {
            fake.connects += 1;
            late.push((None, message));
        }
        "StartDiscovery" => {
            fake.discoveries.push(true);
            if fake.discovery_takes.is_zero() {
                return Some(message);
            }
            late.push((after(fake.discovery_takes), message));
        }
        "StopDiscovery" if fake.lost_stops > 0 => {
            fake.lost_stops -= 1;
            fake.searches.push("lost");
        }
        "Disconnect" => {
            if let Some(at) = waiting(&late, "ConnectProfile") {
                let (_, page) = late.remove(at);
                let _ = connection
                    .send(page.error(&"org.bluez.Error.Failed".into(), c"br-connection-canceled"));
            }
            if fake.disconnect_takes.is_zero() {
                return Some(message);
            }
            late.push((after(fake.disconnect_takes), message));
            // A profile that closes first is a change of the device already.
            let _ = connection.send(changed(DEVICE, "org.bluez.Device1"));
        }
        "GetManagedObjects" if fake.deaf && path_is_root(&message) => late.push((None, message)),
        "GetManagedObjects" if fake.alsa_deaf && !path_is_root(&message) => {
            late.push((None, message));
        }
        "GetManagedObjects" if !fake.alsa_takes.is_zero() && !path_is_root(&message) => {
            let wait = std::mem::take(&mut fake.alsa_takes);
            late.push((after(wait), message));
        }
        "GetManagedObjects" if !fake.look_takes.is_zero() => {
            let wait = std::mem::take(&mut fake.look_takes);
            late.push((after(wait), message));
        }
        _ => return Some(message),
    }
    None
}

/// Answer the kept calls whose time has come.
pub(super) fn release(fake: &Mutex<Fake>, late: &Late, connection: &Connection) {
    let due: Vec<Message> = {
        let fake = fake.lock().expect("fake");
        let mut late = late.lock().expect("late");
        let now = pace::now();
        let (due, kept) = late.drain(..).partition(|(at, message)| match at {
            Some(at) => *at <= now,
            None if member(message) == "Pair" => !fake.pair_waits,
            None if member(message) == "GetManagedObjects" => match path_is_root(message) {
                true => !fake.deaf,
                false => !fake.alsa_deaf,
            },
            None => !fake.page_waits || !fake.powered,
        });
        *late = kept;
        let due: Vec<(Option<Instant>, Message)> = due;
        due.into_iter().map(|(_, message)| message).collect()
    };
    for message in due {
        if member(&message) == "ConnectProfile" {
            let mut fake = fake.lock().expect("fake");
            if !fake.powered {
                // BlueZ ends a page with the adapter.
                let down = message.error(&"org.bluez.Error.Failed".into(), c"Host is down");
                let _ = connection.send(down);
                continue;
            }
            // Counted when it came.
            fake.connects -= 1;
        }
        let _ = connection.send(answer(fake, &message, connection));
    }
}

impl Harness {
    pub(super) fn change(&self, change: impl FnOnce(&mut Fake)) {
        change(&mut self.fake.lock().expect("fake"));
    }

    /// Ask and expect a yes.
    pub(super) fn done(&self, request: Request) {
        let answer = self.ask(request);
        assert!(answer.contains("\"ok\":true"), "{answer}");
    }

    /// bluetoothd ends and starts again: its names leave the bus and come back with a new owner.
    pub(super) fn restart_bluez(&mut self) {
        self.stop.store(true, Ordering::Release);
        self.server.take().expect("server").join().expect("ended");
        self.stop = Arc::new(AtomicBool::new(false));
        let (control, controls) = mpsc::channel();
        let (ready, served) = mpsc::channel();
        self.control = control;
        self.change(|f| f.agent = None);
        let (address, fake, stop) = (
            self._bus.address.clone(),
            self.fake.clone(),
            self.stop.clone(),
        );
        self.server = Some(std::thread::spawn(move || {
            serve(address, fake, stop, ready, controls)
        }));
        served
            .recv_timeout(Duration::from_secs(5))
            .expect("served again");
    }
}

pub(super) fn address() -> String {
    ADDRESS.into()
}

/// A connected headset, ready for music.
pub(super) fn ready(name: &str, fake: Fake) -> Option<Harness> {
    let h = Harness::start(name, fake)?;
    h.link(LONG, Link::Ready).expect("ready");
    Some(h)
}

/// An unpaired headset in reach, Bluetooth on.
pub(super) fn stranger(name: &str, fake: Fake) -> Option<Harness> {
    let h = Harness::start(
        name,
        Fake {
            stranger: true,
            ..fake
        },
    )?;
    fake_until(&h, LONG, |f| f.powered && f.agent.is_some()).expect("on");
    h.until(LONG, |s| s.powered && !s.devices.is_empty())
        .expect("seen");
    Some(h)
}

// ---- pairing ---------------------------------------------------------------------------------

#[test]
fn a_second_tap_on_pair_does_not_cancel_the_pairing() {
    let _turn = turn();
    let Some(h) = stranger(
        "pairtwice",
        Fake {
            pair_waits: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    h.done(Request::Pair { address: address() });
    h.done(Request::Pair { address: address() });
    pass(Duration::from_secs(1));
    h.change(|f| f.pair_waits = false);
    let paired = fake_until(&h, Duration::from_secs(5), |f| f.trusted);
    let fake = h.fake();
    assert_eq!(fake.pair_cancels, 0, "the second tap cancelled the pairing");
    assert!(paired.is_some(), "the headphones are paired");
    h.link(LONG, Link::Ready).expect("and used");
}

#[test]
fn the_owner_can_cancel_a_pairing() {
    let _turn = turn();
    for (n, cancel) in [
        Request::Disconnect { address: address() },
        Request::Forget { address: address() },
        Request::Confirm { accept: false },
        Request::BluetoothPower {
            on: false,
            persist: true,
        },
        Request::Quiesce {
            radio: Radio::Bluetooth,
        },
    ]
    .into_iter()
    .enumerate()
    {
        let fake = Fake {
            pair_waits: true,
            ..Fake::default()
        };
        let Some(h) = stranger(&format!("cancel{n}"), fake) else {
            return;
        };
        h.done(Request::Pair { address: address() });
        h.link(LONG, Link::Pairing).expect("pairing");
        h.done(cancel.clone());
        let ended = fake_until(&h, Duration::from_secs(5), |f| f.pair_cancels == 1);
        assert!(ended.is_some(), "{cancel:?} did not cancel");
        let after = h.until(Duration::from_secs(5), |s| {
            s.devices.iter().all(|d| d.link != Link::Pairing)
        });
        let after = after.expect("no longer pairing");
        assert!(after.failure.is_none(), "{cancel:?}: {:?}", after.failure);
        assert!(!h.fake().pairable, "{cancel:?}");
    }
}

#[test]
fn a_tap_on_another_device_does_not_disturb_the_pairing() {
    let _turn = turn();
    let fake = Fake {
        pair_waits: true,
        crowd: 1,
        ..Fake::default()
    };
    let Some(h) = stranger("pairother", fake) else {
        return;
    };
    h.done(Request::Pair { address: address() });
    let other = Request::Pair {
        address: "00:00:00:00:00:00".into(),
    };
    let answer = h.ask(other);
    assert!(answer.contains("pairing_in_progress"), "{answer}");
    h.until(LONG, |s| s.failure.is_some())
        .expect("the owner is told");
    h.change(|f| f.pair_waits = false);
    fake_until(&h, LONG, |f| f.trusted).expect("paired");
    assert_eq!(h.fake().pair_cancels, 0);
}

#[test]
fn switching_bluetooth_off_ends_a_waiting_pairing() {
    let _turn = turn();
    let Some(h) = ready(
        "repairoff",
        Fake {
            vanishes: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    h.done(Request::Pair { address: address() });
    fake_until(&h, Duration::from_secs(5), |f| f.removes == 1).expect("old pairing removed");
    for on in [false, true] {
        h.done(Request::BluetoothPower { on, persist: true });
        fake_until(&h, Duration::from_secs(10), |f| f.powered == on).expect("switched");
    }
    h.change(|f| f.hidden = false);
    let _ = h.control.send(Control::Drop("org.bluez.Reason.Remote"));
    pass(Duration::from_secs(4));
    assert_eq!(
        h.fake().pairs,
        0,
        "paired although the owner switched Bluetooth off meanwhile"
    );
}

#[test]
fn a_question_of_a_bluez_that_ended_does_not_block_the_next_one() {
    let _turn = turn();
    let Some(mut h) = stranger("staleask", Fake::default()) else {
        return;
    };
    let _ = h.control.send(Control::Pair);
    h.until(Duration::from_secs(5), |s| s.pairing.is_some())
        .expect("asked");
    h.restart_bluez();
    fake_until(&h, LONG, |f| f.agent.is_some()).expect("agent registered again");
    let bus = h._bus.address.clone();
    let _ = h.control.send(Control::AskCode(bus, "RequestPinCode"));
    let asked = h.until(Duration::from_secs(5), |s| {
        s.pairing
            .as_ref()
            .is_some_and(|p| p.display.starts_with("Type PIN"))
    });
    assert!(
        asked.is_some(),
        "the new question was refused unseen: {:?}",
        h.fake().pin_answer
    );
}

#[test]
fn a_pairing_the_headphones_never_answer_ends_when_bluetooth_goes_off() {
    let _turn = turn();
    let Some(h) = stranger(
        "pairoff",
        Fake {
            pair_waits: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    h.done(Request::Pair { address: address() });
    h.link(Duration::from_secs(5), Link::Pairing)
        .expect("shown as pairing");
    h.done(Request::BluetoothPower {
        on: false,
        persist: true,
    });
    let off = fake_until(&h, Duration::from_secs(10), |f| !f.powered).expect("off");
    assert!(!off.pairable, "no longer pairable");
}

#[test]
fn an_answer_without_a_question_is_refused() {
    let _turn = turn();
    let Some(h) = stranger("noquestion", Fake::default()) else {
        return;
    };
    for accept in [true, false] {
        let answer = h.ask(Request::Confirm { accept });
        assert!(answer.contains("no_pairing_question"), "{answer}");
    }
    let _ = h.control.send(Control::Pair);
    h.until(Duration::from_secs(5), |s| s.pairing.is_some())
        .expect("asked");
    h.done(Request::Confirm { accept: false });
    let answer = h.ask(Request::Confirm { accept: true });
    assert!(answer.contains("no_pairing_question"), "{answer}");
}

// ---- searching -------------------------------------------------------------------------------

/// The owner ends a search that BlueZ starts `takes` ms after it was asked to.
fn ends_a_late_search(takes: u64) {
    let fake = Fake {
        discovery_takes: Duration::from_millis(takes),
        ..Fake::default()
    };
    let Some(h) = stranger(&format!("latescan{takes}"), fake) else {
        return;
    };
    h.done(Request::Scan { on: true });
    fake_until(&h, Duration::from_secs(5), |f| f.discoveries == [true]).expect("asked BlueZ");
    h.done(Request::Scan { on: false });
    let stopped = fake_until(&h, LONG, |f| f.discoveries.len() > 1 && !f.discovering);
    assert!(
        stopped.is_some(),
        "the radio still searches, nobody stops it: {:?}",
        h.fake().discoveries
    );
    pass(Duration::from_secs(12));
    assert_eq!(h.fake().discoveries, [true, false], "ended once");
}

#[test]
fn a_search_the_owner_ended_does_not_go_on_in_the_radio() {
    let _turn = turn();
    ends_a_late_search(1500);
}

#[test]
fn a_search_that_starts_after_its_answer_was_given_up_is_ended_too() {
    let _turn = turn();
    ends_a_late_search(16_000);
}

#[test]
fn a_search_ends_with_the_connection_of_the_player_that_asked() {
    let _turn = turn();
    let Some(h) = ready("playergone", Fake::default()) else {
        return;
    };
    let (answer, player) = h.ask_as(Request::Scan { on: true });
    assert!(answer.contains("\"ok\":true"), "{answer}");
    fake_until(&h, LONG, |f| f.discovering).expect("searching");
    h.handle.gone(player + 1000, false);
    pass(Duration::from_secs(2));
    assert!(h.fake().discovering, "another client's end is none of it");
    h.handle.gone(player, true);
    let started = pace::now();
    fake_until(&h, LONG, |f| !f.discovering).expect("ended");
    assert!(
        since(started) < Duration::from_secs(8),
        "ended by its own time"
    );
}

#[test]
fn my_paired_headphones_stay_listed_among_many_devices() {
    let _turn = turn();
    let Some(h) = ready("crowd", Fake::default()) else {
        return;
    };
    h.change(|f| f.crowd = 200);
    h.done(Request::Scan { on: true });
    let state = h
        .until(Duration::from_secs(10), |s| s.devices.len() > 100)
        .expect("the crowd is listed");
    assert!(
        state.devices.iter().any(|d| d.address == ADDRESS),
        "{} devices listed, the connected headphones not among them",
        state.devices.len()
    );
}

// ---- connecting ------------------------------------------------------------------------------

#[test]
fn a_headset_that_never_sets_up_is_given_up_not_all_of_bluetooth() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "halfforever",
        Fake {
            never_resolves: true,
            no_pcm: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    let given_up = h
        .until(Duration::from_secs(100), |s| {
            s.service == Service::Failed
                || s.recovery.as_deref() == Some("power_cycle")
                || s.devices.iter().any(|d| d.link == Link::Parked)
        })
        .expect("an end");
    let fake = h.fake();
    assert_eq!(given_up.devices[0].link, Link::Parked, "{given_up:?}");
    assert!(given_up.failure.is_some(), "the owner is told");
    pass(Duration::from_secs(5));
    assert_eq!(h.fake().connects, links::QUICK_DROPS, "and left alone");
    assert_eq!(fake.powers, [true], "the adapter stays on for the others");
}

/// BlueZ gets nowhere with this headset: the adapter goes off and on, `within` this time.
fn recovers_with_a_power_cycle(name: &str, within: u64, fake: Fake) {
    let Some(h) = Harness::start(name, fake) else {
        return;
    };
    let cycled = fake_until(&h, LONG, |f| f.powers == [true, false, true]);
    assert!(cycled.is_some(), "{:?}", h.fake().powers);
    let took = since(h.started);
    assert!(took < Duration::from_secs(within), "{took:?}");
}

#[test]
fn a_bluez_that_never_ends_a_page_is_still_recovered() {
    let _turn = turn();
    let fake = Fake {
        always_in_progress: true,
        ..Fake::default()
    };
    recovers_with_a_power_cycle("stuckpage", 45, fake);
}

#[test]
fn a_bluez_that_never_ends_a_link_is_still_recovered() {
    let _turn = turn();
    let fake = Fake {
        never_resolves: true,
        no_pcm: true,
        disconnect_takes: Duration::from_secs(600),
        ..Fake::default()
    };
    recovers_with_a_power_cycle("stucklink", 45, fake);
}

#[test]
fn a_bluez_that_hangs_is_restarted_soon() {
    let _turn = turn();
    let Some(h) = ready("hangs", Fake::default()) else {
        return;
    };
    let started = pace::now();
    h.change(|f| f.deaf = true);
    h.done(Request::Scan { on: false });
    h.until(LONG, |s| s.recovery.as_deref() == Some("bluez_restart"))
        .expect("restarted");
    assert!(
        since(started) < Duration::from_secs(40),
        "{:?}",
        since(started)
    );
}

#[test]
fn a_slow_disconnect_does_not_switch_the_adapter_off() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "slowend",
        Fake {
            never_resolves: true,
            no_pcm: true,
            disconnect_takes: Duration::from_millis(1500),
            ..Fake::default()
        },
    ) else {
        return;
    };
    h.until(LONG, |s| s.recovery.as_deref() == Some("cancel_page"))
        .expect("the half connected link is cancelled");
    pass(Duration::from_secs(4));
    assert_eq!(
        h.fake().powers,
        [true],
        "one cancel became an adapter off and on"
    );
}

#[test]
fn a_device_set_to_connect_only_when_asked_stays_away_after_a_sleep() {
    let _turn = turn();
    let Some(h) = ready("manualwake", Fake::default()) else {
        return;
    };
    h.done(Request::Connect { address: address() });
    h.done(Request::AutoConnect {
        address: address(),
        on: false,
    });
    // The second sleep comes after a tap on it.
    for round in 0..2 {
        let radio = Radio::Bluetooth;
        h.done(Request::Quiesce { radio });
        let before = h.fake().connects;
        h.done(Request::Restore { radio });
        fake_until(&h, LONG, |f| f.powered).expect("awake");
        pass(links::ADOPTION + Duration::from_secs(3));
        assert_eq!(h.fake().connects, before, "not asked, sleep {round}");
        let tapped = pace::now();
        h.done(Request::Connect { address: address() });
        fake_until(&h, LONG, |f| f.connected).expect("a tap still connects");
        assert!(since(tapped) < links::ADOPTION, "at once");
    }
}

#[test]
fn a_tap_is_finished_although_the_device_connects_only_when_asked() {
    let _turn = turn();
    let Some(h) = Harness::prepared(
        "manualtap",
        Fake {
            host_down: true,
            ..Fake::default()
        },
        "Auto",
        |dir| {
            let policy = format!(r#"{{"schema":1,"preference":"Auto","manual":["{ADDRESS}"]}}"#);
            std::fs::write(dir.join("data/bluetooth/radiod.json"), policy).expect("fixture");
        },
    ) else {
        return;
    };
    h.until(LONG, |s| s.powered && !s.devices.is_empty())
        .expect("on");
    h.done(Request::Connect { address: address() });
    fake_until(&h, LONG, |f| f.connects == 1).expect("first try");
    h.done(Request::AutoConnect {
        address: address(),
        on: false,
    });
    h.change(|f| f.host_down = false);
    h.link(LONG, Link::Ready).expect("the second try connects");
}

#[test]
fn a_device_no_longer_wanted_by_itself_stays_away_when_its_link_ends() {
    let _turn = turn();
    let Some(h) = ready("manuallost", Fake::default()) else {
        return;
    };
    h.done(Request::Connect { address: address() });
    let before = h.fake().connects;
    h.done(Request::AutoConnect {
        address: address(),
        on: false,
    });
    let _ = h.control.send(Control::Drop("org.bluez.Reason.Timeout"));
    pass(Duration::from_secs(6));
    assert_eq!(h.fake().connects, before);
}

#[test]
fn a_device_used_once_does_not_replace_the_headphones_to_reconnect() {
    let _turn = turn();
    const MINE: &str = "AA:BB:CC:DD:EE:FF";
    let Some(h) = Harness::prepared("replaced", Fake::default(), "Auto", |dir| {
        std::fs::write(dir.join("data/bluetooth/preferred-audio"), MINE).expect("fixture");
        std::fs::write(
            dir.join("data/bluetooth/radiod.json"),
            format!(r#"{{"schema":1,"preference":"Auto","manual":["{ADDRESS}"]}}"#),
        )
        .expect("fixture");
    }) else {
        return;
    };
    h.until(LONG, |s| s.powered && !s.devices.is_empty())
        .expect("on");
    h.done(Request::Connect { address: address() });
    h.link(LONG, Link::Ready).expect("the TV plays");
    let kept = std::fs::read_to_string(h.dir.join("data/bluetooth/preferred-audio"));
    assert_eq!(
        kept.expect("kept"),
        MINE,
        "a device that connects only when asked became the one to reconnect"
    );
}

#[test]
fn a_change_missed_while_bluez_was_busy_is_seen_soon() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "missed",
        Fake {
            host_down: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    h.link(LONG, Link::Parked).expect("parked");
    h.change(|f| f.look_takes = Duration::from_millis(2500));
    let _ = h.control.send(Control::Arrive);
    assert!(
        h.link(Duration::from_secs(20), Link::Ready).is_some(),
        "the headphones are connected and not shown 20 s later"
    );
}

#[test]
fn many_taps_on_connect_page_once() {
    let _turn = turn();
    let Some(h) = Harness::prepared(
        "manytaps",
        Fake {
            page_waits: true,
            ..Fake::default()
        },
        "Auto",
        |dir| std::fs::remove_file(dir.join("data/bluetooth/preferred-audio")).expect("fixture"),
    ) else {
        return;
    };
    h.until(LONG, |s| s.powered && !s.devices.is_empty())
        .expect("on");
    for _ in 0..20 {
        h.done(Request::Connect { address: address() });
    }
    pass(Duration::from_secs(1));
    assert_eq!(h.fake().connects, 1, "one page at a time");
    h.change(|f| f.page_waits = false);
    h.link(LONG, Link::Ready).expect("connected");
}

#[test]
fn disconnect_while_connecting_ends_the_tries() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "stoppage",
        Fake {
            page_waits: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connects == 1).expect("paging");
    h.done(Request::Disconnect { address: address() });
    pass(Duration::from_secs(8));
    assert_eq!(h.fake().connects, 1, "no page after the owner's no");
    let quiet = h.until(Duration::from_millis(200), |s| s.failure.is_some());
    assert!(quiet.is_none(), "nothing failed: {quiet:?}");
}

#[test]
fn bluetooth_off_while_connecting_stays_off() {
    let _turn = turn();
    let Some(h) = Harness::start(
        "offpaging",
        Fake {
            page_waits: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    fake_until(&h, LONG, |f| f.connects == 1).expect("paging");
    h.done(Request::BluetoothPower {
        on: false,
        persist: true,
    });
    fake_until(&h, Duration::from_secs(10), |f| !f.powered).expect("off");
    h.change(|f| f.page_waits = false);
    pass(Duration::from_secs(5));
    let fake = h.fake();
    assert!(!fake.powered && fake.connects == 1, "{:?}", fake.powers);
    let kept = std::fs::read_to_string(h.dir.join("data/bluetooth/enabled")).expect("kept");
    assert_eq!(kept, "0\n");
}

#[test]
fn forgetting_the_headphones_in_use_is_for_good() {
    let _turn = turn();
    let Some(h) = ready(
        "forgetused",
        Fake {
            vanishes: true,
            ..Fake::default()
        },
    ) else {
        return;
    };
    let before = h.fake().connects;
    h.done(Request::Stream {
        address: address(),
        open: true,
    });
    h.done(Request::Forget { address: address() });
    h.until(Duration::from_secs(5), |s| s.devices.is_empty())
        .expect("gone");
    h.change(|f| f.hidden = false);
    let _ = h.control.send(Control::Drop("org.bluez.Reason.Remote"));
    pass(Duration::from_secs(5));
    assert_eq!(h.fake().connects, before, "no page after Forget");
    assert!(!h.dir.join("data/bluetooth/preferred-audio").exists());
}

#[test]
fn the_headphones_come_back_after_bluez_restarts() {
    let _turn = turn();
    let Some(mut h) = ready("bluezback", Fake::default()) else {
        return;
    };
    h.change(|f| {
        f.connected = false;
        f.powered = false;
    });
    h.restart_bluez();
    h.until(LONG, |s| {
        s.powered && s.devices.iter().any(|d| d.link == Link::Ready)
    })
    .expect("on and connected again without a tap");
}

// ---- codecs and streams ----------------------------------------------------------------------

/// A headset on SBC that also takes AAC.
fn two_codecs(name: &str) -> Option<Harness> {
    ready(
        name,
        Fake {
            offers_aac: true,
            ..Fake::default()
        },
    )
}

/// The owner picks AAC with nothing playing: whether the headset gets it.
fn aac_applies(h: &Harness) -> bool {
    h.change(|f| f.selects.clear());
    h.done(Request::CodecPreference {
        preference: "AAC".into(),
    });
    fake_until(h, Duration::from_secs(15), |f| f.selects == ["AAC"]).is_some()
}

#[test]
fn a_stream_nobody_heard_the_yes_for_does_not_hold_the_codec() {
    let _turn = turn();
    let Some(h) = two_codecs("lostyes") else {
        return;
    };
    h.done(Request::CodecPreference {
        preference: "SBC".into(),
    });
    pass(settle::SWITCH_QUIET + Duration::from_secs(1));
    let (client, player) = std::os::unix::net::UnixStream::pair().expect("pair");
    // The player waits one second for the answer, then plays without a lease (bluetooth.rs there).
    drop(player);
    h.handle.send(
        Request::Stream {
            address: address(),
            open: true,
        },
        crate::server::Client::for_tests(client),
    );
    assert!(
        aac_applies(&h),
        "the codec choice waits for a stream that never opened"
    );
}

#[test]
fn the_stream_of_a_player_that_crashed_does_not_hold_the_codec() {
    let _turn = turn();
    let Some(h) = two_codecs("crashed") else {
        return;
    };
    h.change(|f| f.running = true);
    let stream = Request::Stream {
        address: address(),
        open: true,
    };
    h.done(stream);
    let _ = h.control.send(Control::Changed);
    h.until(LONG, |s| s.pcms.iter().any(|p| p.running == Some(true)))
        .expect("playing");
    // The player's connection is lost and the music goes on: the stream is still in use.
    h.handle.gone(1, true);
    h.change(|f| f.selects.clear());
    h.done(Request::CodecPreference {
        preference: "AAC".into(),
    });
    pass(Duration::from_secs(5));
    assert!(h.fake().selects.is_empty(), "not under a playing stream");
    // It crashed: BlueALSA's stream stops with it.
    h.change(|f| f.running = false);
    let _ = h.control.send(Control::Changed);
    fake_until(&h, LONG, |f| f.selects == ["AAC"]).expect("the choice waits for a dead player");
}

#[test]
fn a_codec_choice_waits_for_the_stream_to_close_and_then_applies() {
    let _turn = turn();
    let Some(h) = two_codecs("deferred") else {
        return;
    };
    h.done(Request::CodecPreference {
        preference: "SBC".into(),
    });
    pass(settle::SWITCH_QUIET + Duration::from_secs(1));
    h.change(|f| f.selects.clear());
    let stream = |open| Request::Stream {
        address: address(),
        open,
    };
    h.done(stream(true));
    h.done(Request::CodecPreference {
        preference: "AAC".into(),
    });
    pass(Duration::from_secs(3));
    assert!(h.fake().selects.is_empty(), "not under a playing stream");
    // Closing more often than opening counts once.
    h.done(stream(false));
    h.done(stream(false));
    fake_until(&h, Duration::from_secs(10), |f| f.selects == ["AAC"]).expect("applied at the stop");
}

#[test]
fn requests_for_devices_nobody_knows_are_refused_and_change_nothing() {
    let _turn = turn();
    let Some(h) = ready("unknown", Fake::default()) else {
        return;
    };
    let before = h.fake();
    for address in ["", "nonsense", "12:34:56:78:90:ab", "FF:FF:FF:FF:FF:FF"] {
        let address = || address.to_owned();
        for request in [
            Request::Pair { address: address() },
            Request::Connect { address: address() },
            Request::Forget { address: address() },
            Request::Volume {
                address: address(),
                volume: 255,
            },
        ] {
            let answer = h.ask(request.clone());
            assert!(answer.contains("\"ok\":false"), "{request:?}: {answer}");
        }
    }
    let answer = h.ask(Request::CodecPreference {
        preference: "Opus\n".into(),
    });
    assert!(answer.contains("unknown_codec_preference"), "{answer}");
    let after = h.fake();
    assert!(after.connected);
    assert_eq!(
        (after.connects, after.pairs, after.removes),
        (before.connects, before.pairs, before.removes)
    );
}

/// Made-up addresses, none of them the headset's.
fn made_up(n: usize) -> String {
    format!("FE:00:00:00:00:{n:02X}")
}

#[test]
fn an_address_that_is_none_is_refused() {
    let _turn = turn();
    let Some(h) = ready("noaddress", Fake::default()) else {
        return;
    };
    for bad in [
        "",
        "nonsense",
        "12:34:56:78:90",
        "12-34-56-78-90-AB",
        "12:34:56:78:90:AG",
        "12:34:56:78:90:AB\n",
    ] {
        let address = || bad.to_owned();
        let auto = |on| Request::AutoConnect {
            address: address(),
            on,
        };
        let stream = |open| Request::Stream {
            address: address(),
            open,
        };
        let disconnect = Request::Disconnect { address: address() };
        for request in [
            auto(false),
            auto(true),
            stream(true),
            stream(false),
            disconnect,
        ] {
            let answer = h.ask(request.clone());
            assert!(answer.contains("address_invalid"), "{request:?}: {answer}");
        }
    }
    // A device nobody knows is one all the same.
    h.done(Request::Disconnect {
        address: made_up(1),
    });
    assert!(h.fake().connected);
}

#[test]
fn the_65th_address_is_too_many() {
    let _turn = turn();
    let Some(h) = ready("crowded", Fake::default()) else {
        return;
    };
    let stream = |n, open| Request::Stream {
        address: made_up(n),
        open,
    };
    let manual = |n, on: bool| Request::AutoConnect {
        address: made_up(n),
        on: !on,
    };
    let requests: [&dyn Fn(usize, bool) -> Request; 2] = [&stream, &manual];
    for request in requests {
        for n in 0..64 {
            h.done(request(n, true));
        }
        let answer = h.ask(request(64, true));
        assert!(answer.contains("too_many"), "{answer}");
        // One that is in the list stays usable, and one that leaves makes room.
        h.done(request(5, true));
        h.done(request(7, false));
        h.done(request(64, true));
        assert!(h.ask(request(7, true)).contains("too_many"));
    }
    let kept = Desired::load(&Root::new(&h.dir)).policy.manual;
    assert_eq!(kept.len(), 64);
    assert!(kept.contains(&made_up(64)) && !kept.contains(&made_up(7)));
}

#[test]
fn disconnect_of_unknown_devices_is_limited() {
    let _turn = turn();
    let Some(h) = ready("unknownends", Fake::default()) else {
        return;
    };
    let disconnect = |address: String| Request::Disconnect { address };
    for n in 0..64 {
        h.done(disconnect(made_up(n)));
    }
    let answer = h.ask(disconnect(made_up(64)));
    assert!(answer.contains("too_many"), "{answer}");
    // One held already is no new one, and a known device can always be disconnected.
    h.done(disconnect(made_up(5)));
    assert!(h.fake().connected);
    h.done(disconnect(address()));
    fake_until(&h, LONG, |f| !f.connected).expect("disconnected");
    assert!(h.ask(disconnect(made_up(64))).contains("too_many"));
}

#[test]
fn a_sleep_under_way_does_not_hold_up_the_next_line_of_its_client() {
    let _turn = turn();
    let Some(h) = ready("sleeping", Fake::default()) else {
        return;
    };
    // BlueZ hangs: the adapter is not seen to go down.
    h.change(|f| f.deaf = true);
    let (ours, mut helper) = std::os::unix::net::UnixStream::pair().expect("pair");
    let (asking, taken) = crate::server::Client::for_tests(ours).asking();
    let quiesce = Request::Quiesce {
        radio: Radio::Bluetooth,
    };
    h.handle.send(quiesce, asking);
    assert_eq!(
        taken.recv_timeout(Duration::from_secs(10)),
        Err(mpsc::RecvTimeoutError::Disconnected)
    );
    helper.set_nonblocking(true).expect("nonblocking");
    let early = std::io::Read::read(&mut helper, &mut [0u8; 64]);
    assert!(early.is_err(), "answered only when it is done");
}
