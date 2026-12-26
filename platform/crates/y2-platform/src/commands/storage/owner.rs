//! `y2-platform data-owner repair player|music`: the player's own files, and the music, belong to the
//! player's user. Stubs only.
// SPDX-License-Identifier: GPL-2.0-only
#![allow(dead_code, unused_imports)]
use crate::reply::{Outcome, Reply};
use serde::Serialize;
use std::{
    collections::HashSet,
    io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::Duration,
};
use y2p_core::{
    sys::{self, Stat},
    Root,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tree {
    Player,
    Music,
}

impl Tree {
    fn tops(self) -> &'static [&'static str] {
        todo!()
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub needed: Duration,
    pub rest: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum State {
    Ready,
    Incomplete,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Left {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub state: State,
    pub seen: usize,
    pub changed: usize,
    pub left: Vec<Left>,
}

pub fn run(_root: &Root, _tree: Tree) -> Outcome {
    todo!()
}

type Change<'a> = &'a mut dyn FnMut(BorrowedFd<'_>) -> io::Result<()>;

pub struct Repair<'a> {
    change: Change<'a>,
    device: u64,
}

impl<'a> Repair<'a> {
    pub fn new(_: Tree, _: Limits, _: (u32, u32), _: Change<'a>) -> Repair<'a> {
        todo!()
    }

    pub fn run(self, _root: &Root) -> Report {
        todo!()
    }

    fn report(self) -> Report {
        todo!()
    }

    fn open(&mut self, _root: &Root, _top: &str) -> io::Result<bool> {
        todo!()
    }

    fn walk(&mut self) {
        todo!()
    }
}

fn kind(_stat: &Stat) -> &'static str {
    todo!()
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod owner_tests;
