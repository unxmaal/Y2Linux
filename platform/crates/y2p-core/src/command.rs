//! `common.command`: one subprocess without a shell, with bounded output and a deadline, its stdin and
//! stderr on /dev/null, in its own session, with only `PATH` and `LC_ALL` in its environment. On an
//! overrun the whole tree is SIGKILLed (`kill_tree`, V1 code review B5: a filesystem check outlived the
//! `media reconcile` that started it); a child in D state cannot be given a userspace deadline.
//!
//! Below a fixture root no process starts (Python's fixture `Context` answers `fixture`); a host test
//! may give the answers in `Y2_FIXTURE_COMMANDS` and receives every request in `Y2_FIXTURE_CALLS`
//! (tests/platform_differential.py).
// SPDX-License-Identifier: GPL-2.0-only
use crate::Root;
use serde::Deserialize;
use std::{
    env,
    fs::{self, File},
    io::{Read, Write},
    os::{
        fd::{AsRawFd, BorrowedFd, OwnedFd},
        unix::{
            fs::{FileExt, OpenOptionsExt},
            process::{CommandExt, ExitStatusExt},
        },
    },
    path::Path,
    process::{Child, Command, ExitStatus, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub ok: bool,
    /// `None` when ok; `command_unavailable`, `command_timeout`, `command_output_limit`,
    /// `command_failed`, `command_killed` by a signal (or a fixture's own reason).
    pub reason: Option<String>,
    pub output: Option<String>,
}

/// A killed command that may still be under way in the kernel.
pub trait Living: Send {
    fn gone(&mut self) -> bool;
}

impl Living for std::process::Child {
    fn gone(&mut self) -> bool {
        matches!(self.try_wait(), Ok(Some(_)))
    }
}

/// How a command that writes to a card ended.
pub struct Written {
    pub outcome: Outcome,
    pub exit: Option<i32>,
    /// It was killed and has not ended yet.
    pub living: Option<Box<dyn Living>>,
}

/// `common.command` defaults: 1 s, 64 KiB, no output on failure.
pub const TIMEOUT: f64 = 1.0;
pub const LIMIT: usize = 65_536;

pub fn run(root: &Root, argv: &[&str], timeout: f64) -> Outcome {
    run_with(root, argv, timeout, LIMIT, false)
}

/// `common.command` through the root's runner: real processes on the player, fixture answers below a
/// fixture root, or a test's own runner.
pub fn run_with(
    root: &Root,
    argv: &[&str],
    timeout: f64,
    limit: usize,
    failure_output: bool,
) -> Outcome {
    root.runner().run(argv, timeout, limit, failure_output)
}

/// `run` with the exit status, for a command whose non-zero statuses differ in meaning.
pub fn run_status(root: &Root, argv: &[&str], timeout: f64) -> (Outcome, Option<i32>) {
    root.runner().run_status(argv, timeout)
}

/// `run_with` with the exit status.
pub fn run_status_with(
    root: &Root,
    argv: &[&str],
    timeout: f64,
    limit: usize,
    failure_output: bool,
) -> (Outcome, Option<i32>) {
    let runner = root.runner();
    runner.run_status_with(argv, timeout, limit, failure_output)
}

/// `run_status_with` for a command that writes: whatever becomes of its caller, it works on to its
/// end. It inherits the locked `hold`, so that the lock lasts until then, and prints into a file.
pub fn run_writer(
    root: &Root,
    argv: &[&str],
    timeout: f64,
    limit: usize,
    hold: BorrowedFd<'_>,
) -> Written {
    root.runner().run_writer(argv, timeout, limit, hold)
}

/// Who answers a root's subprocess requests.
pub trait Runner: Send + Sync {
    /// One request: `argv` with its deadline, output bounded by `limit`, the output kept on a
    /// failure only with `failure_output`.
    fn run(&self, argv: &[&str], timeout: f64, limit: usize, failure_output: bool) -> Outcome;

    /// `run` with the exit status of a command that ended by itself, where the runner knows it.
    fn run_status(&self, argv: &[&str], timeout: f64) -> (Outcome, Option<i32>) {
        self.run_status_with(argv, timeout, LIMIT, false)
    }

    /// `run_status` with the output of `run`.
    fn run_status_with(
        &self,
        argv: &[&str],
        timeout: f64,
        limit: usize,
        failure_output: bool,
    ) -> (Outcome, Option<i32>) {
        let outcome = self.run(argv, timeout, limit, failure_output);
        let status = outcome.ok.then_some(0);
        (outcome, status)
    }

    /// See the function `run_writer`.
    fn run_writer(
        &self,
        argv: &[&str],
        timeout: f64,
        limit: usize,
        _hold: BorrowedFd<'_>,
    ) -> Written {
        let (outcome, exit) = self.run_status_with(argv, timeout, limit, true);
        Written {
            outcome,
            exit,
            living: None,
        }
    }

    /// The requests made so far (argv, timeout), for a runner that records them.
    fn calls(&self) -> Vec<(Vec<String>, f64)> {
        Vec::new()
    }
}

/// The player's processes (`Root::new("/")`).
pub struct Processes;

impl Runner for Processes {
    fn run(&self, argv: &[&str], timeout: f64, limit: usize, failure_output: bool) -> Outcome {
        real(argv, timeout, limit, failure_output, None)
    }

    fn run_status_with(
        &self,
        argv: &[&str],
        timeout: f64,
        limit: usize,
        failure_output: bool,
    ) -> (Outcome, Option<i32>) {
        real_status(argv, timeout, limit, failure_output, None)
    }

    fn run_writer(
        &self,
        argv: &[&str],
        timeout: f64,
        limit: usize,
        hold: BorrowedFd<'_>,
    ) -> Written {
        writer_child(argv, timeout, limit, hold)
    }
}

/// Below a fixture root no process starts: the answers of `Y2_FIXTURE_COMMANDS`, every request
/// appended to `Y2_FIXTURE_CALLS`.
pub struct FixtureFiles;

impl Runner for FixtureFiles {
    fn run(&self, argv: &[&str], timeout: f64, _limit: usize, _failure_output: bool) -> Outcome {
        fixture(argv, timeout)
    }
}

type Respond = Box<dyn FnMut(&[&str], f64) -> Outcome + Send>;

/// A test's runner: answers from a list or a function, every request recorded
/// (`Root::fixture(dir).with_answers(…)`, then `root.calls()`).
pub struct Scripted {
    respond: std::sync::Mutex<Respond>,
    calls: std::sync::Mutex<Vec<(Vec<String>, f64)>>,
}

impl Scripted {
    /// The answer whose argv equals the request; anything else is answered `fixture`.
    pub fn answers(answers: Vec<(Vec<String>, Outcome)>) -> Self {
        Self::responding(move |argv, _| {
            answers
                .iter()
                .find(|(a, _)| a.iter().map(String::as_str).eq(argv.iter().copied()))
                .map_or_else(unanswered, |(_, o)| o.clone())
        })
    }

    /// Every answer from `respond(argv, timeout)`: a fake whose state changes with the commands (a
    /// `mount` that adds its mountinfo line).
    pub fn responding(respond: impl FnMut(&[&str], f64) -> Outcome + Send + 'static) -> Self {
        Self {
            respond: std::sync::Mutex::new(Box::new(respond)),
            calls: std::sync::Mutex::new(Vec::new()),
        }
    }
}

impl Runner for Scripted {
    fn run(&self, argv: &[&str], timeout: f64, _limit: usize, _failure_output: bool) -> Outcome {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push((argv.iter().map(|a| a.to_string()).collect(), timeout));
        (self
            .respond
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner))(argv, timeout)
    }

    fn calls(&self) -> Vec<(Vec<String>, f64)> {
        self.calls
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone()
    }
}

