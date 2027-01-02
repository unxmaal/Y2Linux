//! The pairing agent (`DisplayYesNo`): BlueZ's questions become the owner's yes/no on the screen;
//! an unanswered one is refused after 60 s. A device that asks for a PIN (older car head units,
//! Y2Reborn #239) gets a fresh random one that the screen shows and the owner types there; a
//! passkey or PIN the other device shows is displayed too. Typing a code on the player
//! (`RequestPasskey`) is not offered: those requests are refused and journaled.
//! Pairing also needs the adapter Pairable for a bounded window (Linux strips bonding otherwise).
//! A search for devices also makes the player visible for a while, so that a device which pairs
//! from its own side (a car, Y2Linux #116) finds it; the owner confirms its number here as well.
// SPDX-License-Identifier: GPL-2.0-only
use super::{bus::Kind, pace, Controller};
use dbus::{blocking::Proxy, Message};
use std::time::{Duration, Instant};
use y2p_contract::radiod::{Pairing, Reply};

pub const PATH: &str = "/org/y2/agent";
const ANSWER_WITHIN: Duration = Duration::from_secs(60);
/// How long a search for devices leaves the player visible and pairable: time to open a car's
/// "add device" list, pick the player and confirm the number on both screens.
pub const VISIBLE_FOR: Duration = Duration::from_secs(120);
/// How long BlueZ may take to bond a device the owner let pair from its side, and to learn
/// whether it plays audio.
const WELCOME_WITHIN: Duration = Duration::from_secs(60);
/// The 16-bit ids of what a car or headphones open right after pairing: their sound (A2DP source,
/// sink, and the one BlueZ asks with) and their buttons (AVRCP).
const SOUND: [&str; 3] = ["110a", "110b", "110d"];
const BUTTONS: [&str; 3] = ["110c", "110e", "110f"];

#[derive(Default)]
pub struct Agent {
    question: Option<(Message, Pairing, Instant)>,
    /// The adapter's Pairable and PairableTimeout before a pairing opened the window.
    window: Option<(String, bool, u32)>,
    /// Until when the player is visible to other devices (`Controller::show_to_others`).
    visible_until: Option<Instant>,
    /// A device that paired from its own side with the owner's yes: its path, when the owner said
    /// yes, and whether it is trusted yet (`Controller::adopt_welcomed`).
    welcomed: Option<(String, Instant, bool)>,
    /// The PIN the owner is asked to type on the other device, while its question is shown.
    pin: Option<String>,
    /// The id of the last question, so that an answer hits the one it was given to.
    asked: u64,
    /// The device whose pairing the owner ended: its failure is no news.
    pub ended: Option<String>,
}

impl Agent {
    /// An id no earlier question had, also none of a daemon that ran before this one.
    fn next_question(&mut self) -> u64 {
        self.asked = (self.asked + 1).max(y2p_core::clock::boottime_ns() / 1000);
        self.asked
    }

    /// BlueZ ended: nobody waits for these answers, and its next question must be asked.
    pub fn bluez_ended(&mut self) {
        self.question = None;
        self.pin = None;
        self.welcomed = None;
    }

    /// The first deadline after `started`.
    pub fn deadline(&self, started: Instant) -> Option<Instant> {
        let question = self.question.as_ref().map(|(_, _, at)| *at + ANSWER_WITHIN);
        let welcome = self
            .welcomed
            .as_ref()
            .map(|(_, at, _)| *at + WELCOME_WITHIN);
        [question, self.visible_until, welcome]
            .into_iter()
            .flatten()
            .filter(|at| *at > started)
            .min()
    }

    pub fn shown(&self) -> Option<Pairing> {
        self.question
            .as_ref()
            .map(|(_, pairing, _)| pairing.clone())
    }
}

