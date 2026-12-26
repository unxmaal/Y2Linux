//! A command that writes to a card prints into a file: it works on when its caller is gone.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::{os::fd::AsFd, os::unix::process::ExitStatusExt, path::PathBuf};

/// The test program itself as the caller: the writer's script, and the file it holds.
const SCRIPT: &str = "Y2_WRITER_SCRIPT";
const HELD: &str = "Y2_WRITER_HELD";

fn folder(name: &str) -> PathBuf {
    let path = env::temp_dir().join(format!("y2-output-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&path);
    fs::create_dir_all(&path).unwrap();
    path
}

fn write(script: &str, timeout: f64, limit: usize) -> Written {
    let hold = fs::File::open("/dev/null").unwrap();
    let argv = ["/bin/sh", "-c", script];
    run_writer(&Root::new("/"), &argv, timeout, limit, hold.as_fd())
}

fn within(seconds: u64, what: &str, mut done: impl FnMut() -> bool) {
    let until = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(Instant::now() < until, "{what}");
        thread::sleep(Duration::from_millis(10));
    }
}

/// Not a test: the caller that `orphan` kills.
#[test]
fn caller() {
    let (Some(script), Some(held)) = (env::var_os(SCRIPT), env::var_os(HELD)) else {
        return;
    };
    let hold = fs::File::open(held).unwrap();
    let argv = ["/bin/sh", "-c", script.to_str().unwrap()];
    run_writer(&Root::new("/"), &argv, 60.0, LIMIT, hold.as_fd());
}

/// `work` runs in a writer whose caller was ended by SIGKILL, then writes `mark`: its text.
fn orphan(name: &str, work: &str) -> String {
    let folder = folder(name);
    let at = |name: &str| folder.join(name);
    fs::write(at("held"), "").unwrap();
    let script = format!(
        "cd '{}'; : > started; while [ ! -e go ]; do sleep 0.02; done; {work}; mv part mark",
        folder.display()
    );
    let mut caller = Command::new(env::current_exe().unwrap())
        .args(["--exact", "command::command_output_tests::caller"])
        .env(SCRIPT, script)
        .env(HELD, at("held"))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    within(20, "the writer did not start", || at("started").exists());
    caller.kill().unwrap();
    assert_eq!(caller.wait().unwrap().signal(), Some(libc::SIGKILL));
    fs::write(at("go"), "").unwrap();
    let held = fs::canonicalize(at("held")).unwrap();
    within(20, "the writer neither ended nor left its mark", || {
        at("mark").exists() || !anyone_has(&held)
    });
    let mark = fs::read_to_string(at("mark"));
    fs::remove_dir_all(&folder).unwrap();
    mark.expect("the writer ended before its work was done")
}

/// Whether a process has the file open.
fn anyone_has(path: &std::path::Path) -> bool {
    fs::read_dir("/proc").unwrap().flatten().any(|entry| {
        fs::read_dir(entry.path().join("fd"))
            .into_iter()
            .flatten()
            .flatten()
            .any(|fd| fs::read_link(fd.path()).is_ok_and(|target| target == path))
    })
}

#[test]
fn a_writer_prints_and_works_on_after_its_caller_was_killed() {
    let work = "echo one; echo two; echo three; echo done > part";
    assert_eq!(orphan("works-on", work), "done\n");
}

#[test]
fn a_writer_without_a_caller_cannot_fill_the_memory() {
    // Ten times the limit, from the shell itself and from a program; its writes fail and it goes on.
    let work = "echo start; head -c 655360 /dev/zero; echo end; echo end; \
                size=$(stat -L -c %s /proc/$$/fd/1); echo $size > part";
    let size: usize = orphan("bounded", work).trim().parse().unwrap();
    assert_eq!(size, LIMIT + 4096);
}

#[test]
fn a_writers_answer_is_what_it_printed() {
    let written = write("echo ' a'; echo b >&2; echo c; exit 4", 20.0, LIMIT);
    assert_eq!(written.outcome.output.as_deref(), Some("a\nc"));
    assert_eq!(
        written.outcome.reason.as_deref(),
        Some("command_failed"),
        "{:?}",
        written.outcome
    );
    assert_eq!(written.exit, Some(4));
    let written = write("echo kept; sleep 30", 1.0, LIMIT);
    assert_eq!(written.outcome.reason.as_deref(), Some("command_timeout"));
    assert_eq!(written.outcome.output.as_deref(), Some("kept"));
    let written = write("true", 20.0, LIMIT);
    assert_eq!((written.outcome.ok, written.exit), (true, Some(0)));
    assert_eq!(written.outcome.output.as_deref(), Some(""));
}

#[test]
fn a_writer_that_prints_too_much_is_answered_so_even_when_it_ended() {
    for (count, ok) in [(1000, true), (1001, false), (100_000, false)] {
        let script = format!("head -c {count} /dev/zero | tr '\\0' x");
        let written = write(&script, 20.0, 1000);
        assert_eq!(written.outcome.ok, ok, "{count}");
        let reason = written.outcome.reason.as_deref();
        assert_eq!(reason, (!ok).then_some("command_output_limit"), "{count}");
        assert_eq!(written.exit, ok.then_some(0), "{count}");
    }
}

#[test]
fn only_a_writer_prints_into_a_file() {
    let script = "readlink /proc/$$/fd/1";
    let written = write(script, 20.0, LIMIT).outcome.output.unwrap();
    assert!(written.ends_with("(deleted)"), "{written}");
    let other = run(&Root::new("/"), &["/bin/sh", "-c", script], 20.0);
    let other = other.output.unwrap();
    assert!(other.starts_with("pipe:"), "{other}");
}
