//! `media repair`: the owner repairs the card the player marked, after a copy of its tables.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::records::{MediaRecord, ReadOnly};
use super::super::sys::{maintenance, mkdir_io, statvfs, try_lock, wall_seconds};
use super::away::Away;
use super::check::{needs, ENDED, TOO_LARGE};
use super::window::sd_state;
use super::{candidates, cards_in_slot, milliseconds, prefix, runtime, Card, SD};
use crate::commands::power::published::{Battery, PowerState};
use crate::commands::storage::records::OnPlayer;
use crate::reply::{atomic_json, Failure};
use serde::Serialize;
use serde_json::Value;
use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Seek, SeekFrom, Write},
    os::{fd::AsFd, unix::fs::OpenOptionsExt},
    time::{Duration, Instant},
};
use y2p_core::py::strerror;
use y2p_core::{
    command,
    lenient::Shaped,
    mounts::mounts_at,
    storage_media::{repair_summary, tables_bytes},
    Root,
};

// ---------------------------------------------------------------------------
// Repair, started only by the owner on the card the player marked (mounted
// read-only after a failed check, or refused). Android's vold repairs every
// card before mounting it; here the owner decides, because a repair may
// shorten or remove the damaged files.

pub(super) const REPAIR_LAST: &str = "/data/system/platform/sd-repair-last.json";
const REPAIR_BACKUP: &str = "/data/system/platform/sd-repair";
pub(super) const REPAIR_BACKUP_MAX: u64 = 256 << 20; // the tables of a 512 GB FAT32 card at 32 KiB clusters ≈ 128 MiB
const REPAIR_DATA_RESERVE: u64 = 64 << 20; // Y2DATA keeps this much free after the copy
const REPAIR_MINIMUM_PERCENT: i64 = 30;
const REPAIR_SECONDS: f64 = 1800.0; // never kill a repair half way unless it hangs

/// What a repair takes beyond the clusters: 400 000 files.
const FILES_MEMORY: u64 = 64 << 20;
/// The reason when the player may not have the memory for the whole repair, or its check was ended.
const MAY_NOT_FINISH: &str = "repair_may_not_finish";

/// How long a killed repairer may take to end: it can wait in the kernel for the card.
pub(super) const ENDS_SECONDS: u32 = 30;
/// The reason while it has not. It holds the media lock, so nobody mounts the card.
const STILL_WORKS: &str = "repairer_still_in_progress";

fn repairer(filesystem: &str) -> Option<&'static [&'static str]> {
    Some(match filesystem {
        "vfat" => &["fsck.fat", "-a", "-w"],
        "exfat" => &["fsck.exfat", "-p"],
        "ext4" => &["e2fsck", "-p"],
        _ => return None,
    })
}

/// The card the player marked: mounted read-only by us after its check (the claim), or refused
/// and still inserted (the last operation record).
pub(super) fn marked_for_repair(root: &Root) -> Option<MediaRecord> {
    let (claim, mount) = sd_state(root);
    if mount.is_some() && ReadOnly::damaged(claim.read_only()) {
        return Some(claim);
    }
    if mounts_at(root, SD).is_empty() && MediaRecord::refused(root).is_some() {
        return Some(MediaRecord::last(root));
    }
    None
}

fn battery_allows_repair(root: &Root) -> Result<bool, Failure> {
    let power = PowerState::read(root);
    if !power.is_this_boot(root) {
        return Ok(false);
    }
    let battery = match &power.battery {
        Battery::Odd => return Err(Failure::value("power_battery_invalid")),
        battery => battery.reading(),
    };
    Ok(battery.charging_or_full() || battery.percent.is_some_and(|p| p >= REPAIR_MINIMUM_PERCENT))
}

/// Whether the repair can go to its end: one that is ended half way is worse than none.
fn memory_allows_repair(root: &Root, marked: &MediaRecord) -> bool {
    if let Some(Shaped::Is(check)) = &marked.filesystem_check {
        if [Some(ENDED), Some(TOO_LARGE)].contains(&check.reason.as_deref()) {
            return false;
        }
    }
    let available = root.read("/proc/meminfo").and_then(|text| {
        let line = text.lines().find(|l| l.starts_with("MemAvailable:"))?;
        line.split_whitespace().nth(1)?.parse::<u64>().ok()
    });
    let most = available.map_or(command::REPAIR_MEMORY, |kb| {
        command::REPAIR_MEMORY.min(kb.saturating_mul(1024))
    });
    let need = match (&marked.device, &marked.filesystem) {
        (Some(device), Some(filesystem)) => needs(root, device, filesystem),
        _ => None,
    };
    // `fsck.fat -a` holds half as much again as its check (measured 12 bytes for each cluster).
    need.is_none_or(|bytes| bytes + bytes / 2 + FILES_MEMORY <= most)
}

