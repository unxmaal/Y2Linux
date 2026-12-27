//! The card away from the player while a command of the owner works on it.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::records::MediaRecord;
use super::change::detach_for_change;
use super::lend::{ask_for_admission, LIFECYCLE};
use super::{lifecycle, operation_locked, runtime, SD};
use crate::reply::{atomic_json, Failure};
use std::time::Duration;
use y2p_core::{mounts::mounts_at, Root};

/// How long the card stays away after a change. The player sees a card come back only by another
/// mount id; it looks every 10 s with a dark screen, and the kernel gives a freed id out again.
pub(super) const AWAY: Duration = Duration::from_secs(12);

/// For a command that holds the media lock until the card is back: a reconcile in between fails.
pub(super) struct Away<'a> {
    root: &'a Root,
    /// The card was in the player.
    mounted: bool,
    /// What reconcile last did, once the service is asked for the card.
    before: Option<MediaRecord>,
    since: f64,
}

impl<'a> Away<'a> {
    pub(super) fn new(root: &'a Root) -> Away<'a> {
        Away {
            root,
            mounted: !mounts_at(root, SD).is_empty(),
            before: None,
            since: root.clock().monotonic(),
        }
    }

    /// From here on the service brings the card back when the command is killed: it gets the media
    /// lock once nobody works on the card.
    pub(super) fn ask(&mut self) -> Result<(), Failure> {
        if self.before.is_none() {
            self.before = Some(lifecycle(self.root));
            ask_for_admission(self.root)?;
        }
        Ok(())
    }

    /// `ask`, but a card that was not in the player stays out.
    pub(super) fn ask_if_mounted(&mut self) -> Result<(), Failure> {
        if self.mounted {
            self.ask()?;
        }
        Ok(())
    }

    /// `detach_for_change`; the time away counts from here.
    pub(super) fn detach(&mut self, state: &mut MediaRecord) -> Result<bool, Failure> {
        let detached = detach_for_change(self.root, state)?;
        self.since = self.root.clock().monotonic();
        Ok(detached)
    }

    /// After a change: keep the card away for as long as the player may not look.
    pub(super) fn wait(&self, tell: &mut dyn FnMut(&str)) {
        let clock = self.root.clock();
        let away = Duration::from_secs_f64((clock.monotonic() - self.since).max(0.0));
        let rest = AWAY.saturating_sub(away);
        if self.mounted && !rest.is_zero() {
            tell(&format!(
                "The card comes back in {} s, so that the player looks at it anew. Leave it in.",
                rest.as_secs_f64().ceil()
            ));
            clock.sleep(rest);
        }
    }

    /// Admit the card after the work (`state` is `Starting`), or as it was before when that failed.
    pub(super) fn back(self, state: &mut MediaRecord) -> Result<(), Failure> {
        let mount = || operation_locked(self.root, &runtime(self.root)?, "mount");
        if state.state_is("Starting") {
            let action = state.action.take();
            state.absorb(mount()?);
            state.action = action;
        } else if self.mounted && mounts_at(self.root, SD).is_empty() && mount().is_err() {
            return Ok(()); // the failure of the work is the answer
        }
        self.restore()
    }

    /// The card stays as it is: nothing is left to do for the service.
    pub(super) fn restore(&self) -> Result<(), Failure> {
        match &self.before {
            Some(before) => atomic_json(&self.root.path(LIFECYCLE), before, false),
            None => Ok(()),
        }
    }
}
