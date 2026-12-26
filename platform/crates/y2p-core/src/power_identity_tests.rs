//! Where the player's pid is read from: it decides who may confirm a shutdown and a start.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::root::tests::tempdir::Dir;
use std::{fs, os::unix::fs::symlink};

#[test]
fn only_a_pid_in_roots_folder_counts() {
    let dir = Dir::new();
    let base = fs::canonicalize(dir.path()).unwrap();
    for folder in ["usr/bin", "proc/77", "run/reborn", "run/y2/player"] {
        fs::create_dir_all(base.join(folder)).unwrap();
    }
    fs::write(base.join("usr/bin/reborn"), "").unwrap();
    symlink("../../usr/bin/reborn", base.join("proc/77/exe")).unwrap();
    let stat = "77 (reborn) S 1 77 77 0 -1 4194560 100 0 0 0 5 3 0 0 20 0 3 0 4242 1000 50";
    fs::write(base.join("proc/77/stat"), stat).unwrap();
    let root = Root::new(&base);
    let player = || process_identity(&root, "process", "/usr/bin/reborn").map(|p| p.pid);
    fs::write(base.join("run/reborn/process.pid"), "77\n").unwrap();
    assert_eq!(player(), None);
    fs::write(base.join("run/y2/player/process.pid"), "77\n").unwrap();
    assert_eq!(player(), Some(77));
}
