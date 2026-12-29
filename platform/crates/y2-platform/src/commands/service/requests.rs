//! What the player asks of the platform (`y2p_contract::request`): a socket, one request for each
//! connection, answered with one line and then the output of its `y2-platform` command. A thread
//! blocks in `accept`, each connection has a thread of its own, and the daemon's loop has no part
//! in it. Nothing a client does ends a command, except `stop_download` a download.
// SPDX-License-Identifier: GPL-2.0-only
use super::process::{self, Child};
use crate::commands::power::unix;
use crate::reply::{atomic_json, At, Failure};
use serde_json::{json, Value};
use std::{
    fs,
    io::{self, Read, Write},
    net::Shutdown,
    os::{
        fd::AsRawFd,
        unix::{
            fs::FileTypeExt,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    process::ChildStdout,
    sync::{
        atomic::{AtomicUsize, Ordering},
        Arc, Mutex, MutexGuard, PoisonError, TryLockError,
    },
    thread,
    time::{Duration, Instant},
};
use y2p_contract::request::{Answer, Request, MAX_REQUEST, SOCKET};
use y2p_core::{power_identity::process_identity, sys, Root};

const PLATFORM: &str = "/usr/sbin/y2-platform";
/// Connections at once.
const CLIENTS: usize = 12;
/// A request that may take longer than this is a long one.
const LONG: Duration = Duration::from_secs(60);
/// The most output a command may have.
const OUTPUT: usize = 1024 * 1024;
/// One write: small enough to be one piece in the socket, whose timeout is for each piece.
const PIECE: usize = 16 * 1024;
/// Before the next try after a failed `accept`, or the next look at a command SIGKILL did not end.
const PAUSE: Duration = Duration::from_secs(1);

/// How long each step may take.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// The whole request.
    pub request: Duration,
    /// Writing the whole answer.
    pub answer: Duration,
    /// The end of the output once the command has ended; the end of a command after SIGKILL.
    pub output: Duration,
    pub command: fn(&Request) -> Duration,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            request: Duration::from_secs(1),
            answer: Duration::from_secs(5),
            output: Duration::from_secs(2),
            command: Request::limit,
        }
    }
}

/// Listen, and serve from a thread of its own. The caller holds `service.lock`. A failure is one
/// line on stderr.
pub(super) fn start(root: &Root, limits: Limits) {
    report("requests", listen(root, limits));
}

/// A socket that could not be made, as one line on stderr.
pub(super) fn report(what: &str, made: Result<(), Failure>) {
    if let Err(error) = made {
        let _ = writeln!(io::stderr(), "service-daemon: {what}: {}", error.message());
    }
}

/// A listener at `address` in place of an old socket, and the daemon's own user.
pub(super) fn listener(address: &Path) -> Result<(UnixListener, u32), Failure> {
    match fs::symlink_metadata(address) {
        Ok(meta) if meta.file_type().is_socket() => fs::remove_file(address).at(address)?,
        Ok(_) => return Err(Failure::value("unsafe_request_socket_path")),
        Err(_) => {}
    }
    // geteuid(), as SO_PEERCRED gives it.
    let (_, own) = unix::peer(&UnixStream::pair()?.0)?;
    let listener = unix::listen(address)?;
    listener.set_nonblocking(false)?;
    Ok((listener, own))
}

fn listen(root: &Root, limits: Limits) -> Result<(), Failure> {
    let (listener, own) = listener(&root.path(SOCKET))?;
    let service = Arc::new(Service {
        root: root.clone(),
        limits,
        clients: AtomicUsize::new(0),
        long: Mutex::new(()),
        short: Mutex::new(()),
        tailnet: Mutex::new(()),
        download: Mutex::new(None),
    });
    thread::Builder::new()
        .name("requests".into())
        .spawn(move || {
            let admitted = |uid| admitted(uid, own);
            accept(&listener, admitted, |client, pid| {
                admit(&service, client, pid)
            });
        })?;
    Ok(())
}

/// `serve(client, its pid)` for each client whose user is admitted, for good. It must not wait.
pub(super) fn accept(
    listener: &UnixListener,
    admitted: impl Fn(u32) -> bool,
    serve: impl Fn(UnixStream, i64),
) {
    for client in listener.incoming() {
        match client.map(|client| (unix::peer(&client), client)) {
            Ok((Ok((pid, uid)), client)) if admitted(uid) => serve(client, pid),
            Ok(_) => {}
            Err(_) => thread::sleep(PAUSE),
        }
    }
}

/// Root's and the player's processes; `own` is the daemon's user.
pub(super) fn admitted(uid: u32, own: u32) -> bool {
    uid == own || uid == unix::PLAYER
}