/// Up to `n` bytes, fewer only at the end of the file.
fn read_up_to(file: &mut File, n: usize) -> io::Result<Vec<u8>> {
    let mut buffer = Vec::with_capacity(n);
    file.take(n as u64).read_to_end(&mut buffer)?;
    Ok(buffer)
}

/// The copy of a card's tables taken before its repair (`backup` of the repair record).
#[derive(Clone, Debug, Serialize)]
pub(crate) struct Backup {
    saved: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    bytes: Option<u64>,
    /// Below the root, relative.
    #[serde(skip_serializing_if = "Option::is_none")]
    file: Option<String>,
}

impl Backup {
    fn skipped(reason: impl Into<String>, bytes: Option<u64>) -> Backup {
        Backup {
            saved: false,
            reason: Some(reason.into()),
            bytes,
            file: None,
        }
    }
}

/// Copy of the card's tables before the repair, for support: the newest one only. Directory
/// contents the repair changes are not in it.
fn save_tables(root: &Root, card: &Card) -> Backup {
    let filesystem = card.filesystem;
    let directory = root.path(REPAIR_BACKUP);
    let attempt = || -> io::Result<Backup> {
        let mut device = File::open(root.path(&card.device))?;
        let boot = read_up_to(&mut device, 512)?;
        let Some(size) = tables_bytes(&boot, filesystem) else {
            return Ok(Backup::skipped(format!("no_tables_for_{filesystem}"), None));
        };
        if size > REPAIR_BACKUP_MAX {
            return Ok(Backup::skipped("tables_too_large", Some(size)));
        }
        mkdir_io(&directory, 0o700)?;
        let space = statvfs(&directory)?;
        if space.available() < size + REPAIR_DATA_RESERVE {
            return Ok(Backup::skipped("no_space", Some(size)));
        }
        for old in fs::read_dir(&directory)?.flatten() {
            if old.file_name().to_string_lossy().ends_with(".img") {
                fs::remove_file(old.path())?;
            }
        }
        let target = directory.join(format!("{}.img", prefix(card.id())));
        device.seek(SeekFrom::Start(0))?;
        let mut out = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&target)?;
        let mut left = size;
        while left > 0 {
            let chunk = read_up_to(&mut device, left.min(1 << 20) as usize)?;
            if chunk.is_empty() {
                return Err(io::Error::other("short_read"));
            }
            out.write_all(&chunk)?;
            left -= chunk.len() as u64;
        }
        out.sync_all()?;
        let relative = target
            .strip_prefix(root.path("/"))
            .unwrap_or(&target)
            .to_string_lossy()
            .into_owned();
        Ok(Backup {
            saved: true,
            reason: None,
            bytes: Some(size),
            file: Some(relative),
        })
    };
    attempt().unwrap_or_else(|error| {
        let reason: String = strerror(&error).chars().take(40).collect();
        Backup::skipped(format!("copy_failed:{reason}"), None)
    })
}

/// One repair run (`repair` of the printed record, and part of sd-repair-last.json).
#[derive(Clone, Debug, Serialize)]
pub(crate) struct RepairRun {
    ok: bool,
    reason: Option<String>,
    changed: Value,
    backup: Backup,
    elapsed_ms: u64,
}

/// sd-repair-last.json: the newest repair, for support; card prefix and counts, never names.
#[derive(Serialize)]
struct RepairRecord {
    schema: u8,
    time: i64,
    boot_id: Option<String>,
    card: String,
    filesystem: &'static str,
    findings_before: Option<Vec<String>>,
    #[serde(flatten)]
    run: RepairRun,
}

/// Owner command: repair the marked card, then admit it again.
pub fn repair(root: &Root) -> Result<MediaRecord, Failure> {
    repair_with(root, &mut |line| eprintln!("{line}"))
}

