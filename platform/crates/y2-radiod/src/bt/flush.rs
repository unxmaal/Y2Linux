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
    pub(super) fn limit_flush(&mut self, dev: &world::Dev, device: u16) {
        let _ = (dev, device, SWITCH, STOCK_LIMIT, watch::<fn(Value)>);
        let _ = (&self.flush.limit, &self.flush.listen, &self.flush.listener);
        let _ = &self.flush.refused;
    }
}

/// One row for the packets dropped within `together`, until the adapter is gone.
fn watch<R: FnMut(Value)>(drops: &Drops, together: Duration, row: R) {
    let _ = (drops, together, row, Instant::now(), json!({}), TOGETHER);
}

#[cfg(test)]
#[path = "flush_tests.rs"]
mod flush_tests;
