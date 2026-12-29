//! The program in front (`/run/y2/front.json`, written by the session daemon): whom sleep, shutdown,
//! the update health check and `status --reborn` talk to. A record whose process is gone (another start
//! time under the same pid) names no program.
// SPDX-License-Identifier: GPL-2.0-only
use crate::{power_text::python_split, root::parse_int, Root};
pub use y2p_contract::power::ProcessIdentity;
pub use y2p_contract::programs::Front;

pub const RECORD: &str = "/run/y2/front.json";

/// The live process `pid` with its start time in clock ticks (stat field 22).
pub fn live(root: &Root, pid: i64) -> Option<ProcessIdentity> {
    if pid <= 1 {
        return None;
    }
    let value = root.read(&format!("/proc/{pid}/stat"))?;
    let (_, tail) = value.rsplit_once(") ")?;
    Some(ProcessIdentity {
        pid,
        start_ticks: parse_int(python_split(tail).get(19)?)?,
    })
}

/// The record, whether or not its program still runs.
pub fn record(root: &Root) -> Option<Front> {
    serde_json::from_value(root.json(RECORD)?).ok()
}

fn still(root: &Root, identity: ProcessIdentity) -> Option<ProcessIdentity> {
    live(root, identity.pid).filter(|now| *now == identity)
}

/// The program in front, while it runs.
pub fn program(root: &Root) -> Option<ProcessIdentity> {
    still(root, record(root)?.program)
}

/// Whose acknowledgement a shutdown waits for.
pub fn client(root: &Root) -> Option<ProcessIdentity> {
    still(root, record(root)?.client)
}

/// The session daemon that wrote the record.
pub fn session(root: &Root) -> Option<ProcessIdentity> {
    still(root, record(root)?.session)
}

/// The socket that answers for the program in front.
pub fn control(root: &Root) -> Option<String> {
    record(root).map(|front| front.control)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::root::tests::tempdir::Dir;
    use std::fs;

    #[test]
    fn only_a_living_program_is_in_front() {
        let dir = Dir::new();
        let root = Root::new(dir.path());
        let put = |name: &str, text: &str| {
            let path = root.path(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, text).unwrap();
        };
        let stat = "77 (a) b) S 1 77 77 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 3 0 4242 1000 50";
        put("/proc/77/stat", stat);
        let front = |ticks: i64| {
            let who = |pid: i64, ticks: i64| serde_json::json!({"pid": pid, "start_ticks": ticks});
            serde_json::json!({"schema": 1, "id": "hello", "role": "home",
                "exec": "/x", "program": who(77, ticks), "client": who(78, 1),
                "session": who(77, 4242), "control": "/run/y2/session.sock"})
            .to_string()
        };
        assert_eq!(program(&root), None);
        put(RECORD, &front(4242));
        assert_eq!(program(&root).map(|p| p.pid), Some(77));
        assert_eq!(client(&root), None, "no such process");
        assert_eq!(control(&root).as_deref(), Some("/run/y2/session.sock"));
        put(RECORD, &front(4243));
        assert_eq!(program(&root), None, "a reused pid");
        put(RECORD, "{}");
        assert_eq!(control(&root), None, "no record");
    }
}
