//! What the player asks of `wpa_supplicant` (`y2p_contract::wifi`).
// SPDX-License-Identifier: GPL-2.0-only
#![allow(dead_code)]
use super::requests;
use std::time::Duration;
use y2p_contract::wifi::Request;
use y2p_core::Root;

/// Connections at once.
const CLIENTS: usize = 8;

/// How long each step may take, and who is served.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// From one answer to the end of the next request.
    pub idle: Duration,
    /// Writing one answer or event.
    pub answer: Duration,
    /// A watch without an event looks this often whether the supplicant is still the same.
    pub look: Duration,
    pub command: fn(&Request) -> Duration,
    /// A client's user and the daemon's.
    pub admitted: fn(u32, u32) -> bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            idle: Duration::from_secs(10),
            answer: Duration::from_secs(2),
            look: Duration::from_secs(5),
            command: Request::limit,
            admitted: requests::admitted,
        }
    }
}

pub(super) fn start(_root: &Root, _limits: Limits) {}

#[cfg(test)]
#[path = "wifi_tests.rs"]
mod wifi_tests;
