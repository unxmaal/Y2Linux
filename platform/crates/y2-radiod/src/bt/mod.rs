//! The Bluetooth controller: one thread that alone powers the adapter, connects, pairs, picks
//! codecs, keeps BlueZ and BlueALSA running and recovers when something sticks. It waits on the
//! bus, its order pipe and the daemons' pidfds; every pass reads what changed, carries out the
//! owner's wishes one step at a time (every long call is asynchronous, with its own deadline) and
//! publishes its state when it changed.
// SPDX-License-Identifier: GPL-2.0-only
mod agent;
mod answers;
mod bus;
mod codec;
mod flush;
mod ladder;
mod links;
mod pace;
mod publish;
mod reconcile;
mod requests;
mod settle;
mod strengths;
mod supervise;
mod world;

#[cfg(test)]
mod fake_tests;

use crate::{
    arbiter::Event,
    desired::Desired,
    journal::Journal,
    server::Client,
    wake::{Wake, Waker},
};
use std::{
    collections::{BTreeMap, BTreeSet},
    io,
    sync::mpsc::{channel, Receiver, Sender},
    thread,
    time::{Duration, Instant},
};
use y2p_contract::radiod::{Bluetooth, Ended, Failure, Request, Scan};
use y2p_core::Root;

/// An order for the controller: a client's request and where to answer.
pub enum Order {
    Request(Request, Client),
    /// A subscriber's connection ended; whether it was the last one.
    Gone {
        client: u64,
        last: bool,
    },
}

/// How the arbiter reaches the controller.
pub struct Handle {
    orders: Option<Sender<Order>>,
    waker: Waker,
}

impl Handle {
    pub fn send(&self, request: Request, client: Client) {
        self.order(Order::Request(request, client));
    }

    pub fn gone(&self, client: u64, last: bool) {
        self.order(Order::Gone { client, last });
    }

    fn order(&self, order: Order) {
        let sent = self
            .orders
            .as_ref()
            .is_some_and(|orders| orders.send(order).is_ok());
        if sent {
            self.waker.wake();
        }
    }
}

#[cfg(test)]
impl Handle {
    /// A handle without a controller, and what it was told.
    pub fn for_tests() -> io::Result<(Handle, Receiver<Order>)> {
        let (orders, told) = channel();
        let waker = Wake::new()?.waker();
        let orders = Some(orders);
        Ok((Handle { orders, waker }, told))
    }
}

/// Without a handle the controller ends: its order queue closes and it is woken to see that.
impl Drop for Handle {
    fn drop(&mut self) {
        self.orders = None;
        self.waker.wake();
    }
}

/// Start the controller with the owner's wishes as the daemon read them.
pub fn spawn(
    root: &Root,
    journal: Journal,
    events: Sender<Event>,
    desired: Desired,
) -> io::Result<Handle> {
    let (orders, received) = channel();
    let wake = Wake::new()?;
    let waker = wake.waker();
    let controller = Controller::new(root, journal, events, received, wake, desired);
    thread::Builder::new()
        .name("radiod-bluetooth".into())
        .spawn(move || controller.run())?;
    Ok(Handle {
        orders: Some(orders),
        waker,
    })
}

/// Where a sleep is.
#[derive(Default)]
enum Sleep {
    #[default]
    Awake,
    /// Taking Bluetooth down; answer these when it is.
    Going {
        clients: Vec<Client>,
        until: Instant,
    },
    Down,
}

/// What the controller knows about one device beyond what BlueZ shows.
#[derive(Default)]
struct Record {
    episode: Option<links::Episode>,
    /// A connect call in flight (or BlueZ said it already connects): since when.
    connecting: Option<Instant>,
    /// BlueZ answered InProgress: it connects on its own; give it [`links::STUCK`].
    in_progress: bool,
    /// Every try failed: wait for something new.
    parked: bool,
    ended: Option<Ended>,
    /// Connected since.
    connected_since: Option<Instant>,
    /// Connected but not set up (no resolved services and no BlueALSA PCM) since: a set-up that
    /// does not finish is cancelled. Counted from when the set-up went missing, not from the
    /// connect: a codec change briefly removes the PCM of a headset that connected by itself
    /// (never resolved), and counting from the connect cancelled it at once (owner's AirPods,
    /// 2026-11-04 10:49:30).
    unset_since: Option<Instant>,
    /// Connected and resolved, but no BlueALSA PCM yet: since when, and whether the A2DP profile
    /// was asked for once already.
    pcm_missing_since: Option<Instant>,
    profile_asked: bool,
    /// Cancels in this episode (a second one escalates).
    cancels: u32,
    /// Links in a row that dropped right after coming up (`links::QUICK_DROPS` park the headset).
    quick_drops: u32,
    /// The headphones refused an absolute volume: their volume is not published (Y2Reborn #244).
    no_absolute_volume: bool,
}

struct Power {
    in_flight: bool,
    failures: u32,
    next: Instant,
    /// A recovery switches the adapter off and on: the off half is done when this is set.
    cycle: Option<Instant>,
}

