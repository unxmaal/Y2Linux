//! The card away from the player while a command of the owner works on it.
// SPDX-License-Identifier: GPL-2.0-only
use std::time::Duration;

/// How long the card stays away after a change. The player sees a card come back only by another
/// mount id; it looks every 10 s with a dark screen, and the kernel gives a freed id out again.
pub(super) const AWAY: Duration = Duration::from_secs(12);
