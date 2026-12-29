//! One request to the session daemon (`/run/y2/session.sock`), for `app open`, `close` and `home`.
// SPDX-License-Identifier: GPL-2.0-only
use super::{server, Reason};
use crate::commands::power::unix;
use serde_json::json;
use std::time::Duration;
use y2p_core::Root;

pub const NO_SESSION: &str = "no_session";
const TIMEOUT: Duration = Duration::from_secs(5);

pub fn ask(root: &Root, op: &str, id: Option<&str>) -> Result<(), Reason> {
    let mut stream =
        unix::connect(&root.path(server::SOCKET), TIMEOUT).map_err(|_| NO_SESSION.to_owned())?;
    let request = json!({"op": op, "id": id}).to_string() + "\n";
    unix::send_all(&mut stream, request.as_bytes()).map_err(|e| e.message())?;
    let mut answer = Vec::new();
    while !answer.contains(&b'\n') {
        let mut part = [0u8; 1024];
        let n = unix::recv(&mut stream, &mut part).map_err(|e| e.message())?;
        if n == 0 || answer.len() + n > server::LINE_LIMIT {
            return Err("no_answer".into());
        }
        answer.extend_from_slice(&part[..n]);
    }
    let answer: server::Answer = serde_json::from_slice(&answer).map_err(|_| "no_answer")?;
    if answer.ok {
        return Ok(());
    }
    Err(answer.reason.unwrap_or_else(|| "refused".into()))
}
