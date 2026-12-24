//! The controller's clock. In tests it runs faster than life, so every deadline, spacing and wait of
//! a scenario shortens alike and no limit needs a second value.
// SPDX-License-Identifier: GPL-2.0-only
use std::time::{Duration, Instant};

#[cfg(not(test))]
pub fn now() -> Instant {
    Instant::now()
}

/// How long to really wait for `wait` of this clock.
#[cfg(not(test))]
pub fn real(wait: Duration) -> Duration {
    wait
}

#[cfg(test)]
pub const SPEED: u32 = 25;

#[cfg(test)]
pub fn now() -> Instant {
    static START: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    let start = *START.get_or_init(Instant::now);
    start + start.elapsed() * SPEED
}

#[cfg(test)]
pub fn real(wait: Duration) -> Duration {
    wait / SPEED
}
