//! What the player asks of the platform (`y2p_contract::request`): a socket, one request for each
//! connection, answered with one line and then the output of its `y2-platform` command. A thread
//! blocks in `accept`, each connection has a thread of its own, and the daemon's loop has no part
//! in it. Nothing a client does ends a command, except `stop_download` a download.
// SPDX-License-Identifier: GPL-2.0-only
use super::process::{self, Child};
use crate::commands::power::unix;
use crate::reply::{atomic_json, At, Failure};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            fs::FileTypeExt,
            net::{UnixListener, UnixStream},
        },
    },
    process::ChildStdout,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    },
    thread,
    time::{Duration, Instant},
};
use y2p_contract::request::{Answer, Request, MAX_REQUEST, SOCKET};
use y2p_core::{power_identity::process_identity, sys, Root};

const PLATFORM: &str = "/usr/sbin/y2-platform";
/// Connections at once.
const CLIENTS: usize = 12;
/// A request that may take longer than this is a long one.
const LONG: Duration = Duration::from_secs(60);
/// The most output a command may have.
const OUTPUT: usize = 1024 * 1024;
/// One write: small enough to be one piece in the socket, whose timeout is for each piece.
const PIECE: usize = 16 * 1024;
/// Before the next try after a failed `accept`, or the next look at a command SIGKILL did not end.
const PAUSE: Duration = Duration::from_secs(1);

/// How long each step may take.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// The whole request.
    pub request: Duration,
    /// Writing the whole answer.
    pub answer: Duration,
    /// The end of the output once the command has ended; the end of a command after SIGKILL.
    pub output: Duration,
    pub command: fn(&Request) -> Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            request: Duration::from_secs(1),
            answer: Duration::from_secs(5),
            output: Duration::from_secs(2),
            command: Request::limit,
        }
    }
}

/// Listen, and serve from a thread of its own.
pub(super) fn start(_root: &Root, _limits: Limits) {}

/// Root's and the player's processes; `own` is the daemon's user.
fn admitted(_uid: u32, _own: u32) -> bool {
    todo!()
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod requests_tests;
