//! A program that talks to strangers: a user of its own without anything of root's, in a view of the
//! file system that holds the system, read only, and the folders it is given. No card, no music.
// SPDX-License-Identifier: GPL-2.0-only
use crate::commands::service::player::drop_capabilities;
use std::{ffi::CString, io};
use y2p_core::sys::{change_process, ProcessChange};

/// Where the view is put together; only the program itself ever sees it filled.
const VIEW: &str = "/run/y2/view";

pub struct Alone {
    user: u32,
    folders: Vec<(CString, CString)>,
}

impl Alone {
    #[cfg_attr(not(test), expect(dead_code))] // The tailnet daemon is the first user.
    /// With no folders it keeps the common view.
    pub fn new(user: u32, folders: &[&str]) -> io::Result<Alone> {
        if !folders.is_empty() {
            std::fs::create_dir_all(VIEW)?;
        }
        let pair = |name: &&str| Ok((CString::new(*name)?, CString::new(format!("{VIEW}{name}"))?));
        let folders = folders.iter().map(pair).collect::<io::Result<_>>()?;
        Ok(Alone { user, folders })
    }

    /// Between fork and exec: plain system calls, no memory taken.
    pub fn enter(&self) -> io::Result<()> {
        if !self.folders.is_empty() {
            self.view()?;
        }
        drop_capabilities(&mut |number| change_process(ProcessChange::DropCapability(number)))?;
        change_process(ProcessChange::Groups(&[]))?;
        change_process(ProcessChange::Group(self.user))?;
        change_process(ProcessChange::User(self.user))?;
        change_process(ProcessChange::NoNewPrivileges)
    }

    /// The system read only, empty `run` and `data`, and in them the folders given.
    fn view(&self) -> io::Result<()> {
        change_process(ProcessChange::OwnMounts)?;
        change_process(ProcessChange::ApartMounts)?;
        change_process(ProcessChange::Bind(c"/", c"/run/y2/view"))?;
        change_process(ProcessChange::ReadOnly(c"/run/y2/view"))?;
        change_process(ProcessChange::Folder(c"/run/y2/view"))?;
        change_process(ProcessChange::Empty(c"run"))?;
        change_process(ProcessChange::Empty(c"data"))?;
        change_process(ProcessChange::Mask(0o022))?;
        for (from, to) in &self.folders {
            // The system has some of them.
            let _ = change_process(ProcessChange::NewFolder(to));
            change_process(ProcessChange::Bind(from, to))?;
        }
        change_process(ProcessChange::RootHere)?;
        // A card can be taken out while the program runs.
        change_process(ProcessChange::DropOldRoot)?;
        change_process(ProcessChange::Folder(c"/"))
    }
}

#[cfg(test)]
#[path = "alone_tests.rs"]
mod tests;
