//! tests/test_boot_order.py's record test: early-boot records are written before the kernel's random
//! pool is ready, so publishing one must not ask for randomness.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::root::tests::tempdir::Dir;
use serde_json::json;
use std::{
    fs::{self, Permissions},
    os::unix::fs::{chown, MetadataExt, PermissionsExt},
};

#[test]
fn platform_records_do_not_need_the_random_pool() {
    // Python blocked os.urandom while it wrote; here the code that names the temporary file is
    // pinned: no random source between `atomic_json` and the next function.
    let source = include_str!("record.rs");
    let body = &source[source.find("pub fn atomic_json").unwrap()
        ..source.find("pub fn private_directory").unwrap()];
    for random in ["getrandom", "urandom", "uuid"] {
        assert!(!body.contains(random), "{random}");
    }
    let dir = Dir::new();
    let target = dir.path().join("record.json");
    atomic_json(&target, &json!({"a": 1}), true, 0o600).unwrap();
    atomic_json(&target, &json!({"a": 2}), false, 0o600).unwrap();
    assert_eq!(fs::read_to_string(&target).unwrap().trim(), "{\"a\":2}");
    assert_eq!(fs::metadata(&target).unwrap().mode() & 0o777, 0o600);
    let left: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n.starts_with(".record"))
        .collect();
    assert!(left.is_empty(), "{left:?}");
}

#[test]
fn only_the_runtime_folder_can_be_passed_through_by_its_group() {
    let dir = Dir::new();
    let probe = dir.path().join("probe");
    fs::create_dir(&probe).unwrap();
    // Root alone (outside a user namespace without 991) can give a folder to group 991.
    let may = chown(&probe, None, Some(991)).is_ok();
    if !may {
        eprintln!("cannot give a folder to group 991: the group is not checked");
    }
    let runtime = dir.path().join("run/y2");
    let mode = |path: &Path| fs::metadata(path).unwrap().mode() & 0o7777;
    for before in [None, Some(0o700), Some(0o2755)] {
        if let Some(before) = before {
            fs::set_permissions(&runtime, Permissions::from_mode(before)).unwrap();
        }
        private_directory(&runtime).unwrap();
        assert_eq!(mode(&runtime), 0o710, "before {before:?}");
        if may {
            assert_eq!(fs::metadata(&runtime).unwrap().gid(), 991);
        }
    }
    for other in ["run/y2/leases", "run/y2-live", "run", "y2", "testrun/y2"] {
        let folder = dir.path().join(other);
        private_directory(&folder).unwrap();
        assert_eq!(mode(&folder), 0o700, "{other}");
    }
    assert_eq!(
        mode(&runtime),
        0o710,
        "a subfolder leaves its parent as it is"
    );
}

#[test]
fn a_shared_record_is_0640_and_otherwise_as_atomic_json() {
    let dir = Dir::new();
    let (private, shared) = (
        dir.path().join("private.json"),
        dir.path().join("shared.json"),
    );
    let value = json!({"state": "Normal", "v": 4.2});
    for durable in [true, false] {
        atomic_json(&private, &value, durable, 0o600).unwrap();
        shared_json(&shared, &value, durable).unwrap();
        assert_eq!(fs::read(&shared).unwrap(), fs::read(&private).unwrap());
        let meta = fs::metadata(&shared).unwrap();
        assert_eq!(meta.mode() & 0o7777, 0o640);
        // No root: the group cannot be given, and so is not checked.
        if chown(&private, None, Some(991)).is_ok() {
            assert_eq!(meta.gid(), 991);
        }
    }
    assert_eq!(
        fs::read_dir(dir.path()).unwrap().count(),
        2,
        "no temporary file left"
    );
}