/// A fresh 4-digit PIN from the kernel's random pool; `None` when it cannot be read (the request
/// is refused rather than answered with a guessable code).
fn random_pin() -> Option<String> {
    let mut bytes = [0u8; 4];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut f| std::io::Read::read_exact(&mut f, &mut bytes))
        .ok()?;
    Some(format!("{:04}", u32::from_le_bytes(bytes) % 10_000))
}

/// The 16-bit id in a Bluetooth service's UUID; the UUID's first part when it is not a short one.
fn service_id(uuid: &str) -> String {
    let first = uuid.split('-').next().unwrap_or_default();
    let id = first.strip_prefix("0000").unwrap_or(first);
    let plain = id.chars().filter(char::is_ascii_hexdigit).take(8);
    plain.collect::<String>().to_ascii_lowercase()
}

/// A service in the owner's words.
fn service_name(id: &str) -> String {
    match id {
        id if SOUND.contains(&id) => "audio".into(),
        id if BUTTONS.contains(&id) => "remote control".into(),
        id => format!("service {id}"),
    }
}

/// BlueZ's object `path` is the device with this address.
fn is_device(path: &str, address: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or_default();
    name.strip_prefix("dev_")
        .is_some_and(|n| n.replace('_', ":") == address)
}

fn rejected(message: &Message) -> Message {
    message.error(
        &"org.bluez.Error.Rejected".into(),
        c"Pairing requires explicit user confirmation",
    )
}

impl Controller {
    /// Register the agent with the BlueZ that runs now (again after BlueZ restarted).
    pub(super) fn register_agent(&mut self) {
        let Some(owner) = self.world.bluez.clone() else {
            return;
        };
        let Some(bus) = self.bus.as_mut() else {
            return;
        };
        if bus.agent_owner.as_deref() == Some(owner.as_str()) {
            return;
        }
        let Ok(path) = dbus::Path::new(PATH) else {
            return;
        };
        let registered: Result<(), dbus::Error> = Proxy::new(
            owner.as_str(),
            "/org/bluez",
            Duration::from_secs(3),
            &bus.channel,
        )
        .method_call(
            "org.bluez.AgentManager1",
            "RegisterAgent",
            (path, "DisplayYesNo"),
        );
        bus.agent_owner = Some(owner);
        if let Err(error) = registered {
            let name = error.name().unwrap_or("no answer").to_owned();
            self.journal
                .event("agent_unavailable", serde_json::json!({"error": name}));
        }
    }

