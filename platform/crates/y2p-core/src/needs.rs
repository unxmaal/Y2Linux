//! What a test needs from its host: without it the test says so and does nothing, unless the run asks for it.
// SPDX-License-Identifier: GPL-2.0-only
use std::os::unix::fs::MetadataExt;

/// Whether it is there. `Y2_ALL_TESTS=1` (CI) makes a missing one a failure.
#[track_caller]
pub fn host(there: bool, what: &str) -> bool {
    needed(there, what, "Y2_ALL_TESTS")
}

/// Whether the tests run as root. `Y2_ROOT_TESTS=1` (CI's run as root) makes it a failure if not.
#[track_caller]
pub fn root() -> bool {
    let is_root = std::fs::metadata("/proc/self").is_ok_and(|me| me.uid() == 0);
    needed(is_root, "root", "Y2_ROOT_TESTS")
}

/// A right that only the host's root has, not a container's.
#[track_caller]
pub fn full_root(has: bool, what: &str) -> bool {
    needed(has, what, "Y2_ROOT_TESTS")
}

#[track_caller]
fn needed(there: bool, what: &str, asked_by: &str) -> bool {
    let asked = std::env::var_os(asked_by).is_some_and(|v| v == "1");
    assert!(there || !asked, "{asked_by}=1, but not here: {what}");
    if !there {
        eprintln!("did not run, not here: {what}");
    }
    there
}