struct Discovery {
    until: Instant,
    seen: BTreeSet<String>,
    /// StartDiscovery was sent (once the adapter is on).
    started: bool,
    /// Whose connection asked for it.
    client: u64,
}

pub struct Controller {
    root: Root,
    journal: Journal,
    events: Sender<Event>,
    orders: Receiver<Order>,
    wake: Wake,
    desired: Desired,
    bus: Option<bus::Bus>,
    bus_retry: Instant,
    world: world::World,
    generations: world::Generations,
    dirty: bool,
    observed_at: Instant,
    observe_misses: u32,
    /// Since when BlueZ does not answer.
    bluez_silent: Option<Instant>,
    /// Since when BlueALSA does not answer.
    streams_unseen: Option<Instant>,
    /// BlueZ or BlueALSA did not answer the last look: the next one then.
    look_again: Option<Instant>,
    /// Whose request is being carried out.
    client: u64,
    records: BTreeMap<String, Record>,
    /// The headset the owner asked for by a tap this run (else the preferred one).
    asked: Option<String>,
    /// Disconnected by the owner: no automatic connect until asked again.
    held: BTreeSet<String>,
    /// BlueZ's disconnect reasons by device path, until the observation sees the link gone.
    reasons: BTreeMap<String, Ended>,
    /// The device whose audio stream the player holds open.
    /// The owner's codec settings changed: BlueALSA starts again once no stream is open.
    reload_codecs: bool,
    /// Streams the player holds open, per device (a probe and a sink may overlap).
    streams: BTreeMap<String, u32>,
    /// Streams whose player's connection ended: over once BlueALSA shows them stopped.
    orphans: BTreeSet<String>,
    sleep: Sleep,
    /// Set when a sleep begins: whether no headset was connected then. The adapter's next power-on
    /// (the wake) looks for the headset once instead of three times (`links::Trigger::Wake`).
    asleep_alone: Option<bool>,
    power: Power,
    discovery: Option<Discovery>,
    /// A search of ours may run in the radio, and when to ask BlueZ (again) to end an unwanted one.
    searched: bool,
    late_stop: requests::LateStop,
    strengths: Option<strengths::Strengths>,
    /// BlueZ has a filter of ours for searches.
    filtered: bool,
    search_end: Instant,
    /// Pair asked for headphones still paired: their old pairing was removed, and they are paired
    /// again once they show up unpaired, by this deadline (Y2Reborn #292).
    repair: Option<(String, Instant)>,
    scan: Scan,
    pairing: agent::Agent,
    codec: settle::Codecs,
    flush: flush::Flush,
    ladder: ladder::Ladder,
    supervise: supervise::Supervise,
    failure: Option<Failure>,
    published: Option<Bluetooth>,
    sequence: u64,
}

impl Controller {
    fn new(
        root: &Root,
        journal: Journal,
        events: Sender<Event>,
        orders: Receiver<Order>,
        wake: Wake,
        desired: Desired,
    ) -> Controller {
        let now = pace::now();
        let seed = y2p_core::clock::boottime_ns() / 1000;
        Controller {
            root: root.clone(),
            supervise: supervise::Supervise::new(root, journal.clone()),
            journal,
            events,
            orders,
            wake,
            desired,
            bus: None,
            bus_retry: now,
            world: world::World::default(),
            generations: world::Generations::new(seed),
            dirty: true,
            observed_at: now,
            observe_misses: 0,
            bluez_silent: None,
            streams_unseen: None,
            look_again: None,
            client: 0,
            records: BTreeMap::new(),
            asked: None,
            held: BTreeSet::new(),
            reasons: BTreeMap::new(),
            streams: BTreeMap::new(),
            orphans: BTreeSet::new(),
            reload_codecs: false,
            sleep: Sleep::Awake,
            asleep_alone: None,
            power: Power {
                in_flight: false,
                failures: 0,
                next: now,
                cycle: None,
            },
            discovery: None,
            searched: false,
            late_stop: requests::LateStop::default(),
            strengths: None,
            filtered: false,
            search_end: now,
            repair: None,
            scan: Scan::Idle,
            pairing: agent::Agent::default(),
            codec: settle::Codecs::default(),
            flush: flush::Flush::default(),
            ladder: ladder::Ladder::default(),
            failure: None,
            published: None,
            sequence: 0,
        }
    }

    fn run(mut self) {
        self.journal.event(
            "bluetooth_start",
            serde_json::json!({"wanted": self.desired.bluetooth}),
        );
        // The first look sees the adapter come on: a power-on for the preferred headset.
        loop {
            // Before anything is acted on: what comes due from here on gets another pass.
            let now = pace::now();
            self.supervise.check(now);
            self.connect_bus(now);
            self.drain_bus();
            if !self.drain_orders() {
                return;
            }
            self.observe(now);
            self.expire(pace::now());
            self.reconcile(pace::now());
            self.publish();
            #[cfg(test)]
            self.pass_ends();
            self.wait(now);
        }
    }