    /// A question from BlueZ to the agent.
    pub(super) fn agent_call(&mut self, message: Message) {
        let Some(bus) = &self.bus else {
            return;
        };
        if message.path().is_none_or(|p| &*p != PATH) {
            bus.send(message.error(
                &"org.freedesktop.DBus.Error.UnknownObject".into(),
                c"No such object",
            ));
            return;
        }
        let member = message.member().map(|m| m.to_string()).unwrap_or_default();
        match member.as_str() {
            "Release" | "Cancel" => {
                self.pairing.pin = None;
                if let Some((old, _, _)) = self.pairing.question.take() {
                    bus.send(rejected(&old));
                }
                bus.send(message.method_return());
            }
            "RequestConfirmation"
            | "RequestAuthorization"
            | "AuthorizeService"
            | "RequestPinCode"
            | "DisplayPinCode"
            | "DisplayPasskey" => {
                let device = message
                    .read1::<dbus::Path>()
                    .map(|p| p.to_string())
                    .unwrap_or_default();
                // The device the owner just let pair (a car) opens its audio right after: the
                // owner's yes covers that, a second question would only be in the way.
                let welcomed = self
                    .pairing
                    .welcomed
                    .as_ref()
                    .is_some_and(|(path, _, _)| *path == device);
                let service = (member == "AuthorizeService").then(|| {
                    let asked = message.read2::<dbus::Path, String>();
                    service_id(&asked.map(|(_, uuid)| uuid).unwrap_or_default())
                });
                let audio = (service.as_deref())
                    .is_some_and(|id| SOUND.contains(&id) || BUTTONS.contains(&id));
                if welcomed && audio {
                    bus.send(message.method_return());
                    return;
                }
                // The next yes is for the device the owner is pairing, never for another one.
                if self
                    .own_pairing()
                    .is_some_and(|own| !is_device(&device, &own))
                {
                    self.journal.event(
                        "agent_refused",
                        serde_json::json!({"member": member, "why": "pairing_another"}),
                    );
                    bus.send(rejected(&message));
                    return;
                }
                // A device that shows its code again (DisplayPasskey with the digits typed so
                // far) replaces the one shown; the answer to BlueZ is of no use to it.
                let showing = |m: &Message| m.member().as_deref() == Some("DisplayPasskey");
                let mut replaced = None;
                if member == "DisplayPasskey"
                    && self
                        .pairing
                        .question
                        .as_ref()
                        .is_some_and(|(m, _, _)| showing(m))
                {
                    if let Some((old, shown, _)) = self.pairing.question.take() {
                        bus.send(old.method_return());
                        replaced = Some(shown);
                    }
                }
                if self.pairing.question.is_some() {
                    bus.send(rejected(&message));
                    return;
                }
                // Our own pairing with a PIN device (headphones) keeps being refused: a random
                // PIN would not match its fixed one.
                let pin = if member == "RequestPinCode" {
                    let own = self.in_flight(|k| matches!(k, Kind::Pair(_)));
                    match random_pin().filter(|_| !own) {
                        Some(pin) => Some(pin),
                        None => {
                            self.journal
                                .event("agent_refused", serde_json::json!({"member": member}));
                            bus.send(rejected(&message));
                            return;
                        }
                    }
                } else {
                    None
                };
                let display = match member.as_str() {
                    "RequestConfirmation" => message
                        .read2::<dbus::Path, u32>()
                        .map(|(_, n)| format!("Confirm {n:06}"))
                        .unwrap_or_else(|_| "Confirm pairing".into()),
                    "RequestPinCode" => format!("Type PIN {}", pin.as_deref().unwrap_or_default()),
                    "DisplayPinCode" => message
                        .read2::<dbus::Path, String>()
                        .map(|(_, code)| format!("Type PIN {code}"))
                        .unwrap_or_else(|_| "Type the PIN shown".into()),
                    "DisplayPasskey" => message
                        .read3::<dbus::Path, u32, u16>()
                        .map(|(_, n, _)| format!("Type {n:06}"))
                        .unwrap_or_else(|_| "Type the number shown".into()),
                    // An older player puts this after "shows code".
                    _ => "none (it connects without a code)".into(),
                };
                // The same code of the same device is the same question.
                let question = replaced
                    .filter(|old| old.device == device && old.display == display)
                    .and_then(|old| old.question)
                    .unwrap_or_else(|| self.pairing.next_question());
                self.pairing.pin = pin;
                let shown = Pairing {
                    device,
                    display,
                    question: Some(question),
                    without_code: matches!(
                        member.as_str(),
                        "RequestAuthorization" | "AuthorizeService"
                    ),
                    service: service.as_deref().map(service_name),
                };
                self.pairing.question = Some((message, shown, pace::now()));
            }
            _ => {
                // RequestPasskey (the owner would type the other device's digits here) and
                // anything else: refused, and journaled so an error report shows what was asked.
                self.journal
                    .event("agent_refused", serde_json::json!({"member": member}));
                bus.send(rejected(&message));
            }
        }
    }

    /// The owner's answer, to `question` when it names one.
    pub(super) fn answer_question(&mut self, accept: bool, question: Option<u64>) -> Reply {
        let shown = self.pairing.question.as_ref();
        if question.is_some() && shown.and_then(|(_, p, _)| p.question) != question {
            Reply::refused("pairing_question_over")
        } else if self.confirm(accept) {
            Reply::done()
        } else {
            Reply::refused("no_pairing_question")
        }
    }

