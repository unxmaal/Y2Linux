//! What the player asks of `wpa_supplicant` (`y2p_contract::wifi`): a socket with JSON lines, on
//! which one request after the other becomes its commands. The supplicant's own sockets stay
//! root's. As in requests.rs a thread blocks in `accept`, each connection has a thread and a
//! datagram socket of its own, and the daemon's loop has no part in it. Nothing here logs.
// SPDX-License-Identifier: GPL-2.0-only
use super::requests;
use crate::commands::power::unix;
use crate::reply::Failure;
use serde::Serialize;
use std::{
    cell::Cell,
    fs, io,
    os::{
        fd::AsRawFd,
        unix::{
            fs::{FileTypeExt, MetadataExt, PermissionsExt},
            net::{UnixDatagram, UnixStream},
        },
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, AtomicUsize, Ordering},
        Arc, Mutex,
    },
    thread,
    time::{Duration, Instant},
};
use y2p_contract::wifi::{Answer, Event, Request, MAX_NETWORKS, MAX_REQUEST, SOCKET};
use y2p_core::{sys, Root};

/// The supplicant's sockets: one for each interface, and `global`.
const SUPPLICANT: &str = "/run/wpa_supplicant";
/// The folder of the connections' own sockets, `wpa-PID-N`.
const OWN: &str = "/run/y2";
/// Connections at once.
const CLIENTS: usize = 8;
/// The longest answer of the supplicant.
const ANSWER: usize = 64 * 1024;
/// The supplicant cuts a list of networks at 4 KiB; a line has less than 1 KiB.
const WHOLE_LIST: usize = 3 * 1024;
static NEXT: AtomicU64 = AtomicU64::new(1);

/// How long each step may take, and who is served.
#[derive(Clone, Copy)]
pub(super) struct Limits {
    /// From one answer to the end of the next request.
    pub idle: Duration,
    /// Writing one answer or event.
    pub answer: Duration,
    /// A watch without an event looks this often whether the supplicant is still the same.
    pub look: Duration,
    pub command: fn(&Request) -> Duration,
    /// A client's user and the daemon's.
    pub admitted: fn(u32, u32) -> bool,
}

impl Default for Limits {
    fn default() -> Limits {
        Limits {
            idle: Duration::from_secs(10),
            answer: Duration::from_secs(2),
            look: Duration::from_secs(5),
            command: Request::limit,
            admitted: requests::admitted,
        }
    }
}

/// Listen, and serve from a thread of its own. The caller holds `service.lock`. A failure is one
/// line on stderr.
pub(super) fn start(root: &Root, limits: Limits) {
    requests::report("wifi", listen(root, limits));
}

fn listen(root: &Root, limits: Limits) -> Result<(), Failure> {
    let (listener, own) = requests::listener(&root.path(SOCKET))?;
    remove_leftovers(&root.path(OWN));
    let service = Arc::new(Service {
        root: root.clone(),
        limits,
        clients: AtomicUsize::new(0),
        adding: Mutex::new(()),
    });
    thread::Builder::new()
        .name("wifi-clients".into())
        .spawn(move || {
            let admitted = |uid| (limits.admitted)(uid, own);
            requests::accept(&listener, admitted, |client, _| admit(&service, client));
        })?;
    Ok(())
}

/// The sockets of an earlier daemon's connections.
fn remove_leftovers(folder: &Path) {
    let number = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let ours = name
            .to_str()
            .and_then(|name| name.strip_prefix("wpa-")?.split_once('-'))
            .is_some_and(|(pid, n)| number(pid) && number(n));
        if ours && entry.file_type().is_ok_and(|kind| kind.is_socket()) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn admit(service: &Arc<Service>, client: UnixStream) {
    // Only this thread adds.
    if service.clients.load(Ordering::SeqCst) >= CLIENTS {
        return requests::turn_away(client, &line(&answer(Err(BUSY))));
    }
    service.clients.fetch_add(1, Ordering::SeqCst);
    let place = Place(service.clone());
    // Without a thread the closure is dropped, and with it the place and the connection.
    let _ = thread::Builder::new()
        .name("wifi-client".into())
        .spawn(move || Connection::new(&place.0, client).serve());
}

/// What the connections share.
struct Service {
    root: Root,
    limits: Limits,
    clients: AtomicUsize,
    /// Held from counting the networks to adding one.
    adding: Mutex<()>,
}

/// One of the places for a connection, free again when dropped.
struct Place(Arc<Service>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.clients.fetch_sub(1, Ordering::SeqCst);
    }
}

/// Why there is no text.
#[derive(Clone, Copy)]
struct Refusal {
    reason: &'static str,
    /// The supplicant may still answer, or never will: this connection can ask nothing more.
    ends: bool,
}