/// What a fixture gives a request it has no answer for.
fn unanswered() -> Outcome {
    Outcome {
        ok: false,
        reason: Some("fixture".into()),
        output: None,
    }
}

#[derive(Deserialize)]
struct Answer {
    argv: Vec<String>,
    ok: bool,
    reason: Option<String>,
    output: Option<String>,
}

/// The child starts a session of its own (Python's `start_new_session=True`): a timeout that kills
/// its process group never reaches this process.
pub fn new_session(command: &mut Command) {
    // SAFETY: setsid() is async-signal-safe; it runs in the forked child before exec.
    unsafe {
        command.pre_exec(|| {
            if libc::setsid() < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(())
            }
        });
    }
}

fn fixture(argv: &[&str], timeout: f64) -> Outcome {
    if let Some(calls) = env::var_os("Y2_FIXTURE_CALLS") {
        let line = serde_json::json!({"argv": argv, "timeout": timeout}).to_string() + "\n";
        if let Ok(mut file) = fs::OpenOptions::new().append(true).create(true).open(calls) {
            let _ = file.write_all(line.as_bytes());
        }
    }
    let answers: Vec<Answer> = env::var_os("Y2_FIXTURE_COMMANDS")
        .and_then(|path| fs::read(path).ok())
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    answers
        .into_iter()
        .find(|a| a.argv.iter().map(String::as_str).eq(argv.iter().copied()))
        .map(|a| Outcome {
            ok: a.ok,
            reason: a.reason,
            output: a.output,
        })
        .unwrap_or_else(unanswered)
}

