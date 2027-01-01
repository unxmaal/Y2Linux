//! The restart after an update gave up its health check: by itself, into the recovery that puts the
//! previous system back. Until then every sleep is refused.
// SPDX-License-Identifier: GPL-2.0-only
use super::{atomic_json, json, lock_held, restart_mode, rpc, Result, Root, Value};
use crate::commands::storage::media;
use serde::{Deserialize, Serialize};
use y2p_contract::sleep::{Awake, AwakeReason};
use y2p_core::{
    lenient::{self, BootId},
    mounts::mounts_at,
};

/// How long sound or work of the player may put the restart off.
const PLAYER_WAIT_S: f64 = 600.0;
/// How long a transfer or a repair that writes nothing may.
const STILL_WAIT_S: f64 = 300.0;
/// Held while a card or the internal storage is checked, repaired, formatted or reset.
const STORAGE_LOCKS: [&str; 3] = [
    "/run/y2/media.lock",
    "/run/y2/internal-media.lock",
    "/data/system/platform/.maintenance.lock",
];
/// The guard of the start (initramfs) reads its line: a wait that goes on is no start that hangs.
const WAIT: &str = "/run/y2/update-wait.json";

/// update-wait.json: written on each pass that waits, and only then. A restart that does not come
/// leaves it as it is, and the guard resets the player.
#[derive(Serialize, Deserialize, Default)]
#[serde(default)]
struct Wait {
    boot_id: BootId,
    #[serde(deserialize_with = "lenient::number")]
    monotonic_s: Option<f64>,
    /// Sectors written to the card and the internal storage, and when the number last changed.
    #[serde(deserialize_with = "lenient::integer")]
    sectors: Option<i64>,
    #[serde(deserialize_with = "lenient::number")]
    written_s: Option<f64>,
}

/// usb-transfer.json, as far as it matters here.
#[derive(Deserialize, Default)]
#[serde(default)]
struct Copying {
    boot_id: BootId,
    #[serde(deserialize_with = "lenient::is_true")]
    active: bool,
}

/// Sectors written since the start to every block device but the system's own (root, /data and the
/// disk they are on, which the logs write to).
fn sectors_written(root: &Root) -> i64 {
    let own: Vec<String> = ["/", "/data"]
        .iter()
        .flat_map(|path| mounts_at(root, path))
        .map(|mount| mount.device_id)
        .collect();
    let blocks = root.glob("/sys/class/block/mmcblk*");
    let text = |path: &std::path::Path| y2p_core::root::read(path, y2p_core::root::READ_LIMIT);
    let name = |path: &std::path::Path| {
        let name = path.file_name().unwrap_or_default();
        name.to_string_lossy().into_owned()
    };
    let system: Vec<String> = blocks
        .iter()
        .filter(|block| text(&block.join("dev")).is_some_and(|dev| own.contains(&dev)))
        .map(|block| name(block))
        .collect();
    blocks
        .iter()
        .filter(|block| {
            let name = name(block);
            let disk = format!("{name}p");
            !system
                .iter()
                .any(|own| *own == name || own.starts_with(&disk))
        })
        .filter_map(|block| {
            text(&block.join("stat"))?
                .split_whitespace()
                .nth(6)?
                .parse()
                .ok()
        })
        .fold(0, i64::saturating_add)
}

/// Whether a computer has the card or copies, or the player works on its storage. A cable alone is
/// none of it.
fn storage_in_use(root: &Root) -> bool {
    let copying: Copying = lenient::read(root.json_object("/run/y2/usb-transfer.json"));
    (copying.active && copying.boot_id.is(root.boot_id().as_deref()))
        || media::lend::on_computer(root)
        || media::player_writes(root)
        || STORAGE_LOCKS
            .iter()
            .any(|path| lock_held(root, &root.path(path)))
}

fn player_in_use(root: &Root) -> bool {
    let awake: Awake = lenient::read(root.json_object("/run/y2/awake.json"));
    matches!(awake.reason, Some(AwakeReason::Playing | AwakeReason::Busy))
}

/// One pass after the check gave up at `deadline` of this boot. The power daemon keeps one intent per
/// boot: a shutdown for the battery that is already on its way stays.
pub(super) fn go_back(root: &Root, deadline: f64) -> Result<Value> {
    restart(root, deadline, "RollbackPending")
}

/// The same restart, into the same update's second and last start.
pub(super) fn second_try(root: &Root, deadline: f64) -> Result<Value> {
    restart(root, deadline, "PendingHealth")
}

fn restart(root: &Root, deadline: f64, state: &str) -> Result<Value> {
    let (now, boot) = (root.clock().monotonic(), root.boot_id());
    let last: Wait = lenient::read(root.json_object(WAIT));
    let sectors = sectors_written(root);
    let still = last.boot_id.is(boot.as_deref()) && last.sectors == Some(sectors);
    let written = last.written_s.filter(|_| still).unwrap_or(now);
    let reason = if storage_in_use(root) && now - written < STILL_WAIT_S {
        "storage_in_use"
    } else if player_in_use(root) && now - deadline < PLAYER_WAIT_S {
        "player_in_use"
    } else {
        rpc(root, restart_mode(root))?;
        return Ok(json!({"state": state}));
    };
    let wait = Wait {
        boot_id: boot.into(),
        monotonic_s: Some(now),
        sectors: Some(sectors),
        written_s: Some(written),
    };
    atomic_json(&root.path(WAIT), &wait, false)?;
    Ok(json!({"state": state, "reason": reason}))
}
