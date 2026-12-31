//! How strongly each device is heard, while a client asks for it (`Request::Strengths`): a search with
//! a filter, because BlueZ tells of a device that keeps its value only then. Everything else that
//! needs the radio ends it.
// SPDX-License-Identifier: GPL-2.0-only
use super::{bus::Kind, pace, Controller, Sleep};
use dbus::{
    arg::{PropMap, RefArg, Variant},
    Message, Path,
};
use std::{
    collections::{BTreeMap, HashMap},
    time::{Duration, Instant},
};
use y2p_contract::radiod::{Heard, Reply};

/// The strengths are published at most this often.
const TOLD_EVERY: Duration = Duration::from_secs(1);
/// Every sighting is a signal: they are read in batches.
const BATCH: Duration = Duration::from_millis(200);
const DEVICE: &str = "org.bluez.Device1";
/// The strength of a sighting that had none (HCI).
const UNKNOWN: i64 = 127;

pub(super) struct Strengths {
    /// Whose connection asked for them.
    pub client: u64,
    started: bool,
    /// By address, as heard and as last published.
    heard: BTreeMap<String, Heard>,
    told: BTreeMap<String, Heard>,
    /// Something was heard since; when it may be told.
    news: bool,
    next: Instant,
}

impl Strengths {
    pub fn told(&self, address: &str) -> Option<Heard> {
        self.told.get(address).copied()
    }

    pub fn deadline(&self) -> Option<Instant> {
        self.news.then_some(self.next)
    }
}

impl Controller {
    pub(super) fn strengths(&mut self, on: bool) -> Reply {
        if !on {
            self.end_strengths();
            return Reply::done();
        }
        if let Some(reason) = self.radio_taken() {
            return Reply::refused(reason);
        }
        self.strengths = Some(Strengths {
            client: self.client,
            started: false,
            heard: BTreeMap::new(),
            told: BTreeMap::new(),
            news: false,
            next: pace::now(),
        });
        Reply::done()
    }

    /// Why the radio is not free for this.
    fn radio_taken(&self) -> Option<&'static str> {
        let connecting = self.discovery.is_some()
            || self.pairing.shown().is_some()
            || self.in_flight(|k| matches!(k, Kind::Pair(_)))
            || self.records.values().any(|r| r.connecting.is_some());
        let sound =
            !self.streams.is_empty() || self.world.pcms.iter().any(|p| p.running == Some(true));
        if !self.desired.bluetooth {
            Some("bluetooth_off")
        } else if !self.world.powered() || !matches!(self.sleep, Sleep::Awake) {
            Some("bluetooth_not_ready")
        } else if connecting {
            Some("connecting")
        } else if sound {
            Some("bluetooth_sound")
        } else {
            None
        }
    }

    pub(super) fn end_strengths(&mut self) {
        if self.strengths.take().is_some() {
            // The filter stays: BlueZ would restart the search without it, and the stop come too late.
            self.search_end = pace::now();
            self.end_unwanted_search(self.search_end);
        }
    }

    pub(super) fn reconcile_strengths(&mut self, now: Instant) {
        if self.strengths.is_some() && self.radio_taken().is_some() {
            self.end_strengths();
        }
        let asked = self.in_flight(|k| matches!(k, Kind::Discovery(_)));
        let Some(strengths) = self.strengths.as_mut() else {
            return;
        };
        if strengths.news && now >= strengths.next {
            strengths.told = strengths.heard.clone();
            strengths.news = false;
            strengths.next = now + TOLD_EVERY;
        }
        if !strengths.started && !asked {
            strengths.started = true;
            self.searched = true;
            self.late_stop = Default::default();
            self.search_end = now;
            let every: Variant<Box<dyn RefArg>> = Variant(Box::new(true));
            self.filter(PropMap::from([("DuplicateData".to_string(), every)]));
            self.filtered = true;
            self.discovery_call(true);
        }
    }

    /// The usual search has no filter: BlueZ keeps one until it is taken back.
    pub(super) fn clear_filter(&mut self) {
        if self.filtered && self.world.powered() {
            self.filtered = false;
            self.filter(PropMap::new());
        }
    }

    fn filter(&mut self, filter: PropMap) {
        let adapter = self.world.adapter.as_ref().map(|a| a.path.clone());
        let (Some(owner), Some(adapter)) = (self.world.bluez.clone(), adapter) else {
            return;
        };
        if let Some(bus) = self.bus.as_mut() {
            let target = (
                owner.as_str(),
                adapter.as_str(),
                "org.bluez.Adapter1",
                "SetDiscoveryFilter",
            );
            bus.call(target, (filter,), Kind::Quiet, Duration::from_secs(5));
        }
    }

    /// A sighting: a known device's property, or a new device with it.
    pub(super) fn hear(&mut self, message: &Message) {
        let Some(strengths) = self.strengths.as_mut() else {
            return;
        };
        let (path, properties) =
            if let Ok((path, mut interfaces)) = message.read2::<Path, HashMap<String, PropMap>>() {
                (path.to_string(), interfaces.remove(DEVICE))
            } else if let Ok((interface, changed)) = message.read2::<String, PropMap>() {
                let path = message.path().map(|p| p.to_string()).unwrap_or_default();
                (path, (interface == DEVICE).then_some(changed))
            } else {
                return;
            };
        let dbm = properties
            .and_then(|p| p.get("RSSI").and_then(|v| v.0.as_i64()))
            .filter(|dbm| *dbm != UNKNOWN)
            .and_then(|dbm| i16::try_from(dbm).ok());
        let address = path.rsplit_once("/dev_").map(|(_, a)| a.replace('_', ":"));
        if let (Some(dbm), Some(address)) = (dbm, address) {
            let boottime_s = y2p_core::clock::boottime_ns() / 1_000_000_000;
            let heard = Heard { dbm, boottime_s };
            strengths.heard.insert(address, heard);
            strengths.news = true;
        }
    }

    /// Let sightings gather before the next pass; an order still wakes it.
    pub(super) fn gather(&mut self) {
        if self.strengths.is_some() && !self.dirty {
            let mut fds = [libc::pollfd {
                fd: self.wake.fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            let _ = y2p_core::sys::poll(&mut fds, pace::real(BATCH), y2p_core::sys::Rounding::Up);
        }
    }
}