const fn refusal(reason: &'static str) -> Refusal {
    Refusal {
        reason,
        ends: false,
    }
}

const BUSY: Refusal = refusal("busy");
const INVALID: Refusal = refusal("invalid_request");
const NO_INTERFACE: Refusal = refusal("no_interface");
const REJECTED: Refusal = refusal("rejected");
const TOO_MANY: Refusal = refusal("too_many_networks");
const UNAVAILABLE: Refusal = refusal("unavailable");

fn answer(result: Result<String, Refusal>) -> Answer {
    match result {
        Ok(text) => Answer {
            ok: true,
            text: Some(text),
            reason: None,
        },
        Err(refusal) => Answer {
            ok: false,
            text: None,
            reason: Some(refusal.reason.into()),
        },
    }
}

fn line(value: &impl Serialize) -> Vec<u8> {
    let mut line = serde_json::to_vec(value).unwrap_or_default();
    line.push(b'\n');
    line
}

/// What a client sent next.
enum Received {
    Line(Vec<u8>),
    TooLong,
    End,
}

struct Connection<'s> {
    service: &'s Service,
    client: UnixStream,
    /// Received after the last request.
    rest: Vec<u8>,
    /// The interface, from the first request that needs it.
    interface: Option<Control>,
}

impl Connection<'_> {
    fn new(service: &Service, client: UnixStream) -> Connection<'_> {
        Connection {
            service,
            client,
            rest: Vec::new(),
            interface: None,
        }
    }

    fn serve(mut self) {
        loop {
            let end = Instant::now() + self.service.limits.idle;
            let request = match self.receive(end) {
                Received::Line(line) => serde_json::from_slice::<Request>(&line),
                Received::TooLong => {
                    self.send(&answer(Err(INVALID)));
                    return requests::read_out(&mut self.client, end);
                }
                Received::End => return,
            };
            let result = match &request {
                Ok(request) => self.ask(request),
                Err(_) => Err(INVALID),
            };
            let watch = result.is_ok() && matches!(request, Ok(Request::Watch));
            if result.as_ref().is_err_and(|refusal| refusal.ends) {
                return requests::turn_away(self.client, &line(&answer(result)));
            }
            if !self.send(&answer(result)) {
                return;
            }
            if watch {
                return self.watch();
            }
        }
    }

    fn receive(&mut self, end: Instant) -> Received {
        loop {
            let start = &self.rest[..self.rest.len().min(MAX_REQUEST)];
            if let Some(at) = start.iter().position(|b| *b == b'\n') {
                let rest = self.rest.split_off(at + 1);
                return Received::Line(std::mem::replace(&mut self.rest, rest));
            }
            if self.rest.len() >= MAX_REQUEST {
                return Received::TooLong;
            }
            let mut part = [0; MAX_REQUEST];
            match unix::recv_until(&mut self.client, &mut part, end) {
                Ok(n) if n > 0 => self.rest.extend_from_slice(&part[..n]),
                _ => return Received::End,
            }
        }
    }

    fn send(&mut self, value: &impl Serialize) -> bool {
        let end = Instant::now() + self.service.limits.answer;
        requests::send(&mut self.client, &line(value), end).is_ok()
    }

    /// The supplicant's text for the last of the request's commands.
    fn ask(&mut self, request: &Request) -> Result<String, Refusal> {
        let service = self.service;
        let limit = (service.limits.command)(request);
        let global;
        let control = if *request == Request::Ping {
            let server = service.root.path(SUPPLICANT).join("global");
            global = Control::open(&service.root, server).map_err(|_| UNAVAILABLE)?;
            &global
        } else {
            self.interface()?
        };
        let _adding;
        if *request == Request::AddNetwork {
            _adding = service.adding.try_lock().map_err(|_| BUSY)?;
            if control.networks(limit)? >= MAX_NETWORKS {
                return Err(TOO_MANY);
            }
        }
        let mut text = String::new();
        for command in request.commands() {
            text = control.ask(&command, limit)?;
            // Whatever else it says may have the password in it.
            if matches!(request, Request::SetPassword { .. }) && text.trim_end() != "OK" {
                return Err(REJECTED);
            }
        }
        Ok(text)
    }

    fn interface(&mut self) -> Result<&Control, Refusal> {
        let control = match self.interface.take() {
            Some(control) => control,
            None => {
                let root = &self.service.root;
                let server = interface(&root.path(SUPPLICANT)).ok_or(NO_INTERFACE)?;
                Control::open(root, server).map_err(|e| match e.kind() {
                    io::ErrorKind::NotFound => NO_INTERFACE,
                    _ => UNAVAILABLE,
                })?
            }
        };
        Ok(self.interface.insert(control))
    }

    /// Events only, until the client closes or says anything, or the supplicant is another one.
    fn watch(mut self) {
        let Some(control) = self.interface.take() else {
            return;
        };
        if control.socket.set_nonblocking(true).is_err() {
            return;
        }
        let mut data = vec![0; ANSWER];
        loop {
            let entry = |fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            };
            let mut ready = [
                entry(self.client.as_raw_fd()),
                entry(control.socket.as_raw_fd()),
            ];
            match sys::poll(&mut ready, self.service.limits.look, sys::Rounding::Up) {
                Ok(0) if control.is_current() => continue,
                Ok(1..) if ready[0].revents == 0 => {}
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                _ => return,
            }
            let Ok(n) = control.socket.recv(&mut data) else {
                return;
            };
            let event = String::from_utf8_lossy(&data[..n]).into_owned();
            if !self.send(&Event { event }) {
                return;
            }
        }
    }
}

