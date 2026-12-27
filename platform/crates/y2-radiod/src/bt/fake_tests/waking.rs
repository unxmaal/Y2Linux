//! When the controller wakes: a deadline that comes due while a pass runs has its turn in the next
//! one, and one that cannot be acted on does not keep it awake.
use super::hostile::turn;
use super::*;
use std::sync::atomic::AtomicU64;

/// The passes of the controller's loop.
static PASSES: AtomicU64 = AtomicU64::new(0);
/// The deadline of the controller to be late for, once there is one.
type Late = fn(&Controller) -> Option<Instant>;
static LATE: Mutex<Option<Late>> = Mutex::new(None);

impl Controller {
    /// The end of a pass, before the wait: where a busy host may take the processor away.
    pub(in crate::bt) fn pass_ends(&self) {
        PASSES.fetch_add(1, Ordering::Relaxed);
        if self.dirty || self.in_flight(|_| true) {
            return;
        }
        let mut late = LATE.lock().expect("late");
        let due = late.and_then(|late| late(self));
        if let Some(due) = due.filter(|due| *due > pace::now()) {
            *late = None;
            pass(due.saturating_duration_since(pace::now()) + Duration::from_millis(25));
        }
    }
}

fn late_for(late: Late) {
    *LATE.lock().expect("late") = Some(late);
}

fn was_late() -> bool {
    LATE.lock().expect("late").take().is_none()
}

/// Headphones that connect by themselves, and a BlueALSA that takes 300 ms to list their codecs:
/// longer than the time until the list is asked for again.
#[test]
fn a_slow_codec_list_does_not_hold_the_headphones_up() {
    let _turn = turn();
    let fake = Fake {
        host_down: true,
        late_codecs: 2,
        codecs_take: Duration::from_millis(300),
        ..Fake::default()
    };
    let Some(h) = Harness::start("slowlist", fake) else {
        return;
    };
    h.link(LONG, Link::Parked).expect("parked");
    let _ = h.control.send(Control::Arrive);
    let back = h.link(Duration::from_secs(10), Link::Ready);
    let codec = back.expect("ready soon").codec.expect("codec decision");
    assert!(codec.eligibility["SBC"].mutually_usable, "{codec:?}");
}

/// The connect that follows a car's own pairing is due in the pass that sets it. This fake does not
/// announce Trusted; BlueZ does, and its signal hid the missed wake-up.
#[test]
fn a_car_that_paired_is_connected_at_once() {
    let _turn = turn();
    let fake = Fake {
        stranger: true,
        ..Fake::default()
    };
    let Some(h) = Harness::start("carsoon", fake) else {
        return;
    };
    h.until(LONG, |s| s.powered).expect("powered");
    fake_until(&h, Duration::from_secs(5), |f| f.agent.is_some()).expect("agent registered");
    // The search is over, so that no other deadline wakes the controller in time.
    let answer = h.ask(Request::Scan { on: true });
    assert!(answer.contains("\"ok\":true"), "{answer}");
    fake_until(&h, LONG, |f| f.discoveries == [true, false]).expect("searched");
    let _ = h.control.send(Control::Pair);
    h.until(Duration::from_secs(5), |s| s.pairing.is_some())
        .expect("the car's number is asked");
    let answer = h.ask(Request::Confirm { accept: true });
    assert!(answer.contains("\"ok\":true"), "{answer}");
    pass(Duration::from_secs(1));
    let _ = h.control.send(Control::Bond);
    fake_until(&h, Duration::from_secs(5), |f| f.trusted).expect("trusted");
    let connected = fake_until(&h, Duration::from_secs(5), |f| f.connects == 1);
    assert!(connected.is_some(), "the car waits for its connect");
}

#[test]
fn a_try_that_comes_due_at_the_end_of_a_pass_is_made() {
    let _turn = turn();
    late_for(|c| {
        let episodes = c.records.values().filter_map(|r| r.episode.as_ref());
        episodes.filter(|e| e.attempts == 1).map(|e| e.next).next()
    });
    let fake = Fake {
        in_progress_first: true,
        ..Fake::default()
    };
    let Some(h) = Harness::start("latetry", fake) else {
        return;
    };
    let ready = h.link(Duration::from_secs(25), Link::Ready);
    assert!(was_late());
    assert!(ready.is_some(), "the second try was not made");
}

