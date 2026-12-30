//! The restart after an update gave up its health check: by itself, into the recovery that puts the
//! previous system back. Until then every sleep is refused.
// SPDX-License-Identifier: GPL-2.0-only
use super::{json, lock_held, restart_mode, restore_health_debug, rpc, Result, Root, Value};
use crate::commands::storage::media;
use crate::commands::suspend::admission::usb_host_configured;
use y2p_contract::sleep::{Awake, AwakeReason};
use y2p_core::lenient;

/// How long sound or work of the player may put the restart off.
const PLAYER_WAIT_S: f64 = 600.0;
/// Held while a card or the internal storage is checked, repaired, formatted or reset.
const STORAGE_LOCKS: [&str; 3] = [
    "/run/y2/media.lock",
    "/run/y2/internal-media.lock",
    "/data/system/platform/.maintenance.lock",
];

/// Why the restart waits, `waited` seconds after the check gave up; `None`: now.
fn held(root: &Root, waited: f64) -> Option<&'static str> {
    if usb_host_configured(root) || media::lend::on_computer(root) {
        return Some("computer_connected");
    }
    let locked = |path: &&str| lock_held(root, &root.path(path));
    if STORAGE_LOCKS.iter().any(|path| locked(&path)) || media::writing(root) {
        return Some("storage_in_use");
    }
    let awake: Awake = lenient::read(root.json_object("/run/y2/awake.json"));
    let in_use = matches!(awake.reason, Some(AwakeReason::Playing | AwakeReason::Busy));
    (in_use && waited < PLAYER_WAIT_S).then_some("player_in_use")
}

/// One pass after the check gave up at `deadline` of this boot. The power daemon keeps one intent per
/// boot: a shutdown for the battery that is already on its way stays.
pub(super) fn go_back(root: &Root, deadline: f64) -> Result<Value> {
    // The guard of the start would reset the player in the middle of a song or a write.
    restore_health_debug(root);
    if let Some(reason) = held(root, root.clock().monotonic() - deadline) {
        return Ok(json!({"state": "RollbackPending", "reason": reason}));
    }
    rpc(root, restart_mode(root))?;
    Ok(json!({"state": "RollbackPending"}))
}