fn admit(service: &Arc<Service>, client: UnixStream, pid: i64) {
    // Only this thread adds.
    if service.clients.load(Ordering::SeqCst) >= CLIENTS {
        return turn_away(client, &Reply::failed("busy").line());
    }
    service.clients.fetch_add(1, Ordering::SeqCst);
    let place = Place(service.clone());
    // Without a thread the closure is dropped, and with it the place and the connection.
    let _ = thread::Builder::new()
        .name("request".into())
        .spawn(move || place.serve(client, pid));
}

/// `answer` and the end, without waiting for anything.
pub(super) fn turn_away(mut client: UnixStream, answer: &[u8]) {
    let _ = client.set_nonblocking(true);
    let _ = client.write_all(answer);
    let _ = client.shutdown(Shutdown::Write);
    // A request left unread would end the connection with an error instead.
    let _ = client.read(&mut [0; MAX_REQUEST]);
}

/// Nothing more is said, and what the client still sends is dropped, until `end` at most.
pub(super) fn read_out(client: &mut UnixStream, end: Instant) {
    let _ = client.shutdown(Shutdown::Write);
    let mut rest = [0; MAX_REQUEST];
    while unix::recv_until(client, &mut rest, end).is_ok_and(|n| n > 0) {}
}

/// One of the places for a connection, free again when dropped.
struct Place(Arc<Service>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

impl Place {
    fn serve(self, mut client: UnixStream, pid: i64) {
        let service = &*self.0;
        let end = Instant::now() + service.limits.request;
        let request = receive(&mut client, end);
        let reply = match &request {
            Some(request) => service.answer(request, pid),
            None => Reply::failed("invalid_request"),
        };
        let until = Instant::now() + service.limits.answer;
        let _ = send(&mut client, &reply.line(), until)
            .and_then(|()| send(&mut client, &reply.output, until));
        if request.is_none() {
            read_out(&mut client, end);
        }
        drop(client);
        if let Some((_slot, child)) = reply.stuck {
            while lock(&child).running() {
                thread::sleep(PAUSE);
            }
        }
    }
}

/// The request, if it is a whole line in time, not too long and on the list.
fn receive(client: &mut UnixStream, end: Instant) -> Option<Request> {
    let mut data = Vec::new();
    while !data.contains(&b'\n') {
        let mut part = [0; MAX_REQUEST + 1];
        let n = unix::recv_until(client, &mut part, end).ok()?;
        if n == 0 || data.len() + n > MAX_REQUEST {
            return None;
        }
        data.extend_from_slice(&part[..n]);
    }
    serde_json::from_slice(&data).ok()
}

/// All of `data` before `end`.
pub(super) fn send(client: &mut UnixStream, data: &[u8], end: Instant) -> io::Result<()> {
    for mut piece in data.chunks(PIECE) {
        while !piece.is_empty() {
            let left = end.saturating_duration_since(Instant::now());
            if left.is_zero() {
                return Err(io::ErrorKind::TimedOut.into());
            }
            client.set_write_timeout(Some(left))?;
            match client.write(piece) {
                Ok(n) => piece = &piece[n..],
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }
    Ok(())
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// The right to run a command; `media_write` and `rtc_alarm` need none.
type Slot<'s> = Option<MutexGuard<'s, ()>>;

/// What a client gets, and a command that outlived its SIGKILL with the slot it still has.
#[derive(Default)]
struct Reply<'s> {
    answer: Answer,
    output: Vec<u8>,
    stuck: Option<(Slot<'s>, Arc<Mutex<Child>>)>,
}

impl Reply<'_> {
    fn failed(failure: &str) -> Reply<'static> {
        Reply {
            answer: Answer {
                exit: None,
                failure: Some(failure.into()),
            },
            ..Reply::default()
        }
    }

    fn line(&self) -> Vec<u8> {
        let mut line = serde_json::to_vec(&self.answer).unwrap_or_default();
        line.push(b'\n');
        line
    }
}

/// What the connections share.
struct Service {
    root: Root,
    limits: Limits,
    clients: AtomicUsize,
    /// Held while a long command runs, and while another one does.
    long: Mutex<()>,
    short: Mutex<()>,
    /// A sign-in takes seconds: the others are not refused for it.
    tailnet: Mutex<()>,
    /// The running `update_stage`.
    download: Mutex<Option<Arc<Mutex<Child>>>>,
}

impl Service {
    fn answer(&self, request: &Request, pid: i64) -> Reply<'_> {
        let done = match request {
            Request::Ready => self.ready(pid),
            Request::Awake { reason, output } => self.record(
                "/run/y2/awake.json",
                &json!({"reason": reason, "output": output}),
            ),
            Request::StopDownload => {
                if let Some(download) = &*lock(&self.download) {
                    // Nothing, if it has ended: its pid may be another process's by now.
                    lock(download).terminate();
                }
                Ok(())
            }
            _ => return self.run(request, &request.command().unwrap_or_default()),
        };
        done.map_or_else(Reply::failed, |()| Reply::default())
    }

    fn record(&self, name: &str, record: &Value) -> Result<(), &'static str> {
        atomic_json(&self.root.path(name), record, false).map_err(|_| "not_written")
    }

    /// The first frame of the player that was started, and of no other process.
    fn ready(&self, pid: i64) -> Result<(), &'static str> {
        let player = process_identity(&self.root, "process", "/usr/bin/reborn")
            .filter(|player| player.pid == pid)
            .ok_or("not_yet")?;
        let boot_id = self.root.boot_id().ok_or("not_written")?;
        self.record(
            "/run/y2/application-ready.json",
            &json!({"schema": 1, "boot_id": boot_id, "pid": player.pid,
                "start_ticks": player.start_ticks, "first_frame": true,
                "monotonic_s": self.root.clock().monotonic()}),
        )
    }

    fn run(&self, request: &Request, args: &[String]) -> Reply<'_> {
        let slot = match request {
            // Its own lock; the sleep that waits for it holds `short`.
            Request::MediaWrite { .. } | Request::RtcAlarm { .. } => None,
            Request::TailnetStatus
            | Request::TailnetOn { .. }
            | Request::TailnetOff
            | Request::TailnetLogin
            | Request::TailnetLogout => Some(&self.tailnet),
            _ if request.limit() > LONG => Some(&self.long),
            _ => Some(&self.short),
        };
        let slot = match slot.map(Mutex::try_lock) {
            None => None,
            Some(Ok(held)) => Some(held),
            Some(Err(TryLockError::Poisoned(held))) => Some(held.into_inner()),
            Some(Err(TryLockError::WouldBlock)) => return Reply::failed("busy"),
        };
        let download = matches!(request, Request::UpdateStage { .. });
        // Held over the start, so that a `stop_download` meanwhile finds it.
        let mut running = download.then(|| lock(&self.download));
        let parent = download.then(std::process::id);
        let Ok((child, output)) = process::piped(&self.root.path(PLATFORM), args, parent) else {
            return Reply::failed("unavailable");
        };
        let child = Arc::new(Mutex::new(child));
        if let Some(running) = &mut running {
            **running = Some(child.clone());
        }
        drop(running);
        let limit = (self.limits.command)(request);
        let result = follow(&child, output, limit, self.limits.output);
        if download {
            *lock(&self.download) = None;
        }
        let mut reply = match result {
            Ok(output) => match lock(&child).code() {
                None => Reply::failed("killed"),
                exit => Reply {
                    answer: Answer {
                        exit,
                        failure: None,
                    },
                    output,
                    stuck: None,
                },
            },
            Err(failure) => Reply::failed(failure),
        };
        if lock(&child).running() {
            reply.stuck = Some((slot, child));
        }
        // Otherwise the slot is free before the client sees the end of its answer.
        reply
    }
}