#[test]
fn a_codec_change_that_comes_due_at_the_end_of_a_pass_is_made() {
    let _turn = turn();
    late_for(|c| c.codec.runs.values().find_map(|run| run.wait));
    let fake = Fake {
        offers_aac: true,
        negotiates: "AAC".into(),
        ..Fake::default()
    };
    let Some(h) = Harness::choosing("latecodec", fake, "SBC") else {
        return;
    };
    let ready = h.link(Duration::from_secs(15), Link::Ready);
    assert!(was_late());
    assert!(ready.is_some(), "the codec was not changed");
    assert_eq!(h.fake().selects, ["SBC"]);
}

/// A controller that does not run, with nothing to do for a minute.
fn still(name: &str) -> (Controller, std::path::PathBuf) {
    let dir = std::env::temp_dir().join(format!("y2-radiod-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("root");
    let root = Root::new(&dir);
    let (events, _) = mpsc::channel();
    let (_, orders) = mpsc::channel();
    let wake = Wake::new().expect("wake");
    let journal = Journal::new(&root);
    let desired = Desired::load(&root);
    let mut controller = Controller::new(&root, journal, events, orders, wake, desired);
    controller.dirty = false;
    (controller, dir)
}

/// The three kinds a pass leaves in the past: a power retry while the power is right, an episode
/// while the adapter is off, the next try while a page runs.
#[test]
fn a_deadline_that_cannot_be_acted_on_costs_one_pass() {
    type Set = fn(&mut Controller, Instant);
    let kinds: [(&str, Set); 3] = [
        ("power", |c, at| c.power.next = at),
        ("episode", |c, at| {
            c.record(ADDRESS).episode = links::Episode::start(links::Trigger::User, at);
        }),
        ("page", |c, at| {
            c.record(ADDRESS).episode = links::Episode::start(links::Trigger::User, at);
            c.record(ADDRESS).connecting = Some(at);
        }),
    ];
    for (name, set) in kinds {
        let (mut controller, dir) = still(name);
        let started = pace::now();
        let due = started + Duration::from_millis(1);
        set(&mut controller, due);
        assert_eq!(controller.next_deadline(started), due, "{name}: missed");
        let next = controller.next_deadline(due) - due;
        assert!(next > Duration::from_secs(10), "{name}: again in {next:?}");
        let _ = std::fs::remove_dir_all(dir);
    }
}

#[test]
fn a_deadline_that_has_passed_does_not_hide_a_later_one() {
    let (mut controller, dir) = still("hidden");
    let now = pace::now();
    let run = |wait, retry_at| settle::Run {
        generation: 1,
        preference: "Auto".into(),
        eligibility: BTreeMap::new(),
        candidates: Vec::new(),
        at_44k: BTreeSet::new(),
        tried: Vec::new(),
        state: "Deferred",
        reason: None,
        started: now,
        retry_at,
        wait,
    };
    let later = now + Duration::from_secs(5);
    let runs = &mut controller.codec.runs;
    runs.insert("a".into(), run(Some(now), None));
    runs.insert("b".into(), run(None, Some(later)));
    assert_eq!(controller.next_deadline(now), later);
    controller.codec.runs.clear();
    controller.supervise.starts_at(now, later);
    assert_eq!(controller.next_deadline(now), later);
    let _ = std::fs::remove_dir_all(dir);
}

/// The passes in 50 s.
fn passes() -> u64 {
    pass(Duration::from_secs(5));
    let before = PASSES.load(Ordering::Relaxed);
    pass(Duration::from_secs(50));
    PASSES.load(Ordering::Relaxed) - before
}

/// At most the look once a minute and one deadline that comes due.
#[test]
fn a_quiet_controller_sleeps() {
    let _turn = turn();
    let Some(h) = Harness::start("quiet", Fake::default()) else {
        return;
    };
    h.link(LONG, Link::Ready).expect("ready");
    let connected = passes();
    drop(h);
    let fake = Fake {
        page_waits: true,
        ..Fake::default()
    };
    let h = Harness::start("quietpage", fake).expect("harness");
    h.link(LONG, Link::Connecting).expect("connecting");
    pass(Duration::from_secs(1));
    let before = PASSES.load(Ordering::Relaxed);
    pass(Duration::from_secs(25));
    let paging = PASSES.load(Ordering::Relaxed) - before;
    drop(h);
    let fake = Fake {
        host_down: true,
        ..Fake::default()
    };
    let h = Harness::start("quietoff", fake).expect("harness");
    fake_until(&h, LONG, |f| f.connects == 1).expect("a try");
    let answer = h.ask(Request::Quiesce {
        radio: Radio::Bluetooth,
    });
    assert!(answer.contains("\"ok\":true"), "{answer}");
    let asleep = passes();
    let all = [connected, paging, asleep];
    assert!(all.iter().all(|n| *n <= 3), "{all:?} passes");
}
