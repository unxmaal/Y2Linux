//! A command that writes to a card holds its caller's lock and is told of when it outlives its kill.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::lock;
use std::os::fd::AsFd;

fn lock_file(name: &str) -> std::path::PathBuf {
    env::temp_dir().join(format!("y2-writer-{name}-{}", std::process::id()))
}

fn write(script: &str, timeout: f64, limit: usize, hold: BorrowedFd<'_>) -> Written {
    let argv = ["/bin/sh", "-c", script];
    run_writer(&Root::new("/"), &argv, timeout, limit, hold)
}

/// Whether a child of this process has the file open.
fn child_with(path: &std::path::Path) -> bool {
    let ours = std::process::id().to_string();
    fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        let stat = fs::read_to_string(entry.path().join("stat")).unwrap_or_default();
        let parent = stat.rsplit_once(')').map(|(_, rest)| rest);
        parent.is_some_and(|rest| rest.split_whitespace().nth(1) == Some(&*ours))
            && fs::read_dir(entry.path().join("fd"))
                .into_iter()
                .flatten()
                .flatten()
                .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| target == path))
    })
}

#[test]
fn a_writer_holds_the_lock_for_as_long_as_it_lives() {
    let path = lock_file("holds");
    let lock = lock::try_exclusive(&path).unwrap().unwrap();
    let fd = lock.as_fd().try_clone_to_owned().unwrap();
    let writer =
        thread::spawn(move || write("echo $$; sleep 1.5; exit 3", 20.0, LIMIT, fd.as_fd()));
    // Its own descriptor is what a killed caller leaves.
    let mut held = false;
    while !held && !writer.is_finished() {
        thread::sleep(Duration::from_millis(20));
        // Twice: every child has it for a moment, until it becomes its program.
        held = child_with(&path) && {
            thread::sleep(Duration::from_millis(100));
            child_with(&path)
        };
    }
    let written = writer.join().unwrap();
    fs::remove_file(&path).unwrap();
    assert!(held, "the writer does not have the lock");
    assert_eq!((written.outcome.ok, written.exit), (false, Some(3)));
    assert!(written.outcome.output.is_some());
    assert!(written.living.is_none());
}

#[test]
fn a_writer_that_dies_when_it_is_killed_is_gone() {
    let path = lock_file("dies");
    let lock = lock::try_exclusive(&path).unwrap().unwrap();
    for (script, limit, reason) in [
        ("sleep 30", LIMIT, "command_timeout"),
        (
            "head -c 100000 /dev/zero; sleep 30",
            1000,
            "command_output_limit",
        ),
    ] {
        let mut written = write(script, 1.0, limit, lock.as_fd());
        assert_eq!(written.outcome.reason.as_deref(), Some(reason));
        assert_eq!(written.exit, None);
        // A busy computer may need longer than the 50 ms.
        let until = Instant::now() + Duration::from_secs(10);
        while written.living.as_mut().is_some_and(|living| !living.gone()) {
            assert!(Instant::now() < until);
            thread::sleep(Duration::from_millis(5));
        }
    }
    fs::remove_file(&path).unwrap();
}

#[test]
fn a_child_is_gone_only_once_it_ended() {
    let mut child = Command::new("sleep").arg("30").spawn().unwrap();
    assert!(!child.gone());
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(child.gone());
}