/// Answers for a test runner (`Root::fixture(dir).with_answers(…)`): as a fixture file gives them.
#[cfg(feature = "testing")]
pub mod testing {
    use super::Outcome;

    /// An answer as a fixture file gives it: ok with `output`, or failed with `reason`.
    pub fn ok(argv: &[&str], output: &str) -> (Vec<String>, Outcome) {
        let outcome = Outcome {
            ok: true,
            reason: None,
            output: Some(output.into()),
        };
        (argv.iter().map(|a| a.to_string()).collect(), outcome)
    }

    pub fn failed(argv: &[&str], reason: &str) -> (Vec<String>, Outcome) {
        let outcome = Outcome {
            ok: false,
            reason: Some(reason.into()),
            output: None,
        };
        (argv.iter().map(|a| a.to_string()).collect(), outcome)
    }
}

/// The child process on the player: its own session, a clean environment, stdout read up to `limit`
/// until `timeout`, the whole tree killed on a timeout or an overlong output. `keep_fd` stays open in the
/// child under its own number (and only there).
pub(crate) fn real(
    argv: &[&str],
    timeout: f64,
    limit: usize,
    failure_output: bool,
    keep_fd: Option<libc::c_int>,
) -> Outcome {
    real_status(argv, timeout, limit, failure_output, keep_fd).0
}

/// `real` with the child's exit status (none when it was killed or never ran).
fn real_status(
    argv: &[&str],
    timeout: f64,
    limit: usize,
    failure_output: bool,
    keep_fd: Option<libc::c_int>,
) -> (Outcome, Option<i32>) {
    let written = real_child(argv, timeout, limit, failure_output, keep_fd);
    (written.outcome, written.exit)
}

/// What reads all of a card: its memory grows with the card.
const CARD_PROGRAMS: [&str; 3] = ["fsck.fat", "fsck.exfat", "e2fsck"];
/// The memory of a read-only check. Measured at most 257 MiB for a 1 TB card (FAT32, 32 KiB clusters)
/// and 11 MiB more for 71 000 songs; the player has 926 MiB.
pub const CHECK_MEMORY: u64 = 384 << 20;
/// The memory of a repair: more, so that what was checked can also be repaired.
pub const REPAIR_MEMORY: u64 = 512 << 20;

/// The memory limit of `argv`, for a program that reads a card.
fn card_memory(argv: &[&str]) -> Option<u64> {
    let name = Path::new(argv.first()?).file_name()?.to_str()?;
    CARD_PROGRAMS
        .contains(&name)
        .then_some(if argv.contains(&"-n") {
            CHECK_MEMORY
        } else {
            REPAIR_MEMORY
        })
}

