//! The power socket's requests: one line from one client, root or the player's user (a `shutdown`
//! client, Reborn's request or its acknowledgement), one line back.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::{
    coordinator::{Coordinator, Intent},
    unix,
};
use crate::reply::Failure;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::{
    os::unix::net::UnixStream,
    time::{Duration, Instant},
};
use y2p_core::{json::dumps, lenient};

const REQUEST_LIMIT: usize = 2048;
/// How long one client's whole request may take.
const REQUEST_TIME: Duration = Duration::from_millis(400);
/// How long one read of it, or one write of the answer, may wait.
const STEP_TIME: Duration = Duration::from_millis(200);

/// One request on the power socket.
enum Request {
    /// Reborn's answer to a pending intent (its id and outcome when they are texts).
    Ack {
        id: Option<String>,
        outcome: Option<String>,
    },
    /// A transition (`shutdown` or Reborn); the reason defaults to `user`.
    Transition {
        action: Option<String>,
        reason: Option<String>,
    },
}

/// A request line's fields: texts where it has texts (`Some(None)`: there, but no text).
#[derive(Deserialize, Default)]
#[serde(default)]
struct Line {
    #[serde(deserialize_with = "lenient::text")]
    operation: Option<String>,
    #[serde(deserialize_with = "text_there")]
    id: Option<Option<String>>,
    #[serde(deserialize_with = "text_there")]
    outcome: Option<Option<String>>,
    #[serde(deserialize_with = "lenient::text")]
    action: Option<String>,
    #[serde(deserialize_with = "text_there")]
    reason: Option<Option<String>>,
}

fn text_there<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Option<String>>, D::Error> {
    lenient::text(deserializer).map(Some)
}

impl Request {
    /// The request's fields, or why it is none: `invalid_request` for no object,
    /// `missing_<field>` for a field it lacks.
    fn of(request: Value) -> Result<Request, String> {
        let Value::Object(request) = request else {
            return Err("invalid_request".to_owned());
        };
        let line: Line = lenient::read(request);
        if line.operation.as_deref() == Some("ack") {
            let id = line.id.ok_or("missing_id")?;
            let outcome = line.outcome.ok_or("missing_outcome")?;
            return Ok(Request::Ack { id, outcome });
        }
        Ok(Request::Transition {
            action: line.action,
            reason: line.reason.unwrap_or_else(|| Some("user".into())),
        })
    }
}

/// What becomes of a request of the user `uid`; `None`: it may ask for nothing.
fn admitted(uid: u32) -> Option<fn(Request) -> Result<Request, String>> {
    match uid {
        0 => Some(Ok),
        unix::PLAYER => Some(|request| match request {
            Request::Ack { .. } => Ok(request),
            Request::Transition { action, .. }
                if matches!(action.as_deref(), Some("poweroff" | "reboot")) =>
            {
                Ok(Request::Transition {
                    action,
                    reason: Some("user".into()),
                })
            }
            Request::Transition { .. } => Err("invalid_shutdown_request".into()),
        }),
        _ => None,
    }
}

/// One request line from one client; the answer is one line, `{"ok": true, "result": intent}` or
/// `{"ok": false, "error": str(error)}`.
pub(super) fn serve_client(client: UnixStream, coordinator: &mut Coordinator) {
    let peer = unix::peer(&client);
    serve(client, peer, coordinator);
}

/// [`serve_client`] for a client that is `peer` (pid, uid).
fn serve(mut client: UnixStream, peer: Result<(i64, u32), Failure>, coordinator: &mut Coordinator) {
    let answer = match handle(&mut client, peer, coordinator) {
        Ok(intent) => Answer {
            ok: true,
            result: Some(intent),
            error: None,
        },
        Err(error) => Answer {
            ok: false,
            result: None,
            error: Some(error),
        },
    };
    if let Ok(text) = dumps(&answer) {
        let _ = unix::send_all(&mut client, (text + "\n").as_bytes());
    }
}

/// The socket's answer line.
#[derive(Serialize)]
struct Answer {
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    result: Option<Intent>,
    #[serde(skip_serializing_if = "Option::is_none")]
    error: Option<String>,
}

/// The request's result, or its error text (the socket's answers keep the texts they had, e.g.
/// `'list' object has no attribute 'get'`: callers log them).
fn handle(
    client: &mut UnixStream,
    peer: Result<(i64, u32), Failure>,
    coordinator: &mut Coordinator,
) -> Result<Intent, String> {
    let end = Instant::now() + REQUEST_TIME;
    unix::timeouts(client, STEP_TIME).map_err(|e| e.message())?;
    let (pid, uid) = peer.map_err(|e| e.message())?;
    let admit = admitted(uid).ok_or("owner_privilege_required")?;
    let mut data = Vec::new();
    while !data.contains(&b'\n') {
        let mut part = [0u8; REQUEST_LIMIT + 1];
        let n = unix::recv_until(client, &mut part, end.min(Instant::now() + STEP_TIME))
            .map_err(|e| e.message())?;
        if n == 0 || data.len() + n > REQUEST_LIMIT {
            return Err("invalid_power_request".into());
        }
        data.extend_from_slice(&part[..n]);
    }
    // Accepted difference: text that is not JSON is refused with serde's message, not json's.
    let request = serde_json::from_slice::<Value>(&data).map_err(|e| e.to_string())?;
    match admit(Request::of(request)?)? {
        Request::Ack { id, outcome } => coordinator.ack(id.as_deref(), pid, outcome.as_deref()),
        Request::Transition { action, reason } => {
            coordinator.request(action.as_deref(), reason.as_deref(), 10)
        }
    }
    .map_err(|e| e.message())
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod requests_tests;
