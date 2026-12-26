//! Work on a file the player may swap ends in time.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::time::{Duration, Instant};

#[test]
fn work_that_does_not_end_is_left() {
    let started = Instant::now();
    let stuck = within(Duration::from_millis(50), || {
        std::thread::sleep(Duration::from_secs(5));
    });
    assert_eq!(stuck, None);
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(within(Duration::from_secs(5), || 7), Some(7));
}
