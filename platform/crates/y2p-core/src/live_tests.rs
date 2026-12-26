//! Live states are written on change only, with fixed modes and only under plain names.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::{record, root::tests::tempdir::Dir};
use serde_json::json;
use std::{
    fs::{self, File, Permissions},
    os::unix::fs::{chown, MetadataExt, PermissionsExt},
};

fn entries(folder: &Path) -> Vec<String> {
    fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect()
}

#[test]
fn a_state_is_written_again_only_when_it_changes() {
    let dir = Dir::new();
    let path = dir.path().join("usb.json");
    assert!(publish(dir.path(), "usb", &json!({"connected": false})).unwrap());
    // Held open, so that a replacement cannot be given the same inode.
    let first = File::open(&path).unwrap();
    let inode = first.metadata().unwrap().ino();
    assert!(!publish(dir.path(), "usb", &json!({"connected": false})).unwrap());
    assert_eq!(fs::metadata(&path).unwrap().ino(), inode);
    assert!(publish(dir.path(), "usb", &json!({"connected": true})).unwrap());
    assert_ne!(fs::metadata(&path).unwrap().ino(), inode);
    assert_eq!(
        fs::read_to_string(&path).unwrap(),
        record::encode(&json!({"connected": true})).unwrap()
    );
}

#[test]
fn a_missing_folder_is_made() {
    let dir = Dir::new();
    let folder = dir.path().join("run/y2-live");
    assert!(publish(&folder, "usb", &json!(1)).unwrap());
    assert_eq!(fs::read_to_string(folder.join("usb.json")).unwrap(), "1\n");
}

#[test]
fn modes_do_not_depend_on_what_was_there() {
    for before in [0o750, 0o700] {
        let dir = Dir::new();
        let folder = dir.path().join("live");
        fs::create_dir(&folder).unwrap();
        if fs::metadata("/proc/self").unwrap().uid() == 0 {
            chown(&folder, None, Some(991)).unwrap();
        } else {
            eprintln!("not root: the folder keeps its group, which proves nothing about setgid");
        }
        fs::set_permissions(&folder, Permissions::from_mode(before)).unwrap();
        assert!(publish(&folder, "usb", &json!(1)).unwrap());
        let made = fs::metadata(&folder).unwrap();
        assert_eq!(made.mode() & 0o7777, 0o2750, "before {before:o}");
        let file = fs::metadata(folder.join("usb.json")).unwrap();
        assert_eq!(file.mode() & 0o7777, 0o640);
        assert_eq!(file.gid(), made.gid());
    }
}

#[test]
fn a_name_that_is_not_one_plain_word_is_refused() {
    let dir = Dir::new();
    let folder = dir.path().join("live");
    fs::create_dir(&folder).unwrap();
    for name in ["", "../usb", "a/b", ".usb", "Usb", "usb.json"] {
        let error = publish(&folder, name, &json!(1)).expect_err(name);
        assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        assert!(entries(&folder).is_empty(), "{name:?}");
        assert_eq!(entries(dir.path()), ["live"], "{name:?}");
    }
    assert!(publish(&folder, "usb-2", &json!(1)).unwrap());
}

#[test]
fn nothing_is_left_beside_the_states() {
    let dir = Dir::new();
    for state in 1..=3 {
        assert!(publish(dir.path(), "usb", &json!(state)).unwrap());
    }
    assert_eq!(entries(dir.path()), ["usb.json"]);
    assert_eq!(
        fs::read_to_string(dir.path().join("usb.json")).unwrap(),
        "3\n"
    );
}
