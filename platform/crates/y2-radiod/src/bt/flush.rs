//! Music that comes too late is dropped, not sent: every new link gets the stock firmware's limit of
//! one second (`y2p_core::hci::flush`), and what the controller then drops is in the journal, to lay
//! beside BlueALSA's "Y2 stall" lines. "off" in [`SWITCH`] leaves the next links without a limit.
// SPDX-License-Identifier: GPL-2.0-only
use super::{world, Controller};
use serde_json::{json, Value};
use std::{
    io,
    thread::JoinHandle,
    time::{Duration, Instant},
};
use y2p_core::hci::flush::{self, Drops, Limited, STOCK_LIMIT};

const SWITCH: &str = "/data/bluetooth/flush-limit";
/// The packets dropped this long after a first one share its row.
const TOGETHER: Duration = Duration::from_secs(5);

/// The controller's side, which tests replace, and the listener for dropped packets.
pub struct Flush {
    limit: fn(u16, &str, u16) -> io::Result<Limited>,
    listen: fn(u16) -> io::Result<Drops>,
    listener: Option<JoinHandle<()>>,
    /// The last refusal: the same one is said once.
    refused: Option<Value>,
}

impl Default for Flush {
    fn default() -> Flush {
        Flush {
            limit: flush::limit,
            listen: Drops::listen,
            listener: None,
            refused: None,
        }
    }
}

impl Controller {
    /// For every device: a first pairing is not known as headphones yet when its link comes, and
    /// without music there is nothing the controller may drop.
    pub(super) fn limit_flush(&mut self, dev: &world::Dev, device: u16) {
        if self
            .root
            .read(SWITCH)
            .is_some_and(|text| text.trim() == "off")
        {
            self.journal.event("flush_limit", json!({"off": true}));
            return;
        }
        let refusal = match (self.flush.limit)(device, &dev.address, STOCK_LIMIT) {
            Ok(Limited::Asked {
                handle,
                status: status @ (Some(0) | None),
            }) => {
                let ms = u32::from(STOCK_LIMIT) * 5 / 8;
                let fields = json!({"handle": handle, "ms": ms, "status": status});
                self.journal.event("flush_limit", fields);
                self.listen_for_drops(device);
                return;
            }
            Ok(Limited::Asked { status, .. }) => json!({"status": status}),
            Ok(Limited::Unmarked) => json!({"unsupported": true}),
            Err(error) => json!({"error": error.to_string()}),
        };
        if self.flush.refused.as_ref() != Some(&refusal) {
            self.journal.event("flush_limit_failed", refusal.clone());
            self.flush.refused = Some(refusal);
        }
    }

    /// Its own thread: the packets of a bad link must not wake the controller each. It ends with the
    /// adapter; the next link then starts another.
    fn listen_for_drops(&mut self, device: u16) {
        if (self.flush.listener.as_ref()).is_some_and(|listener| !listener.is_finished()) {
            return;
        }
        self.flush.listener = (self.flush.listen)(device).ok().and_then(|drops| {
            let journal = self.journal.clone();
            std::thread::Builder::new()
                .name("radiod-drops".into())
                .spawn(move || watch(&drops, TOGETHER, |row| journal.event("music_dropped", row)))
                .ok()
        });
    }
}

/// One row for the packets dropped within `together`, until the adapter is gone.
fn watch<R: FnMut(Value)>(drops: &Drops, together: Duration, mut row: R) {
    while let Ok(Some(handle)) = drops.next(None) {
        let from = y2p_core::clock::wall();
        let first = Instant::now();
        let (mut flushes, mut last) = (1u32, first);
        while let Some(left) = together.checked_sub(first.elapsed()) {
            let Ok(Some(_)) = drops.next(Some(left)) else {
                break;
            };
            flushes += 1;
            last = Instant::now();
        }
        let ms = last.duration_since(first).as_millis();
        row(json!({
            "handle": handle,
            "flushes": flushes,
            "from": (from * 1000.0).round() / 1000.0,
            "seconds": ms as f64 / 1000.0,
        }));
    }
}

#[cfg(test)]
#[path = "flush_tests.rs"]
mod flush_tests;