/// `repair` with the owner told by `tell`.
pub(super) fn repair_with(root: &Root, tell: &mut dyn FnMut(&str)) -> Result<MediaRecord, Failure> {
    let mut state = MediaRecord::begin(root, "repair");
    if super::lend::on_computer(root) {
        return Ok(super::refused(state));
    }
    let _lease = maintenance(root)?;
    let runtime = runtime(root)?;
    let Some(lock) = try_lock(&runtime.join("media.lock"))? else {
        state.set_state("Failed", Some("media_operation_in_progress"));
        return Ok(state);
    };
    let mut away = Away::new(root);
    let (record, changed) = repaired(root, &mut state, &mut away, &lock)?;
    if let Some(record) = record {
        let _ = atomic_json(&root.path(REPAIR_LAST), &record, true);
    }
    if state.reason.as_deref() == Some(STILL_WORKS) {
        return Ok(state); // the service brings the card back
    }
    if changed {
        away.wait(tell);
    }
    // Admission after the repair: a clean check mounts it read-write.
    away.back(&mut state)?;
    Ok(state)
}

/// Whether a killed program ended in time. `fsck.fat` does not hold the card exclusively: a mount
/// would succeed beside its last write.
pub(super) fn ends(root: &Root, mut living: Box<dyn command::Living>) -> bool {
    for _ in 0..ENDS_SECONDS * 10 {
        if living.gone() {
            return true;
        }
        root.clock().sleep(Duration::from_millis(100));
    }
    living.gone()
}

/// Whether the repairer changed the card. Once it started only 0 tells that it did not: `e2fsck`
/// and `fsck.exfat` may have corrected something before they end with 4 or are killed.
fn changes(result: &command::Outcome, exit: Option<i32>) -> bool {
    exit != Some(0) && result.reason.as_deref() != Some("command_unavailable")
}

/// The repair: its record once the repairer ran, and whether that changed the card. `state` stays
/// `Starting` when the card can be admitted.
fn repaired(
    root: &Root,
    state: &mut MediaRecord,
    away: &mut Away,
    lock: &File,
) -> Result<(Option<RepairRecord>, bool), Failure> {
    let (time, boot_id) = (wall_seconds(), root.boot_id());
    let Some(before) = marked_for_repair(root) else {
        state.set_state("Failed", Some("card_not_marked_for_repair"));
        return Ok((None, false));
    };
    if !battery_allows_repair(root)? {
        state.set_state("Failed", Some("repair_needs_charger_or_battery"));
        return Ok((None, false));
    }
    if !memory_allows_repair(root, &before) {
        state.set_state("Failed", Some(MAY_NOT_FINISH));
        return Ok((None, false));
    }
    // An identity or check that cannot be read stops here, before the card is detached.
    let identity = before.identity_id()?.map(str::to_owned);
    let findings_before = before.findings()?;
    let seen = cards_in_slot(root);
    away.ask_if_mounted()?;
    if !away.detach(state)? {
        return Ok((None, false));
    }
    let available = candidates(root);
    let card = match &available[..] {
        [card] if identity.as_deref() == Some(card.id()) => card,
        _ => {
            state.set_state("Failed", Some("card_changed"));
            return Ok((None, false));
        }
    };
    let Some(repairer) = repairer(card.filesystem) else {
        state.set_state("Failed", Some("filesystem_not_repairable"));
        return Ok((None, false));
    };
    let backup = save_tables(root, card);
    if cards_in_slot(root) != seen {
        state.set_state("Failed", Some("card_changed"));
        return Ok((None, false));
    }
    let started = Instant::now();
    let mut argv = repairer.to_vec();
    argv.push(&card.device);
    let command::Written {
        outcome: result,
        exit,
        living,
    } = command::run_writer(root, &argv, REPAIR_SECONDS, 1 << 20, lock.as_fd());
    let run = RepairRun {
        ok: result.ok,
        reason: result.reason.clone(),
        changed: repair_summary(result.output.as_deref()),
        backup,
        elapsed_ms: milliseconds(started),
    };
    state.repair = serde_json::to_value(&run).ok();
    if result.reason.as_deref() == Some("command_timeout") {
        state.set_state("Failed", Some("repair_timed_out"));
    }
    if living.is_some_and(|living| !ends(root, living)) {
        state.set_state("Failed", Some(STILL_WORKS));
    }
    let record = RepairRecord {
        schema: 1,
        time,
        boot_id,
        card: prefix(identity.as_deref().unwrap_or_default()),
        filesystem: card.filesystem,
        findings_before,
        run,
    };
    Ok((Some(record), changes(&result, exit)))
}