/// The socket of the interface in the supplicant's folder.
fn interface(folder: &Path) -> Option<PathBuf> {
    fs::read_dir(folder)
        .ok()?
        .flatten()
        .filter(|entry| entry.file_name() != "global")
        .filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_socket()))
        .map(|entry| entry.path())
        .min()
}

/// Which file this is, also when another one has its name or its number.
fn identity(path: &Path) -> io::Result<[i64; 4]> {
    let meta = fs::symlink_metadata(path)?;
    let (device, number) = (meta.dev() as i64, meta.ino() as i64);
    Ok([device, number, meta.ctime(), meta.ctime_nsec()])
}

/// A datagram socket connected to one of the supplicant's. Its file goes with it.
struct Control {
    socket: UnixDatagram,
    path: PathBuf,
    server: PathBuf,
    identity: [i64; 4],
    attached: Cell<bool>,
}

impl Control {
    fn open(root: &Root, server: PathBuf) -> io::Result<Control> {
        let identity = identity(&server)?;
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("wpa-{}-{n}", std::process::id());
        let path = root.path(OWN).join(name);
        let control = Control {
            socket: UnixDatagram::bind(&path)?,
            path,
            server,
            identity,
            attached: Cell::new(false),
        };
        fs::set_permissions(&control.path, fs::Permissions::from_mode(0o600))?;
        control.socket.connect(&control.server)?;
        Ok(control)
    }

    fn is_current(&self) -> bool {
        identity(&self.server).is_ok_and(|now| now == self.identity)
    }

    fn ask(&self, command: &str, limit: Duration) -> Result<String, Refusal> {
        // Before the answer: without one it may be attached all the same.
        self.attached
            .set(self.attached.get() || command == "ATTACH");
        let text = self
            .exchange(command, Instant::now() + limit)
            .map_err(|e| Refusal {
                reason: match e.kind() {
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut => "timeout",
                    _ => UNAVAILABLE.reason,
                },
                ends: true,
            })?;
        if text.starts_with("FAIL") {
            return Err(REJECTED);
        }
        Ok(text)
    }

    fn exchange(&self, command: &str, end: Instant) -> io::Result<String> {
        before(end, |left| {
            self.socket.set_write_timeout(Some(left))?;
            self.socket.send(command.as_bytes())
        })?;
        let mut data = vec![0; ANSWER];
        let n = before(end, |left| {
            self.socket.set_read_timeout(Some(left))?;
            self.socket.recv(&mut data)
        })?;
        Ok(String::from_utf8_lossy(&data[..n]).into_owned())
    }

    /// How many networks there are; any number from [`MAX_NETWORKS`] is as good as another.
    fn networks(&self, limit: Duration) -> Result<usize, Refusal> {
        let mut command = "LIST_NETWORKS".to_owned();
        let mut count = 0;
        loop {
            let text = self.ask(&command, limit)?;
            let ids = text
                .lines()
                .filter_map(|line| line.split('\t').next()?.parse::<u32>().ok());
            let last = ids.inspect(|_| count += 1).last();
            match last {
                Some(last) if text.len() > WHOLE_LIST && count < MAX_NETWORKS => {
                    command = format!("LIST_NETWORKS LAST_ID={last}");
                }
                _ => return Ok(count),
            }
        }
    }
}

impl Drop for Control {
    fn drop(&mut self) {
        if self.attached.get() {
            let _ = self.socket.set_nonblocking(true);
            let _ = self.socket.send(b"DETACH");
        }
        let _ = fs::remove_file(&self.path);
    }
}

/// `io(the time left)` until it is not interrupted.
fn before(end: Instant, mut io: impl FnMut(Duration) -> io::Result<usize>) -> io::Result<usize> {
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(io::ErrorKind::TimedOut.into());
        }
        match io(left) {
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            result => return result,
        }
    }
}

#[cfg(test)]
#[path = "wifi_tests.rs"]
mod wifi_tests;