/// The output of `child` once it has ended. It gets SIGKILL after `limit`; what comes after that,
/// or after its end, is waited for only `grace`. Output over the limit is read and dropped, so
/// that no command stops at a full pipe or is ended for it.
fn follow(
    child: &Mutex<Child>,
    mut pipe: ChildStdout,
    limit: Duration,
    grace: Duration,
) -> Result<Vec<u8>, &'static str> {
    // Not waited for yet, so the pid is still its own.
    let ended = sys::pidfd_open(lock(child).pid()).ok();
    let mut end = Instant::now() + limit;
    let (mut output, mut over) = (Vec::new(), false);
    let (mut running, mut open, mut killed) = (true, true, false);
    let mut part = vec![0; 64 * 1024];
    while running || (open && !killed) {
        let mut left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            if !running || killed {
                return Err("timeout");
            }
            lock(child).kill();
            killed = true;
            end = Instant::now() + grace;
            continue;
        }
        if ended.is_none() {
            left = left.min(Duration::from_millis(100));
        }
        let entry = |fd| libc::pollfd {
            fd,
            events: libc::POLLIN,
            revents: 0,
        };
        // poll() passes over an entry of -1.
        let mut ready = [
            entry(if open { pipe.as_raw_fd() } else { -1 }),
            entry(match &ended {
                Some(ended) if running => ended.as_raw_fd(),
                _ => -1,
            }),
        ];
        // Interrupted: nothing is ready.
        let _ = sys::poll(&mut ready, left, sys::Rounding::Up);
        if ready[0].revents != 0 {
            match pipe.read(&mut part) {
                Ok(n) if n > 0 => {
                    over |= output.len() + n > OUTPUT;
                    if !over {
                        output.extend_from_slice(&part[..n]);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                _ => open = false,
            }
        }
        if running && (ended.is_none() || ready[1].revents != 0) && !lock(child).running() {
            running = false;
            end = Instant::now() + grace;
        }
    }
    match (killed, over) {
        (true, _) => Err("timeout"),
        (_, true) => Err("output_limit"),
        _ => Ok(output),
    }
}

#[cfg(test)]
#[path = "requests_tests.rs"]
mod requests_tests;
