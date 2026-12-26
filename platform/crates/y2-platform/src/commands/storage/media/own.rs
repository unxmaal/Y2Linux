//! `media own`: what an older image left to root on an ext4 card goes to the player.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::owner::{self, Given};
use super::super::records::MediaRecord;
use super::super::sys::{lock_now, maintenance, mkdir};
use super::change::detach_for_change;
use super::check::read_only_check;
use super::lend::{ask_for_admission, LIFECYCLE};
use super::{candidates, lifecycle, operation_locked, runtime, Card, SD};
use crate::commands::storage::records::OnPlayer;
use crate::reply::{atomic_json, Failure};
use serde::Serialize;
use std::time::Duration;
use y2p_core::{command, lenient::Shaped, mounts::mounts_at, Root};

/// Where the card is mounted for the work.
pub(super) const PLACE: &str = "/run/y2/card";

/// How long the card stays away after a change. The player sees a card come back only by another
/// mount id; it looks every 10 s with a dark screen, and the kernel gives a freed id out again.
pub(super) const AWAY: Duration = Duration::from_secs(12);

/// A mount may have to replay the journal, an unmount to write every changed inode.
const MOUNT_SECONDS: f64 = 60.0;
const UNMOUNT_SECONDS: f64 = 120.0;

/// The reason while the card cannot leave `PLACE`: no second mount is tried.
pub(super) const STILL_MOUNTED: &str = "card_still_in_use";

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
    root: &Root,
    walk: &mut dyn FnMut(&Root) -> Given,
    tell: &mut dyn FnMut(&str),
) -> Result<Owned, Failure> {
    let mut state = MediaRecord::begin(root, "own");
    if super::lend::on_computer(root) {
        return Ok(unchanged(super::refused(state)));
    }
    let runtime = runtime(root)?;
    let _lease = maintenance(root)?;
    // Held until the card is back: a reconcile in between fails and is asked for again.
    let _lock = lock_now(&runtime.join("media.lock"))?;
    let available = candidates(root);
    let [card] = &available[..] else {
        state.set_state("Unavailable", Some("no_unique_supported_filesystem"));
        return Ok(unchanged(state));
    };
    card.clone().into_record(&mut state);
    if card.filesystem != "ext4" {
        state.set_state("Ready", Some("filesystem_has_no_owners"));
        return Ok(unchanged(state));
    }
    let before = lifecycle(root);
    let mounted = !mounts_at(root, SD).is_empty();
    // Killed from here on, the service brings the card back.
    ask_for_admission(root)?;
    if !detach_for_change(root, &mut state)? {
        atomic_json(&runtime.join("media.json"), &state, false)?;
        restore(root, &before)?;
        return Ok(unchanged(state));
    }
    let clock = root.clock();
    let away_since = clock.monotonic();
    let owner = walked(root, &mut state, card, &available, walk)?;
    if state.reason.as_deref() == Some(STILL_MOUNTED) {
        atomic_json(&runtime.join("media.json"), &state, false)?;
        return Ok(Owned {
            record: state,
            owner,
        });
    }
    if mounted && owner.as_ref().is_some_and(|owner| owner.given > 0) {
        let away = Duration::from_secs_f64((clock.monotonic() - away_since).max(0.0));
        let rest = AWAY.saturating_sub(away);
        if !rest.is_zero() {
            tell(&format!(
                "The card comes back in {} s, so that the player looks at it anew. Leave it in.",
                rest.as_secs_f64().ceil()
            ));
            clock.sleep(rest);
        }
    }
    let worked = state.state_is("Starting");
    if !worked {
        atomic_json(&runtime.join("media.json"), &state, false)?;
    }
    if worked || mounted {
        let back = operation_locked(root, &runtime, "mount")?;
        if worked {
            state.absorb(back);
            state.action = Some("own".into());
        }
    }
    restore(root, &before)?;
    Ok(Owned {
        record: state,
        owner,
    })
}

fn unchanged(record: MediaRecord) -> Owned {
    Owned {
        record,
        owner: None,
    }
}

/// What `reconcile` last did, as it was before the command.
fn restore(root: &Root, before: &MediaRecord) -> Result<(), Failure> {
    atomic_json(&root.path(LIFECYCLE), before, false)
}

/// Check the card, mount it at `PLACE`, walk it and unmount it; `state` stays `Starting` when all
/// of that worked.
fn walked(
    root: &Root,
    state: &mut MediaRecord,
    card: &Card,
    available: &[Card],
    walk: &mut dyn FnMut(&Root) -> Given,
) -> Result<Option<Given>, Failure> {
    if !clear_place(root) {
        state.set_state("Failed", Some(STILL_MOUNTED));
        return Ok(None);
    }
    let check = read_only_check(root, card, false, None);
    let passed = check.ok;
    state.filesystem_check = Some(Shaped::Is(check));
    if !passed {
        state.set_state("Failed", Some("filesystem_check_failed"));
        return Ok(None);
    }
    if candidates(root) != available {
        state.set_state("Failed", Some("card_changed"));
        return Ok(None);
    }
    mkdir(&root.path(PLACE), 0o700)?;
    let options = "rw,nosuid,nodev,noexec,noatime";
    let argv = ["mount", "-t", "ext4", "-o", options, &card.device, PLACE];
    let result = command::run(root, &argv, MOUNT_SECONDS);
    let there = mounts_at(root, PLACE);
    let owner = match &there[..] {
        [mounted] if result.ok && mounted.source == card.device => Some(walk(root)),
        _ => {
            let reason = result.reason.as_deref().unwrap_or("mount_identity_failed");
            state.set_state("Failed", Some(reason));
            None
        }
    };
    if !clear_place(root) {
        state.set_state("Failed", Some(STILL_MOUNTED));
    }
    Ok(owner)
}

/// Unmount what is at `PLACE`, also what a killed command left; false when it stays.
pub(super) fn clear_place(root: &Root) -> bool {
    if mounts_at(root, PLACE).is_empty() {
        return true;
    }
    command::run(root, &["umount", PLACE], UNMOUNT_SECONDS).ok && mounts_at(root, PLACE).is_empty()
}
