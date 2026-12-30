//! Group `service`: `update`, `firmware`, `service-daemon` and `player-start`.
// SPDX-License-Identifier: GPL-2.0-only
pub(crate) mod daemon;
mod download;
mod image;
pub(crate) mod player;
mod process;
pub mod radiofw;
mod requests;
mod storage;
pub mod update;
mod usb;
mod wifi;

use super::Command;
use y2p_core::Root;

const UPDATE_ACTIONS: [&str; 14] = [
    "status",
    "check",
    "stage",
    "apply",
    "rollback",
    "cancel",
    "health-ack",
    "auto-check",
    "probe-recovery",
    "recovery-status",
    "source",
    "daily-on",
    "daily-yes",
    "daily-off",
];

/// The `time` command's record (clock and TLS readiness), as its fields.
fn time_status(root: &Root) -> super::time::Status {
    super::time::record(root)
}

/// `update <action>` with `--url URL`, `--package DIR`, `--sequence N` and `--source ID` as the parser's canonical
/// form gives them.
fn update_route(args: &[&str]) -> Option<Command> {
    let (action, rest) = args.split_first()?;
    if !UPDATE_ACTIONS.contains(action) {
        return None;
    }
    let (mut url, mut package, mut sequence, mut source) = (None, None, None, None);
    let mut rest = rest;
    let mut accept_loss = false;
    if let Some(at) = rest.iter().position(|option| *option == "--accept-loss") {
        if at + 1 != rest.len() {
            return None;
        }
        (accept_loss, rest) = (true, &rest[..at]);
    }
    while let [option, value, tail @ ..] = rest {
        match *option {
            "--url" if url.is_none() => url = Some(value.to_string()),
            "--package" if package.is_none() => package = Some(value.to_string()),
            "--sequence" if sequence.is_none() => sequence = Some(value.parse::<i64>().ok()?),
            "--source" if source.is_none() => source = Some(value.to_string()),
            _ => return None,
        }
        rest = tail;
    }
    if !rest.is_empty() {
        return None;
    }
    let action = action.to_string();
    Some(Box::new(move |root| {
        let (url, package, source) = (url.as_deref(), package.as_deref(), source.as_deref());
        let approval = update::Approval {
            sequence,
            accept_loss,
        };
        update::run_with(root, &action, url, package, approval, source)
    }))
}

/// The Rust implementation of these exact arguments, if this group has one.
pub fn route(args: &[&str]) -> Option<Command> {
    match args {
        ["service-daemon"] => Some(Box::new(daemon::serve)),
        ["player-start"] => Some(Box::new(player::run)),
        ["update", rest @ ..] => update_route(rest),
        ["firmware", action, path @ ..]
            if ["status", "scan", "install"].contains(action) && path.len() <= 1 =>
        {
            let (action, path) = (action.to_string(), path.first().map(|p| p.to_string()));
            Some(Box::new(move |root| {
                radiofw::run(root, &action, path.as_deref())
            }))
        }
        _ => None,
    }
}