    /// The device the owner pairs now, or waits for to pair it again.
    fn own_pairing(&self) -> Option<String> {
        let calls = self.bus.iter().flat_map(|bus| bus.calls.values());
        let pairing = calls.filter_map(|call| match &call.kind {
            Kind::Pair(address) => Some(address.clone()),
            _ => None,
        });
        let again = self.repair.as_ref().map(|(address, _)| address.clone());
        pairing.chain(again).next()
    }

    /// The owner pairs this device now, or just said yes to it.
    pub(super) fn letting_in(&self, address: &str) -> bool {
        self.own_pairing().is_some_and(|own| own == address)
            || (self.pairing.welcomed.as_ref()).is_some_and(|(path, _, _)| is_device(path, address))
    }

    /// The owner chose the device to pair: another one's question ends, and nobody else finds the
    /// player. It stays Pairable, without which BlueZ would not save this pairing either.
    pub(super) fn only_for(&mut self, address: &str) {
        let asked = self.pairing.question.as_ref();
        if asked.is_some_and(|(_, shown, _)| !is_device(&shown.device, address)) {
            self.confirm(false);
        }
        self.hide();
    }

    /// The owner's answer to the question shown.
    pub(super) fn confirm(&mut self, accept: bool) -> bool {
        let Some((message, pairing, _)) = self.pairing.question.take() else {
            return !accept && self.end_own_pairing(None);
        };
        let pin = self.pairing.pin.take();
        // A pairing this player did not start: the other device pairs from its side.
        let pairing_question = matches!(
            message.member().as_deref(),
            Some("RequestConfirmation" | "RequestAuthorization" | "RequestPinCode")
        );
        if accept && pairing_question && !self.in_flight(|k| matches!(k, Kind::Pair(_))) {
            self.pairing.welcomed = Some((pairing.device, pace::now(), false));
        }
        if let Some(bus) = &self.bus {
            bus.send(if accept {
                // A PIN request is answered with the PIN; everything else with a plain yes.
                match pin {
                    Some(pin) => message.method_return().append1(pin),
                    None => message.method_return(),
                }
            } else {
                rejected(&message)
            });
        }
        true
    }

    /// Refuse a question nobody answered in time; end a visibility or a welcome that ran out.
    pub(super) fn expire_question(&mut self, now: Instant) {
        let asked = self.pairing.question.as_ref();
        if asked.is_some_and(|(_, _, at)| *at + ANSWER_WITHIN <= now) {
            self.confirm(false);
            self.journal
                .event("pairing_unanswered", serde_json::json!({}));
        }
        if self.pairing.visible_until.is_some_and(|at| at <= now) {
            self.hide();
            // A pairing of our own closes its window when it is answered.
            if !self.in_flight(|k| matches!(k, Kind::Pair(_))) {
                self.close_pairing_window();
            }
        }
        let welcome = self.pairing.welcomed.as_ref();
        if welcome.is_some_and(|(_, at, _)| *at + WELCOME_WITHIN <= now) {
            self.pairing.welcomed = None;
            self.journal
                .event("welcome_unfinished", serde_json::json!({}));
        }
    }

    /// A device that paired from its own side with the owner's yes (a car, Y2Linux #116): trusted
    /// once BlueZ bonded it (it reconnects without a question), and used for audio like headphones
    /// paired here once its services show that it plays audio.
    pub(super) fn adopt_welcomed(&mut self) {
        let Some((path, _, trusted)) = self.pairing.welcomed.clone() else {
            return;
        };
        let Some(dev) = self.world.devices.values().find(|d| d.path == path) else {
            return;
        };
        let (address, bonded, audio) = (dev.address.clone(), dev.paired && dev.bonded, dev.audio);
        if !trusted {
            if !bonded {
                return;
            }
            self.close_pairing_window();
            if let Err(message) = self.trust(&address) {
                self.pairing.welcomed = None;
                self.fail("pair_failed", &message, Some(&address));
                return;
            }
            if let Some(welcome) = self.pairing.welcomed.as_mut() {
                welcome.2 = true;
            }
            self.journal
                .event("paired_from_device", serde_json::json!({}));
        }
        if audio {
            self.pairing.welcomed = None;
            self.use_paired(&address);
        }
    }

