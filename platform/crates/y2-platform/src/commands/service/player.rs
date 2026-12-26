//! `y2-platform player-start`: replaces itself with the player. With the image's mark the player is
//! user 991 and can never be root again; a step that fails ends the start instead.
// SPDX-License-Identifier: GPL-2.0-only
use crate::commands::power::unix::PLAYER;
use crate::reply::{Outcome, Reply};
use std::{
    io::{self, Write},
    os::unix::process::CommandExt,
    process::Command,
};
use y2p_core::{
    sys::{change_process, ProcessChange},
    Root,
};

/// There in an image whose player has a user of its own. Only that it exists counts.
pub const MARK: &str = "/etc/y2linux/player-user";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    Descriptors,
    RealtimeLimit,
    Capabilities,
    Groups,
    Group,
    User,
    NoNewPrivileges,
    LookBack,
    Program,
    /// The player as root, with everything it inherits: only without the mark.
    ProgramAsToday,
}

/// What ended the start: the step, and what it met.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fault {
    pub step: &'static str,
    pub error: String,
}

const AS_PLAYER: [Step; 9] = [
    Step::Descriptors,
    Step::RealtimeLimit,
    Step::Capabilities,
    Step::Groups,
    Step::Group,
    Step::User,
    Step::NoNewPrivileges,
    Step::LookBack,
    Step::Program,
];
const AS_TODAY: [Step; 1] = [Step::ProgramAsToday];

const PROGRAM: &str = "/usr/bin/reborn";
/// Its own, video, audio, input and render.
const GROUPS: [u32; 5] = [PLAYER, 28, 29, 992, 993];
/// All the player gets; what root was started with stays here.
const ENVIRONMENT: [(&str, &str); 4] = [
    ("HOME", "/data/reborn"),
    ("LOGNAME", "reborn"),
    ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
    ("USER", "reborn"),
];
/// The kernel keeps a set of capabilities in 64 bits.
const CAPABILITIES: u32 = 64;
const FAILED: u8 = 125;

impl Step {
    fn name(self) -> &'static str {
        match self {
            Step::Descriptors => "descriptors",
            Step::RealtimeLimit => "real-time limit",
            Step::Capabilities => "capabilities",
            Step::Groups => "groups",
            Step::Group => "group",
            Step::User => "user",
            Step::NoNewPrivileges => "no new privileges",
            Step::LookBack => "look back",
            Step::Program | Step::ProgramAsToday => "program",
        }
    }
}

/// The steps of this start. A link, a folder or anything else of the mark's name is the mark, and
/// only a name that is not there means none.
pub fn plan(root: &Root) -> io::Result<&'static [Step]> {
    match root.path(MARK).symlink_metadata() {
        Ok(_) => Ok(&AS_PLAYER),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(&AS_TODAY),
        Err(error) => Err(error),
    }
}

/// Each step by `act`; the first that fails is the last.
pub fn carry_out(
    steps: &[Step],
    act: &mut dyn FnMut(Step) -> Result<(), String>,
) -> Result<(), Fault> {
    for &step in steps {
        act(step).map_err(|error| Fault {
            step: step.name(),
            error,
        })?;
    }
    Ok(())
}

fn errno(error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(code) => format!("errno {code}"),
        None => error.kind().to_string(),
    }
}

/// One step for real. The two programs return only when they could not be started.
pub fn act(root: &Root, step: Step) -> Result<(), String> {
    let done = match step {
        Step::Descriptors => change_process(ProcessChange::CloseOnExec(3)),
        Step::RealtimeLimit => change_process(ProcessChange::RealtimeLimit(1)),
        Step::Capabilities => {
            drop_capabilities(&mut |number| change_process(ProcessChange::DropCapability(number)))
        }
        Step::Groups => change_process(ProcessChange::Groups(&GROUPS)),
        Step::Group => change_process(ProcessChange::Group(PLAYER)),
        Step::User => change_process(ProcessChange::User(PLAYER)),
        Step::NoNewPrivileges => change_process(ProcessChange::NoNewPrivileges),
        Step::LookBack => {
            return look_back(&mut || change_process(ProcessChange::BackToRoot), &|| {
                std::fs::read_to_string("/proc/thread-self/status")
            })
        }
        Step::Program => Err(Command::new(root.path(PROGRAM))
            .env_clear()
            .envs(ENVIRONMENT)
            .current_dir("/")
            .exec()),
        Step::ProgramAsToday => Err(Command::new(root.path(PROGRAM)).exec()),
    };
    done.map_err(|error| errno(&error))
}

/// Every capability from 0 up to the first number the kernel does not know.
pub fn drop_capabilities(drop: &mut dyn FnMut(u32) -> io::Result<()>) -> io::Result<()> {
    for number in 0..CAPABILITIES {
        match drop(number) {
            Err(error) if number > 0 && error.raw_os_error() == Some(libc::EINVAL) => break,
            other => other?,
        }
    }
    Ok(())
}

/// What the kernel says this process is now: the player, with nothing left of root.
pub fn look_back(
    root_again: &mut dyn FnMut() -> io::Result<()>,
    status: &dyn Fn() -> io::Result<String>,
) -> Result<(), String> {
    if root_again().is_ok() {
        return Err("root came back".into());
    }
    let status = status().map_err(|error| errno(&error))?;
    let ids = [PLAYER; 4].map(|id| id.to_string()).join(" ");
    let mut groups = GROUPS;
    groups.sort_unstable();
    let groups = groups.map(|id| id.to_string()).join(" ");
    let none = "0".repeat(CAPABILITIES as usize / 4);
    for (name, wanted) in [
        ("Uid", &*ids),
        ("Gid", &*ids),
        ("Groups", &*groups),
        ("CapInh", &*none),
        ("CapPrm", &*none),
        ("CapEff", &*none),
        ("CapBnd", &*none),
        ("CapAmb", &*none),
        ("NoNewPrivs", "1"),
    ] {
        let value = status
            .lines()
            .find_map(|line| line.strip_prefix(name)?.strip_prefix(':'))
            .ok_or_else(|| format!("no {name}"))?;
        let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
        if value != wanted {
            return Err(format!("{name} {value}"));
        }
    }
    Ok(())
}

/// The record the player writes last when it cannot go on. The failure screen shows its message;
/// the step is for the log and the report.
pub fn fatal(fault: &Fault) -> String {
    let message = if fault.step == Step::Program.name() {
        "The app cannot be started."
    } else {
        "The app has the wrong rights."
    };
    serde_json::json!({
        "details": {"error": fault.error, "step": fault.step},
        "event": "fatal", "level": "ERROR", "message": message, "reason": "other",
        "subsystem": "startup",
    })
    .to_string()
}

/// Returns only when the player did not start.
pub fn run(root: &Root) -> Outcome {
    let started = match plan(root) {
        Ok(steps) => carry_out(steps, &mut |step| act(root, step)),
        Err(error) => Err(Fault {
            step: "mark",
            error: errno(&error),
        }),
    };
    if let Err(fault) = started {
        let line = fatal(&fault) + "\n";
        let _ = io::stderr().write_all(line.as_bytes());
    }
    Ok(Reply {
        stdout: String::new(),
        code: FAILED,
    })
}

#[cfg(test)]
#[path = "player_tests.rs"]
mod tests;
