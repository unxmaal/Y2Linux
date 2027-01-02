//! The daemon's main thread: hands Bluetooth requests to the controller and keeps what both radios
//! share — Wi-Fi's power, the wake order (a headset that was connected before the sleep comes back
//! before Wi-Fi starts, so they do not fight over the one antenna), the codec ceiling while Wi-Fi
//! is on, and the published state (subscribers and `/run/y2/radiod-state.json`).
// SPDX-License-Identifier: GPL-2.0-only
use crate::{bt, desired::Desired, journal::Journal, rate, server, server::Client, wifi};
use std::{
    sync::mpsc::{channel, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};
use y2p_contract::radiod::{
    Bluetooth, Link, Message, Pcm, Radio, Reply, Request, Service, State, WifiPower, SCHEMA,
};
use y2p_core::{record, Root};

pub enum Event {
    Request(Request, Client),
    /// A connection ended, and the place it had among the player's.
    Gone(u64, Option<server::Place>),
    Bluetooth(Box<Bluetooth>),
}

/// How long Wi-Fi waits at a wake for the headset that was connected before the sleep.
const WAKE_HOLD: Duration = Duration::from_secs(12);
/// How long the music must have ended before Wi-Fi comes back: longer than a gap between two songs.
const QUIET_AFTER: Duration = Duration::from_secs(30);
const CEILING: &str = "/run/y2/bt-codec-ceiling";
const STATE: &str = "/run/y2/radiod-state.json";

struct Arbiter {
    root: Root,
    journal: Journal,
    bt: bt::Handle,
    desired_wifi: bool,
    bluetooth: Bluetooth,
    wifi: WifiPower,
    /// Wi-Fi waits for these headsets at a wake, until then.
    hold: Option<(Vec<String>, Instant)>,
    /// The connected headsets when the sleep began.
    asleep_with: Vec<String>,
    subscribers: Vec<Client>,
    sequence: u64,
    /// A Bluetooth stream played at the last look (Wi-Fi's power save follows it).
    streaming: bool,
    /// Wi-Fi found no saved network during Bluetooth music and is off until the music has ended.
    quiet: Option<Quiet>,
    /// The playing stream's encoder rate goes to the report rows.
    rate: rate::Watch,
}

/// Until when Wi-Fi stays off for the music; `None` while it plays.
struct Quiet {
    until: Option<Instant>,
}

/// `y2-radiod`: exit status 1 when another instance runs or the socket cannot be made.
pub fn serve(root: &Root) -> i32 {
    let runtime = root.path("/run/y2");
    if record::private_directory(&runtime).is_err() {
        return 1;
    }
    let Ok(Some(_lock)) = y2p_core::lock::try_exclusive(&runtime.join("radiod.lock")) else {
        eprintln!("y2-radiod: already running");
        return 1;
    };
    let journal = Journal::new(root);
    let desired = Desired::load(root);
    let (events, received) = channel();
    let desired_wifi = desired.wifi;
    let Ok(bt) = bt::spawn(root, journal.clone(), events.clone(), desired) else {
        return 1;
    };
    if crate::server::spawn(root, crate::SOCKET, events).is_err() {
        return 1;
    }
    let mut arbiter = Arbiter {
        root: root.clone(),
        journal,
        bt,
        desired_wifi,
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
    arbiter.start();
    arbiter.run(received);
    0
}

impl Arbiter {
    fn start(&mut self) {
        self.wifi.wanted = self.desired_wifi;
        self.apply_wifi(self.desired_wifi);
        self.journal.event(
            "radiod_start",
            serde_json::json!({"wifi": self.desired_wifi}),
        );
        self.publish();
    }

    fn run(&mut self, events: Receiver<Event>) {
        loop {
            // Nothing to wake for but events, and the end of what holds Wi-Fi off.
            let received = match self.next_wake() {
                Some(at) => events.recv_timeout(at.saturating_duration_since(Instant::now())),
                None => events.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match received {
                Ok(event) => self.event(event),
                Err(RecvTimeoutError::Timeout) => {}
                Err(RecvTimeoutError::Disconnected) => return,
            }
            self.release_hold(Instant::now());
            self.release_quiet(Instant::now());
        }
    }

    fn next_wake(&self) -> Option<Instant> {
        let hold = self.hold.as_ref().map(|(_, at)| *at);
        let quiet = self.quiet.as_ref().and_then(|quiet| quiet.until);
        hold.into_iter().chain(quiet).min()
    }

    fn event(&mut self, event: Event) {
        match event {
            Event::Request(request, client) => self.request(request, client),
            Event::Gone(id, place) => {
                let before = self.subscribers.len();
                self.subscribers.retain(|c| c.id != id);
                if self.subscribers.len() < before {
                    self.bt.gone(id, self.subscribers.is_empty());
                }
                drop(place);
            }
            Event::Bluetooth(state) => {
                self.bluetooth = *state;
                self.publish();
                self.follow_streaming();
            }
        }
    }

    fn request(&mut self, request: Request, mut client: Client) {
        // The sleep helper's and `y2-radio`'s.
        let kept = matches!(
            request,
            Request::Quiesce { .. }
                | Request::Restore { .. }
                | Request::RestartBluetooth
                | Request::ReloadCodecs
        );
        if kept && client.uid == server::PLAYER {
            client.reply(Reply::refused("not_allowed"));
            return;
        }
        match request {
            Request::Subscribe => {
                client.send(&Message::State(Box::new(self.state())));
                client.taken();
                if !self.subscribers.iter().any(|c| c.id == client.id) {
                    self.subscribers.push(client);
                }
            }
            Request::State => {
                client.send(&Message::State(Box::new(self.state())));
            }
            Request::WifiPower { on, persist } => {
                self.wifi.wanted = on;
                if persist {
                    self.desired_wifi = on;
                    let mut desired = Desired::load(&self.root);
                    desired.wifi = on;
                    desired.save_wifi(&self.root);
                }
                self.hold = None;
                self.apply_wifi(on);
                client.reply(Reply::done());
            }
            // The platform's restart for a saved network it cannot find. The player's own is a Join.
            Request::WifiRestart if self.streaming && client.uid != server::PLAYER => {
                self.apply_wifi(false);
                self.quiet = Some(Quiet { until: None });
                self.wifi.held = true;
                self.journal
                    .event("wifi_quiet_for_music", serde_json::json!({}));
                self.publish();
                client.reply(Reply::done());
            }
            Request::WifiRestart => {
                self.quiet = None;
                let gone = wifi::restart(&self.root);
                self.journal
                    .event("wifi_restart", serde_json::json!({"gone": gone}));
                self.refresh_wifi();
                client.reply(Reply::done());
            }
            Request::Quiesce { radio: Radio::Wifi } => {
                self.hold = None;
                self.apply_wifi(false);
                client.reply(Reply::done());
            }
            Request::Restore { radio: Radio::Wifi } => {
                self.restore_wifi();
                client.reply(Reply::done());
            }
            Request::Quiesce {
                radio: Radio::Bluetooth,
            } => {
                self.asleep_with = self
                    .bluetooth
                    .devices
                    .iter()
                    .filter(|d| d.connected && d.audio)
                    .map(|d| d.address.clone())
                    .collect();
                self.bt.send(request, client);
            }
            other => self.bt.send(other, client),
        }
    }

    /// At a wake: Wi-Fi on now, or once the headsets that were connected before the sleep are back
    /// (at most [`WAKE_HOLD`]).
    fn restore_wifi(&mut self) {
        if !self.wifi.wanted {
            return;
        }
        let headsets = std::mem::take(&mut self.asleep_with);
        if headsets.is_empty() || !self.bluetooth.wanted {
            return self.apply_wifi(true);
        }
        self.hold = Some((headsets, Instant::now() + WAKE_HOLD));
        self.wifi.held = true;
        self.journal.event("wifi_held", serde_json::json!({}));
        self.publish();
    }

    fn release_hold(&mut self, now: Instant) {
        let Some((headsets, until)) = &self.hold else {
            return;
        };
        let devices = &self.bluetooth.devices;
        let ready = |address: &String| {
            let mut all = devices.iter();
            all.any(|d| &d.address == address && d.link == Link::Ready)
        };
        let back = headsets.iter().all(ready);
        let gone = !self.bluetooth.wanted || self.bluetooth.service == Service::Failed;
        if back || gone || now >= *until {
            self.journal.event(
                "wifi_released",
                serde_json::json!({"headset_back": back, "waited_out": now >= *until}),
            );
            self.hold = None;
            self.apply_wifi(self.wifi.wanted);
        }
    }

    fn release_quiet(&mut self, now: Instant) {
        let until = self.quiet.as_ref().and_then(|quiet| quiet.until);
        if until.is_some_and(|until| now >= until) {
            self.journal
                .event("wifi_after_music", serde_json::json!({}));
            self.apply_wifi(self.wifi.wanted);
        }
    }

    /// The player's part in the link the music starts on: a car or headphones that are the central set
    /// the pace.
    fn tell_role(&self, pcm: &Pcm) {
        let Some((device, address)) = music_link(&pcm.device) else {
            return;
        };
        let fields = match y2p_core::hci::role(device, &address) {
            Ok(role) => serde_json::json!({"role": role}),
            Err(error) => serde_json::json!({"error": error.to_string()}),
        };
        self.journal.event("music_link", fields);
    }

    /// Wi-Fi's power save follows Bluetooth streaming at once (the service daemon's policy pass
    /// comes only every 30 s): the policy reads this daemon's state. Its own thread, never waited for.
    fn follow_streaming(&mut self) {
        let playing = self
            .bluetooth
            .pcms
            .iter()
            .find(|pcm| pcm.running == Some(true));
        self.rate
            .follow(&self.journal, playing, self.root.is_real());
        let streaming = playing.is_some();
        if streaming == self.streaming {
            return;
        }
        self.streaming = streaming;
        if let Some(pcm) = playing.filter(|_| self.root.is_real()) {
            self.tell_role(pcm);
        }
        if let Some(quiet) = &mut self.quiet {
            quiet.until = (!streaming).then(|| Instant::now() + QUIET_AFTER);
        }
        if !self.wifi.on || !self.root.is_real() {
            return;
        }
        let root = self.root.clone();
        let _ = std::thread::Builder::new()
            .name("radiod-wifi-power".into())
            .spawn(move || {
                y2p_core::command::run(
                    &root,
                    &["/usr/sbin/y2-platform", "wifi-power-policy"],
                    10.0,
                );
            });
        self.journal.event(
            "wifi_power_follows",
            serde_json::json!({"streaming": streaming}),
        );
    }

    fn apply_wifi(&mut self, on: bool) {
        self.quiet = None;
        wifi::set(&self.root, on);
        self.wifi.held = false;
        self.refresh_wifi();
    }

    /// Read Wi-Fi's switch back; the codec ceiling follows it (BlueALSA patches 0002–0004 read it).
    fn refresh_wifi(&mut self) {
        self.wifi.on = wifi::is_on(&self.root);
        let ceiling = self.root.path(CEILING);
        if self.wifi.on {
            let _ = std::fs::write(&ceiling, "wifi\n");
        } else {
            let _ = std::fs::remove_file(&ceiling);
        }
        self.publish();
    }

    fn state(&self) -> State {
        State {
            schema: SCHEMA.into(),
            sequence: self.sequence,
            bluetooth: self.bluetooth.clone(),
            wifi: self.wifi.clone(),
        }
    }

    fn publish(&mut self) {
        self.sequence += 1;
        let state = self.state();
        let message = Message::State(Box::new(state.clone()));
        // One that does not take it is cut off, and leaves with its `Gone`.
        for client in &self.subscribers {
            client.send(&message);
        }
        let _ = record::atomic_json(&self.root.path(STATE), &state, false, 0o644);
    }
}

/// The adapter and the address in a BlueZ device path.
fn music_link(path: &str) -> Option<(u16, String)> {
    let (adapter, device) = path.rsplit_once('/')?;
    let address = device.strip_prefix("dev_")?.replace('_', ":");
    Some((y2p_core::hci::adapter_index(adapter)?, address))
}

#[cfg(test)]
#[path = "arbiter_tests.rs"]
mod arbiter_tests;