    /// Visible and pairable to other devices for `VISIBLE_FOR` (BlueZ's own timers end both even if
    /// this daemon ends): a car's search lists the player and pairs from its side.
    /// Not while the owner pairs a device here.
    pub(super) fn show_to_others(&mut self) {
        if self.own_pairing().is_some() {
            return;
        }
        let shown = self.open_pairing_window(VISIBLE_FOR).and_then(|()| {
            let owner = self.world.bluez.clone().ok_or("Bluetooth is not ready")?;
            let adapter = self.pairing.window.as_ref().map(|w| w.0.clone());
            let adapter = adapter.ok_or("Bluetooth is not ready")?;
            let bus = self.bus.as_ref().ok_or("Bluetooth is not ready")?;
            let target = |name| (owner.as_str(), adapter.as_str(), "org.bluez.Adapter1", name);
            bus.set_now(target("DiscoverableTimeout"), VISIBLE_FOR.as_secs() as u32)?;
            bus.set_now(target("Discoverable"), true)
        });
        match shown {
            Ok(()) => self.pairing.visible_until = Some(pace::now() + VISIBLE_FOR),
            Err(error) => self
                .journal
                .event("visible_failed", serde_json::json!({"error": error})),
        }
    }

    /// No longer visible to other devices.
    fn hide(&mut self) {
        if self.pairing.visible_until.take().is_none() {
            return;
        }
        let (Some(owner), Some(adapter), Some(bus)) = (
            self.world.bluez.clone(),
            self.world.adapter.as_ref().map(|a| a.path.clone()),
            self.bus.as_ref(),
        ) else {
            return;
        };
        let _ = bus.set_now(
            (&owner, &adapter, "org.bluez.Adapter1", "Discoverable"),
            false,
        );
    }

    /// Make the adapter Pairable for `open` (BlueZ's own timer closes it even if this daemon ends).
    pub(super) fn open_pairing_window(&mut self, open: Duration) -> Result<(), String> {
        let (Some(owner), Some(adapter)) = (
            self.world.bluez.clone(),
            self.world.adapter.as_ref().map(|a| a.path.clone()),
        ) else {
            return Err("Bluetooth is not ready".into());
        };
        let bus = self.bus.as_ref().ok_or("Bluetooth is not ready")?;
        if self.pairing.window.is_none() {
            let pairable: bool = super::world::get(
                &bus.channel,
                &owner,
                &adapter,
                "org.bluez.Adapter1",
                "Pairable",
            )?;
            let timeout: u32 = super::world::get(
                &bus.channel,
                &owner,
                &adapter,
                "org.bluez.Adapter1",
                "PairableTimeout",
            )?;
            self.pairing.window = Some((adapter.clone(), pairable, timeout));
        }
        let target = |name| (owner.as_str(), adapter.as_str(), "org.bluez.Adapter1", name);
        bus.set_now(target("PairableTimeout"), open.as_secs() as u32)?;
        bus.set_now(target("Pairable"), true)
    }

    /// Put Pairable back as it was, and no longer visible.
    pub(super) fn close_pairing_window(&mut self) {
        self.hide();
        let Some((adapter, pairable, timeout)) = self.pairing.window.take() else {
            return;
        };
        let (Some(owner), Some(bus)) = (self.world.bluez.clone(), self.bus.as_ref()) else {
            return;
        };
        let target = |name| (owner.as_str(), adapter.as_str(), "org.bluez.Adapter1", name);
        let _ = bus.set_now(target("Pairable"), pairable);
        let _ = bus.set_now(target("PairableTimeout"), timeout);
    }
}
