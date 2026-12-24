//! `product-sleep-guard.json`: the kernel attempts of this image that are still unproven, counted in
//! a row (`rules::ladder` says when the next one may come). The count is on Y2DATA before the kernel
//! is entered, so a player that hangs there keeps it.
// SPDX-License-Identifier: GPL-2.0-only
use super::receipt::{ProductState, Receipt};
use super::{rules, wall, E};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::Path;
use y2p_core::{lenient, Root};

pub const GUARD: &str = "/data/system/platform/product-sleep-guard.json";

/// The image a sleep attempt ran on (`identity` of the guard): the build, Reborn's source and the
/// kernel.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Identity {
    #[serde(deserialize_with = "lenient::text")]
    build_id: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    build_git_commit: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    reborn_source_commit: Option<String>,
    #[serde(deserialize_with = "lenient::text")]
    kernel: Option<String>,
}

pub fn identity(root: &Root) -> Identity {
    let versions = crate::commands::versions(root).unwrap_or_default();
    Identity {
        build_id: versions.build_id,
        build_git_commit: versions.build_git_commit,
        reborn_source_commit: versions.reborn_source_commit,
        kernel: root.read("/proc/sys/kernel/osrelease"),
    }
}

/// The guard as stored. Only `pending` with `kernel_entry` quarantines the image; an older build reads
/// just these two and refuses.
#[derive(Serialize)]
struct Record {
    identity: Identity,
    pending: bool,
    kernel_entry: bool,
    /// The boot of the last attempt.
    boot_id: Option<String>,
    updated: f64,
    #[serde(flatten)]
    unproven: Option<Count>,
}

#[derive(Serialize)]
struct Count {
    attempts: u64,
    rebooted: bool,
    wait_boot_id: Option<String>,
    not_before_ns: Option<u64>,
}

/// The guard as read back.
#[derive(Deserialize, Default)]
#[serde(default)]
struct GuardRead {
    identity: Identity,
    #[serde(deserialize_with = "lenient::truthy")]
    pending: bool,
    /// Missing in a record of 12, which counts as one that reached the kernel.
    #[serde(deserialize_with = "flag")]
    kernel_entry: Option<bool>,
    #[serde(deserialize_with = "lenient::text")]
    boot_id: Option<String>,
    #[serde(deserialize_with = "lenient::number")]
    updated: Option<f64>,
    /// Missing in a record without the count: one attempt.
    #[serde(deserialize_with = "lenient::count")]
    attempts: Option<u64>,
    #[serde(deserialize_with = "lenient::truthy")]
    rebooted: bool,
    #[serde(deserialize_with = "lenient::text")]
    wait_boot_id: Option<String>,
    #[serde(deserialize_with = "lenient::count")]
    not_before_ns: Option<u64>,
}

fn flag<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<bool>, D::Error> {
    lenient::truthy(deserializer).map(Some)
}

/// The unproven attempts on this image.
#[derive(Clone, Debug, PartialEq)]
pub struct Unproven {
    attempts: u64,
    rebooted: bool,
    boot_id: Option<String>,
    updated: f64,
    wait_boot_id: Option<String>,
    not_before_ns: Option<u64>,
}

fn this_boot(root: &Root, boot: Option<&str>) -> bool {
    boot.is_some() && boot == root.boot_id().as_deref()
}

/// The unproven attempts the guard names; none for another image. A guard that is there and is no
/// record (cut by a power loss) is one attempt that another boot followed.
pub fn unproven(root: &Root) -> Option<Unproven> {
    let stored = match root.json(GUARD) {
        Some(Value::Object(map)) => lenient::read::<GuardRead>(map),
        _ if root.path(GUARD).try_exists().unwrap_or(true) => {
            return Some(Unproven {
                attempts: 1,
                rebooted: true,
                boot_id: None,
                updated: 0.0,
                wait_boot_id: None,
                not_before_ns: None,
            })
        }
        _ => return None,
    };
    let quarantined = stored.pending && stored.kernel_entry.unwrap_or(true);
    (quarantined && stored.identity == identity(root)).then(|| Unproven {
        attempts: stored.attempts.unwrap_or(1).max(1),
        rebooted: stored.rebooted || !this_boot(root, stored.boot_id.as_deref()),
        boot_id: stored.boot_id,
        updated: stored.updated.unwrap_or(0.0),
        wait_boot_id: stored.wait_boot_id,
        not_before_ns: stored.not_before_ns,
    })
}

