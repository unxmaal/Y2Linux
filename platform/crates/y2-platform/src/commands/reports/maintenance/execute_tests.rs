//! What a reset writes goes into the folder that was looked at.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::{commands::reports::media::owners::Owners, testing::Fixture};
use std::{
    fs,
    os::unix::fs::{symlink, MetadataExt},
};

const SESSION: &str = "/data/reborn/state/session.json";

#[test]
fn a_folder_swapped_after_it_was_opened_is_still_the_one_written() {
    let fixture = Fixture::new();
    fixture.put(SESSION, "own");
    fixture.put("/secret/session.json", "root's");
    let data = open_data(&fixture.root).unwrap();
    let (folder, name) = parent_fd(&data, SETTINGS).unwrap();
    let state = fixture.path("/data/reborn/state");
    fs::rename(&state, fixture.path("/data/reborn/moved")).unwrap();
    symlink(fixture.path("/secret"), &state).unwrap();
    write_into(&folder, &name, "new").unwrap();
    assert_eq!(fixture.read("/secret/session.json"), "root's");
    assert_eq!(fixture.read("/data/reborn/moved/session.json"), "new");
    let left = fs::read_dir(fixture.path("/data/reborn/moved")).unwrap();
    assert_eq!(left.count(), 1);
}

/// The folder open, its name, and the owner it has.
fn state_folder(fixture: &Fixture) -> (OwnedFd, String, (u32, u32)) {
    fixture.put(SESSION, "own");
    let data = open_data(&fixture.root).unwrap();
    let (folder, name) = parent_fd(&data, SETTINGS).unwrap();
    let meta = fs::metadata(fixture.path("/data/reborn/state")).unwrap();
    (folder, name, (meta.uid(), meta.gid()))
}

#[test]
fn the_folders_owner_is_given_before_the_file_has_its_name() {
    let fixture = Fixture::new();
    let (folder, name, owner) = state_folder(&fixture);
    let owners = Owners::expecting(owner, |_| None);
    write_into(&folder, &name, "new").unwrap();
    owners.has(&fixture, SESSION);
    assert_eq!(owners.count(), 1);
    assert_eq!(fixture.read(SESSION), "new");
}

#[test]
fn without_the_owner_the_old_settings_stay() {
    for error in [libc::EPERM, libc::EIO] {
        let fixture = Fixture::new();
        let (folder, name, owner) = state_folder(&fixture);
        let owners = Owners::expecting(owner, move |_| Some(error));
        let refused = write_into(&folder, &name, "new").unwrap_err();
        assert_eq!(refused.raw_os_error(), Some(error));
        assert_eq!(owners.count(), 1);
        assert_eq!(fixture.read(SESSION), "own");
        let left = fs::read_dir(fixture.path("/data/reborn/state")).unwrap();
        assert_eq!(left.count(), 1);
    }
}