/// The child may use `most` bytes and is the first to go when the player runs out.
fn limit_memory(command: &mut Command, most: u64) {
    let limit = libc::rlimit {
        rlim_cur: most as libc::rlim_t,
        rlim_max: most as libc::rlim_t,
    };
    // SAFETY: open(), write(), close() and setrlimit() only make system calls in the forked child
    // before exec.
    unsafe {
        command.pre_exec(move || {
            let score = libc::open(
                c"/proc/self/oom_score_adj".as_ptr(),
                libc::O_WRONLY | libc::O_CLOEXEC,
            );
            // Without it the limit still holds.
            if score >= 0 {
                libc::write(score, c"1000".as_ptr().cast(), 4);
                libc::close(score);
            }
            if libc::setrlimit(libc::RLIMIT_AS, &limit) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }
}

/// `argv` as every child runs: see `real`. Only stdout is left to the caller. A `bound` is for a child
/// that prints into a file: nothing in the file system may grow beyond it, a device is not a file.
fn prepared(argv: &[&str], keep_fd: Option<libc::c_int>, bound: Option<usize>) -> Option<Command> {
    let (program, args) = argv.split_first()?;
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .env("PATH", "/usr/sbin:/usr/bin:/sbin:/bin")
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .stderr(Stdio::null());
    new_session(&mut command);
    if let Some(most) = card_memory(argv) {
        limit_memory(&mut command, most);
    }
    if let Some(fd) = keep_fd {
        // SAFETY: fcntl(), signal() and setrlimit() only make system calls in the forked child
        // before exec.
        unsafe {
            command.pre_exec(move || {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                    return Err(std::io::Error::last_os_error());
                }
                let Some(bound) = bound else {
                    return Ok(());
                };
                let most = libc::rlimit {
                    rlim_cur: bound as libc::rlim_t,
                    rlim_max: bound as libc::rlim_t,
                };
                // Ignored, the signal of a full file does not end the child: its write fails.
                if libc::signal(libc::SIGXFSZ, libc::SIG_IGN) == libc::SIG_ERR
                    || libc::setrlimit(libc::RLIMIT_FSIZE, &most) < 0
                {
                    return Err(std::io::Error::last_os_error());
                }
                Ok(())
            });
        }
    }
    Some(command)
}

fn unavailable() -> Written {
    Written {
        outcome: Outcome {
            ok: false,
            reason: Some("command_unavailable".into()),
            output: None,
        },
        exit: None,
        living: None,
    }
}

/// `real_status`, and the child when it outlives its kill.
fn real_child(
    argv: &[&str],
    timeout: f64,
    limit: usize,
    failure_output: bool,
    keep_fd: Option<libc::c_int>,
) -> Written {
    let started = prepared(argv, keep_fd, None)
        .and_then(|mut command| command.stdout(Stdio::piped()).spawn().ok());
    let Some(mut child) = started else {
        return unavailable();
    };
    let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    let mut stdout = child.stdout.take().expect("piped stdout");
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut chunk = [0u8; 4096];
        loop {
            match stdout.read(&mut chunk) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if sender.send(chunk[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
    let mut output = Vec::new();
    let mut failure = None;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            failure = Some("command_timeout");
            break;
        }
        match receiver.recv_timeout(remaining) {
            Ok(chunk) => {
                output.extend_from_slice(&chunk);
                if output.len() > limit {
                    failure = Some("command_output_limit");
                    break;
                }
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {
                failure = Some("command_timeout");
                break;
            }
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    let mut status = None;
    if failure.is_none() {
        loop {
            match child.try_wait() {
                Ok(Some(exit)) => {
                    status = Some(exit);
                    break;
                }
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(1)),
                _ => {
                    failure = Some("command_timeout");
                    break;
                }
            }
        }
    }
    if failure.is_some() {
        kill_and_wait(&mut child);
    }
    ended(child, status, failure, &output, failure_output)
}

/// SIGKILL for the whole tree, and Python's 50 ms wait: a child stuck in D state is left behind.
fn kill_and_wait(child: &mut Child) {
    kill_tree(child.id() as libc::pid_t);
    let until = Instant::now() + Duration::from_millis(50);
    while Instant::now() < until && !child.gone() {
        thread::sleep(Duration::from_millis(1));
    }
}

/// What is told of a child that ended with `status` or was killed for `failure`.
fn ended(
    mut child: Child,
    status: Option<ExitStatus>,
    failure: Option<&str>,
    output: &[u8],
    failure_output: bool,
) -> Written {
    let living = failure.is_some() && !child.gone();
    let ok = failure.is_none() && status.is_some_and(|s| s.success());
    let text = String::from_utf8_lossy(output);
    let outcome = Outcome {
        ok,
        reason: failure.map(str::to_owned).or(if ok {
            None
        } else if status.is_some_and(|s| s.signal().is_some()) {
            Some("command_killed".into())
        } else {
            Some("command_failed".into())
        }),
        output: (ok || failure_output).then(|| crate::root::python_strip(&text).to_owned()),
    };
    let exit = status.filter(|_| failure.is_none()).and_then(|s| s.code());
    Written {
        outcome,
        exit,
        living: living.then(|| Box::new(child) as Box<dyn Living>),
    }
}

/// Where a writer prints: on the player both are in memory.
const RUNTIME: &str = "/run/y2";
/// How far a writer's file may grow beyond its limit: as much as one read of a pipe.
const BEYOND: usize = 4096;
/// Between two looks at the size of a writer's file.
const LOOK: Duration = Duration::from_millis(100);

/// A file without a name: it is gone with the last process that has it.
fn nameless() -> std::io::Result<File> {
    let open = |folder: &Path| {
        fs::OpenOptions::new()
            .read(true)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_TMPFILE)
            .open(folder)
    };
    open(Path::new(RUNTIME)).or_else(|_| open(&env::temp_dir()))
}

/// `real_child` that prints into a file: without its caller a pipe would end it at its next line.
fn writer_child(argv: &[&str], timeout: f64, limit: usize, hold: BorrowedFd<'_>) -> Written {
    let bound = limit.saturating_add(BEYOND);
    let started = nameless().ok().and_then(|file| {
        let mut command = prepared(argv, Some(hold.as_raw_fd()), Some(bound))?;
        let child = command.stdout(file.try_clone().ok()?).spawn().ok()?;
        Some((child, file))
    });
    let Some((mut child, file)) = started else {
        return unavailable();
    };
    let deadline = Instant::now() + Duration::from_secs_f64(timeout.max(0.0));
    let too_long = || file.metadata().is_ok_and(|file| file.len() > limit as u64);
    let pidfd = crate::sys::pidfd_open(child.id() as libc::pid_t).ok();
    let (mut status, mut failure) = (None, None);
    while status.is_none() && failure.is_none() {
        status = child.try_wait().ok().flatten();
        let left = deadline.saturating_duration_since(Instant::now());
        if too_long() {
            failure = Some("command_output_limit");
        } else if status.is_none() && left.is_zero() {
            failure = Some("command_timeout");
        } else if status.is_none() {
            wait_for_end(pidfd.as_ref(), left.min(LOOK));
        }
    }
    if status.is_none() {
        kill_and_wait(&mut child);
    }
    let mut output = vec![0; bound];
    let mut length = 0;
    // At its own place: the child writes at the file's.
    while let Ok(n @ 1..) = file.read_at(&mut output[length..], length as u64) {
        length += n;
    }
    ended(child, status, failure, &output[..length], true)
}

/// Until the process of `pidfd` has ended, `left` at most.
fn wait_for_end(pidfd: Option<&OwnedFd>, left: Duration) {
    let Some(pidfd) = pidfd else {
        return thread::sleep(left.min(Duration::from_millis(10)));
    };
    let mut entry = [libc::pollfd {
        fd: pidfd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    }];
    // Interrupted: the caller looks again.
    let _ = crate::sys::poll(&mut entry, left, crate::sys::Rounding::Up);
}

/// Every process below `pid`, also those that started their own session (`common.descendants`).
pub fn descendants(pid: libc::pid_t) -> Vec<libc::pid_t> {
    let mut children: std::collections::HashMap<libc::pid_t, Vec<libc::pid_t>> = Default::default();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(child) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<libc::pid_t>().ok())
        else {
            continue;
        };
        let Ok(stat) = fs::read(entry.path().join("stat")) else {
            continue;
        };
        let Some(close) = stat.iter().rposition(|&b| b == b')') else {
            continue;
        };
        let fields: Vec<&[u8]> = stat[close + 1..]
            .split(|b| b.is_ascii_whitespace())
            .filter(|f| !f.is_empty())
            .collect();
        if let Some(parent) = fields
            .get(1)
            .and_then(|f| std::str::from_utf8(f).ok()?.parse().ok())
        {
            children.entry(parent).or_default().push(child);
        }
    }
    let (mut found, mut stack) = (Vec::new(), vec![pid]);
    while let Some(next) = stack.pop() {
        for &child in children.get(&next).into_iter().flatten() {
            found.push(child);
            stack.push(child);
        }
    }
    found
}

/// `common.kill_tree`: SIGKILL the child's group, then each descendant and its group.
pub fn kill_tree(pid: libc::pid_t) {
    let below = descendants(pid);
    // SAFETY: plain signals to processes this command started (or that already ended: ESRCH).
    unsafe {
        libc::killpg(pid, libc::SIGKILL);
        let group = libc::getpgid(pid);
        if group > 0 {
            libc::killpg(group, libc::SIGKILL);
        }
        for child in below {
            libc::kill(child, libc::SIGKILL);
            let group = libc::getpgid(child);
            if group > 0 {
                libc::killpg(group, libc::SIGKILL);
            }
        }
    }
}

#[cfg(test)]
#[path = "command_output_tests.rs"]
mod command_output_tests;

#[cfg(test)]
#[path = "command_card_tests.rs"]
mod command_card_tests;

#[cfg(test)]
#[path = "command_writer_tests.rs"]
mod command_writer_tests;

#[cfg(test)]
#[path = "command_timeout_tests.rs"]
mod command_timeout_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_exit_status_is_known_only_for_a_command_that_ended_by_itself() {
        let root = Root::new("/");
        for (script, timeout, status) in [
            ("exit 0", 2.0, Some(0)),
            ("exit 1", 2.0, Some(1)),
            ("exit 4", 2.0, Some(4)),
            ("kill -9 $$", 2.0, None),
            ("sleep 5", 0.1, None),
        ] {
            let (outcome, exit) = run_status(&root, &["/bin/sh", "-c", script], timeout);
            assert_eq!((outcome.ok, exit), (status == Some(0), status), "{script}");
        }
        let script = ["/bin/sh", "-c", "echo out; exit 4"];
        let (outcome, exit) = run_status_with(&root, &script, 2.0, LIMIT, true);
        assert_eq!((outcome.output.as_deref(), exit), (Some("out"), Some(4)));
    }

    #[test]
    fn real_commands_are_bounded() {
        let root = Root::new("/");
        let echo = real(
            &["/bin/sh", "-c", "echo ' hi '; echo err >&2"],
            2.0,
            LIMIT,
            false,
            None,
        );
        assert_eq!(
            echo,
            Outcome {
                ok: true,
                reason: None,
                output: Some("hi".into())
            }
        );
        let failed = run(&root, &["/bin/sh", "-c", "echo out; exit 3"], 2.0);
        assert_eq!(
            failed,
            Outcome {
                ok: false,
                reason: Some("command_failed".into()),
                output: None
            }
        );
        let kept = run_with(
            &root,
            &["/bin/sh", "-c", "echo out; exit 3"],
            2.0,
            LIMIT,
            true,
        );
        assert_eq!(kept.output.as_deref(), Some("out"));
        let started = Instant::now();
        let slow = run(&root, &["/bin/sh", "-c", "sleep 5 & sleep 5"], 0.2);
        assert_eq!(slow.reason.as_deref(), Some("command_timeout"));
        assert!(started.elapsed() < Duration::from_secs(2));
        let long = real(
            &["/bin/sh", "-c", "head -c 100000 /dev/zero"],
            2.0,
            1000,
            false,
            None,
        );
        assert_eq!(long.reason.as_deref(), Some("command_output_limit"));
        assert_eq!(
            run(&root, &["/nonexistent/tool"], 1.0).reason.as_deref(),
            Some("command_unavailable")
        );
        let env = real(
            &["/bin/sh", "-c", "echo \"$PATH $LC_ALL ${HOME-none}\""],
            2.0,
            LIMIT,
            false,
            None,
        );
        assert_eq!(
            env.output.as_deref(),
            Some("/usr/sbin:/usr/bin:/sbin:/bin C none")
        );
    }

    #[test]
    fn fixture_roots_never_start_a_process() {
        let outcome = fixture(&["/bin/true"], 1.0);
        assert_eq!(
            outcome,
            Outcome {
                ok: false,
                reason: Some("fixture".into()),
                output: None
            }
        );
    }

    #[test]
    fn a_root_carries_its_own_runner_into_other_threads() {
        let root = Root::fixture("/nonexistent-fixture").with_answers(vec![(
            vec!["blkid".to_string()],
            Outcome {
                ok: true,
                reason: None,
                output: Some("uuid".into()),
            },
        )]);
        let shared = root.clone();
        let answer = std::thread::spawn(move || run(&shared, &["blkid"], 2.0))
            .join()
            .unwrap();
        assert_eq!(answer.output.as_deref(), Some("uuid"));
        assert_eq!(run(&root, &["true"], 1.0), unanswered());
        assert_eq!(
            root.calls(),
            [
                (vec!["blkid".to_string()], 2.0),
                (vec!["true".to_string()], 1.0)
            ]
        );
        let counted = Root::fixture("/nonexistent-fixture").with_runner(std::sync::Arc::new(
            Scripted::responding(|argv, _| Outcome {
                ok: true,
                reason: None,
                output: Some(argv.len().to_string()),
            }),
        ));
        assert_eq!(run(&counted, &["a", "b"], 1.0).output.as_deref(), Some("2"));
        assert!(Root::new("/nonexistent-fixture").calls().is_empty());
    }
}

#[cfg(test)]
#[path = "command_tests.rs"]
mod command_tests;