/// The attempts as the rules take them.
pub fn facts(root: &Root) -> Option<rules::Unproven> {
    let unproven = unproven(root)?;
    let waits_here = this_boot(root, unproven.wait_boot_id.as_deref());
    Some(rules::Unproven {
        attempts: unproven.attempts,
        rebooted: unproven.rebooted,
        not_before_ns: unproven.not_before_ns.filter(|_| waits_here),
        trial: trial(root, unproven.updated),
    })
}

/// A clean, explicit owner trial on this image since the attempt (a receipt that does not read
/// recovers nothing).
fn trial(root: &Root, since: f64) -> bool {
    Receipt::read(root).is_ok_and(|receipt| {
        receipt.mode.as_deref() != Some("product")
            && receipt.product().is_some_and(|p| {
                p.state_is(ProductState::Restored)
                    && p.kernel_completed
                    && p.same_boot == Some(true)
            })
            && receipt.current_boot_id == root.boot_id()
            && receipt.updated.unwrap_or(0.0) > since
    })
}

fn write(root: &Root, record: &Record) -> Result<(), E> {
    let path = root.path(GUARD);
    E::private_directory(path.parent().unwrap_or(Path::new("/")))?;
    E::atomic_json(&path, record, true)
}

fn plain(root: &Root, pending: bool) -> Result<(), E> {
    let record = Record {
        identity: identity(root),
        pending,
        kernel_entry: false,
        boot_id: root.boot_id(),
        updated: wall(),
        unproven: None,
    };
    write(root, &record)
}

fn keep(root: &Root, unproven: Unproven) -> Result<(), E> {
    let record = Record {
        identity: identity(root),
        pending: true,
        kernel_entry: true,
        boot_id: unproven.boot_id,
        updated: unproven.updated,
        unproven: Some(Count {
            attempts: unproven.attempts,
            rebooted: unproven.rebooted,
            wait_boot_id: unproven.wait_boot_id,
            not_before_ns: unproven.not_before_ns,
        }),
    };
    write(root, &record)
}

/// Nothing is unproven on this image.
pub fn clear(root: &Root) -> Result<(), E> {
    plain(root, false)
}

/// A sleep prepares; the kernel is not entered yet. Attempts still unproven stay as they are.
pub fn preparing(root: &Root, prior: Option<&Unproven>) -> Result<(), E> {
    match prior {
        Some(_) => Ok(()),
        None => plain(root, true),
    }
}

/// The kernel is entered next: one attempt more than before this sleep, however often it re-enters.
pub fn entering(root: &Root, prior: Option<&Unproven>) -> Result<(), E> {
    let attempt = Unproven {
        attempts: prior.map_or(0, |p| p.attempts).saturating_add(1),
        rebooted: prior.is_some_and(|p| p.rebooted),
        boot_id: root.boot_id(),
        updated: wall(),
        wait_boot_id: None,
        not_before_ns: None,
    };
    keep(root, attempt)
}

/// This sleep proved nothing either way: the attempts before it stand.
pub fn undone(root: &Root, prior: Option<&Unproven>) -> Result<(), E> {
    match prior {
        Some(prior) => keep(root, prior.clone()),
        None => clear(root),
    }
}

/// Start the wait before the next attempt, if one is still to come.
pub fn start_wait(root: &Root) -> Result<(), E> {
    let (Some(attempts), Some(facts)) = (unproven(root), facts(root)) else {
        return Ok(());
    };
    let rules::Ladder::Wait { until_ns, .. } = rules::ladder(&facts, root.clock().boottime_ns())
    else {
        return Ok(());
    };
    let waiting = Unproven {
        wait_boot_id: root.boot_id(),
        not_before_ns: Some(until_ns),
        ..attempts
    };
    keep(root, waiting)
}
