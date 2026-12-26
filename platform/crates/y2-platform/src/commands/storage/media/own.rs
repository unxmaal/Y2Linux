//! `media own`: what an older image left to root on an ext4 card goes to the player.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::owner::{self, Given};
use super::super::records::MediaRecord;
use crate::reply::Failure;
use serde::Serialize;
use std::time::Duration;
use y2p_core::Root;

/// Where the card is mounted for the work.
pub(super) const PLACE: &str = "/run/y2/card";

/// How long the card stays away after a change. The player sees a card come back only by another
/// mount id; it looks every 10 s with a dark screen, and the kernel gives a freed id out again.
pub(super) const AWAY: Duration = Duration::from_secs(12);

/// The operation's record, and what was given once the card was walked.
#[derive(Debug, Serialize)]
pub struct Owned {
    #[serde(flatten)]
    pub record: MediaRecord,
    pub owner: Option<Given>,
}

/// Owner command: give the card's private root files to the player, then admit it again.
pub fn own(root: &Root) -> Result<Owned, Failure> {
    let mut walk = |root: &Root| owner::card(root, PLACE);
    own_with(root, &mut walk, &mut |line| eprintln!("{line}"))
}

/// `own` with the card walked by `walk` and the owner told by `tell`.
pub(super) fn own_with(
    _root: &Root,
    _walk: &mut dyn FnMut(&Root) -> Given,
    _tell: &mut dyn FnMut(&str),
) -> Result<Owned, Failure> {
    todo!()
}
