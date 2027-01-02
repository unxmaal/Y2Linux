//! What reads a whole card has a limit of its own and is the first to go when memory runs out.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::lock;
use std::os::fd::AsFd;

/// A program of this name that says its limit (KiB) and how soon it goes. Another process writes it:
/// a child that another test starts can hold a file this one had open, and exec is then ETXTBSY.
fn program(folder: &Path, name: &str) -> String {
    let path = folder.join(name);
    let script = "#!/bin/sh\nulimit -v\ncat /proc/self/oom_score_adj\n";
    let written = Command::new("/bin/sh")
        .args(["-c", "printf %s \"$1\" >\"$0\" && chmod 755 \"$0\""])
        .arg(&path)
        .arg(script)
        .status();
    assert!(written.unwrap().success());
    path.to_str().unwrap().to_owned()
}

#[test]
fn a_checker_and_a_repairer_have_a_limit_and_go_first() {
    let folder = env::temp_dir().join(format!("y2-card-programs-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let hold = lock::try_exclusive(&folder.join("lock")).unwrap().unwrap();
    let root = Root::new("/");
    let ours = fs::read_to_string("/proc/self/oom_score_adj").unwrap();
    for (name, card) in [
        ("fsck.fat", true),
        ("fsck.exfat", true),
        ("e2fsck", true),
        ("mount", false),
    ] {
        let program = program(&folder, name);
        let said = |memory: u64| {
            if card {
                format!("{}\n1000", memory >> 10)
            } else {
                format!("unlimited\n{}", ours.trim())
            }
        };
        let read = run(&root, &[&program, "-n", "/dev/card"], 20.0);
        assert_eq!(read.output, Some(said(CHECK_MEMORY)), "{name} -n");
        let argv = [program.as_str(), "-p", "/dev/card"];
        let written = run_writer(&root, &argv, 20.0, LIMIT, hold.as_fd());
        assert_eq!(written.outcome.output, Some(said(REPAIR_MEMORY)), "{name}");
    }
    fs::remove_dir_all(&folder).unwrap();
}

#[test]
fn a_command_that_was_killed_did_not_fail_by_itself() {
    let root = Root::new("/");
    for (script, reason) in [
        ("kill -9 $$", "command_killed"),
        ("exit 1", "command_failed"),
    ] {
        let outcome = run(&root, &["/bin/sh", "-c", script], 20.0);
        assert_eq!(outcome.reason.as_deref(), Some(reason), "{script}");
    }
}

#[test]
fn a_program_a_test_wrote_runs_while_other_tests_start_programs() {
    let folder = env::temp_dir().join(format!("y2-busy-programs-{}", std::process::id()));
    fs::create_dir_all(&folder).unwrap();
    let root = Root::new("/");
    std::thread::scope(|threads| {
        for n in 0..8 {
            let (folder, root) = (&folder, &root);
            threads.spawn(move || {
                for _ in 0..50 {
                    let program = program(folder, &format!("program-{n}"));
                    let outcome = run(root, &[&program], 20.0);
                    assert_eq!(outcome.reason, None, "{program}");
                }
            });
        }
    });
    fs::remove_dir_all(&folder).unwrap();
}
