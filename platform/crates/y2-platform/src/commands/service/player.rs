//! `y2-platform player-start`: replaces itself with the player. With the image's mark the player is
//! user 991 and can never be root again; a step that fails ends the start instead.
// SPDX-License-Identifier: GPL-2.0-only
use crate::reply::Outcome;
use std::io;
use y2p_core::Root;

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

pub fn plan(_root: &Root) -> io::Result<&'static [Step]> {
    todo!()
}

pub fn carry_out(
    _steps: &[Step],
    _act: &mut dyn FnMut(Step) -> Result<(), String>,
) -> Result<(), Fault> {
    todo!()
}

pub fn act(_root: &Root, _step: Step) -> Result<(), String> {
    todo!()
}

pub fn drop_capabilities(_drop: &mut dyn FnMut(u32) -> io::Result<()>) -> io::Result<()> {
    todo!()
}

pub fn look_back(
    _root_again: &mut dyn FnMut() -> io::Result<()>,
    _status: &dyn Fn() -> io::Result<String>,
) -> Result<(), String> {
    todo!()
}

pub fn fatal(_fault: &Fault) -> String {
    todo!()
}

pub fn run(_root: &Root) -> Outcome {
    todo!()
}

#[cfg(test)]
#[path = "player_tests.rs"]
mod tests;