    /// Carry out every waiting order; false when the arbiter is gone.
    fn drain_orders(&mut self) -> bool {
        loop {
            match self.orders.try_recv() {
                Ok(Order::Request(request, client)) => self.request(request, client),
                Ok(Order::Gone { client, last }) => self.client_gone(client, last),
                Err(std::sync::mpsc::TryRecvError::Empty) => return true,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => return false,
            }
        }
    }

    /// Wait for the bus, an order, a daemon's exit or the next deadline of a pass begun at `started`.
    fn wait(&mut self, started: Instant) {
        self.gather();
        // A synchronous call this pass (an observation, a property) may have queued messages that
        // the bus descriptor no longer announces: handle them before sleeping.
        if self.drain_bus() > 0 || self.dirty {
            return;
        }
        let until = self.next_deadline(started);
        let mut fds = vec![libc::pollfd {
            fd: self.wake.fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        if let Some(bus) = &self.bus {
            fds.push(bus.pollfd());
        }
        fds.extend(self.supervise.pollfds());
        let left = pace::real(until.saturating_duration_since(pace::now()));
        let _ = y2p_core::sys::poll(&mut fds, left, y2p_core::sys::Rounding::Up);
        self.wake.drain();
        if fds.iter().skip(1).any(|fd| fd.revents != 0) {
            // The bus or a pidfd: the next pass looks.
            self.supervise.note_ready(&fds);
        }
    }

    /// The earliest time something is due (at most a minute: the observation backstop), for a pass
    /// begun at `started`.
    fn next_deadline(&self, started: Instant) -> Instant {
        let mut until = started + Duration::from_secs(60);
        if self.dirty {
            return started;
        }
        // Only what was not due yet when the pass began: that has had its turn, and a past time that
        // could not be acted on (a power retry time while the power is right, an episode while the
        // adapter is off, a try while its page runs) must not turn the wait into a spin. What came
        // due since may have been missed: it is past now and ends the wait at once.
        let mut consider = |at: Option<Instant>| {
            if let Some(at) = at.filter(|at| *at > started) {
                until = until.min(at);
            }
        };
        consider(self.bus.as_ref().and_then(|bus| bus.next_deadline(started)));
        if self.bus.is_none() {
            consider(Some(self.bus_retry));
        }
        consider(Some(self.observed_at + Duration::from_secs(60)));
        consider(self.look_again);
        consider(
            self.bluez_silent
                .map(|at| at + reconcile::SILENT_UNDER_MUSIC),
        );
        for record in self.records.values() {
            consider(record.episode.as_ref().map(|e| e.next));
            consider(record.connecting.map(|at| at + links::STUCK));
            consider(record.unset_since.map(|at| at + links::HALF_CONNECTED));
            consider(record.pcm_missing_since.map(|at| at + settle::PCM_WAIT));
        }
        consider(self.discovery.as_ref().map(|d| d.until));
        consider(self.strengths.as_ref().and_then(|s| s.deadline()));
        consider(self.unwanted_search().then_some(self.search_end));
        consider(self.repair.as_ref().map(|(_, until)| *until));
        consider(self.pairing.deadline(started));
        consider((!self.power.in_flight).then_some(self.power.next));
        consider(self.power.cycle.map(|at| at + Duration::from_secs(2)));
        if let Sleep::Going { until: at, .. } = &self.sleep {
            consider(Some(*at));
        }
        consider(self.supervise.next(started));
        consider(self.codec.next(started));
        until
    }

    /// The headset to keep connected: the one the owner tapped, else the preferred one when it
    /// connects on its own.
    fn target(&self) -> Option<String> {
        if let Some(asked) = &self.asked {
            return Some(asked.clone());
        }
        let preferred = self.desired.preferred.clone()?;
        (self.desired.auto_connect(&preferred) && !self.held.contains(&preferred))
            .then_some(preferred)
    }

    /// Start an episode for the headset to keep connected.
    fn trigger_preferred(&mut self, trigger: links::Trigger) {
        let Some(target) = self.target() else {
            return;
        };
        self.trigger(&target, trigger);
    }

    fn trigger(&mut self, address: &str, trigger: links::Trigger) {
        let now = pace::now();
        let record = self.records.entry(address.to_owned()).or_default();
        record.parked = false;
        record.cancels = 0;
        // Something new (Bluetooth on, a wake, the owner's tap): the headset gets its tries again.
        if !matches!(trigger, links::Trigger::Lost(_)) {
            record.quick_drops = 0;
        }
        record.episode = links::Episode::start(trigger, now);
        self.journal.event(
            "reconnect_episode",
            serde_json::json!({
                "trigger": format!("{trigger:?}"), "started": record.episode.is_some()
            }),
        );
    }

    /// Something went wrong that the owner should see (each one once: it carries the next
    /// sequence).
    fn fail(&mut self, reason: &str, message: &str, address: Option<&str>) {
        self.journal.event(
            "failure",
            serde_json::json!({"reason": reason, "message": message}),
        );
        self.failure = Some(Failure {
            reason: reason.into(),
            message: message.into(),
            address: address.map(str::to_owned),
            sequence: self.sequence + 1,
        });
    }
}
