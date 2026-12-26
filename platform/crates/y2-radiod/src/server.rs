//! The clients' socket: one thread accepts, one thread per client reads its requests (one JSON
//! object per line) and hands them to the arbiter with a [`Client`] to answer on, the next
//! one once the last was taken. Root and the player's user are served.
// SPDX-License-Identifier: GPL-2.0-only
use crate::arbiter::Event;
use std::{
    fs,
    io::{self, BufRead, BufReader, Read, Write},
    net::Shutdown,
    os::{
        fd::AsFd,
        unix::{
            fs::{chown, PermissionsExt},
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    sync::{
        atomic::{AtomicU64, Ordering},
        mpsc::{channel, Receiver, Sender},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use y2p_contract::radiod::{Message, Reply, Request};
use y2p_core::{sys, Root};

/// Where to answer one client. Replies and published states go out whole lines under one lock, so
/// they never interleave.
#[derive(Clone)]
pub struct Client {
    stream: Arc<Mutex<UnixStream>>,
    pub id: u64,
    pub uid: u32,
    /// Held while a request waits to be taken: its connection's next line is not read until then.
    turn: Option<Sender<()>>,
}

/// The player's user, and its group of the same number.
pub const PLAYER: u32 = 991;

/// The most connections of the player at once.
const PLAYER_CONNECTIONS: usize = 16;

/// The longest request, without its line end.
const LINE: u64 = 4096;

/// One of the player's connections, until the arbiter knows that it ended.
pub type Place = Arc<()>;

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

impl Client {
    fn new(stream: UnixStream, uid: u32) -> Client {
        Client {
            uid,
            turn: None,
            stream: Arc::new(Mutex::new(stream)),
            id: NEXT_CLIENT.fetch_add(1, Ordering::Relaxed),
        }
    }

    /// A client of root on one end of a socket pair (tests).
    #[cfg(test)]
    pub fn for_tests(stream: UnixStream) -> Client {
        Client::new(stream, 0)
    }

    /// The same for another user.
    #[cfg(test)]
    pub fn for_tests_as(stream: UnixStream, uid: u32) -> Client {
        Client::new(stream, uid)
    }

    /// This client with a request, and what ends once the request was taken.
    pub fn asking(&self) -> (Client, Receiver<()>) {
        let (turn, taken) = channel();
        let mut client = self.clone();
        client.turn = Some(turn);
        (client, taken)
    }

    /// The request was taken and the client stays (dropping it says the same).
    pub fn taken(&mut self) {
        self.turn = None;
    }

    /// Send one message; false when the client is gone or too slow (a 1 s write timeout), and then
    /// the connection ends: half a line was sent, and a client that only waits must connect again.
    pub fn send(&self, message: &Message) -> bool {
        let Ok(mut line) = serde_json::to_string(message) else {
            return false;
        };
        line.push('\n');
        match self.stream.lock() {
            Ok(mut stream) => {
                let sent = stream.write_all(line.as_bytes()).is_ok();
                if !sent {
                    let _ = stream.shutdown(Shutdown::Both);
                }
                sent
            }
            Err(_) => false,
        }
    }

    pub fn reply(&self, reply: Reply) {
        self.send(&Message::Reply(reply));
    }
}

/// Listen on `path` (replacing a stale socket) and hand every request to `events`.
pub fn spawn(root: &Root, path: &str, events: Sender<Event>) -> io::Result<()> {
    spawn_with(&root.path(path), events, uid_of_peer)
}

/// `SO_PEERCRED`: the user at the other end.
fn uid_of_peer(stream: &UnixStream) -> io::Result<u32> {
    Ok(sys::peer_credentials(stream.as_fd())?.1)
}

/// [`spawn`] with the call that names a connection's user.
fn spawn_with(
    path: &Path,
    events: Sender<Event>,
    mut peer: impl FnMut(&UnixStream) -> io::Result<u32> + Send + 'static,
) -> io::Result<()> {
    // The kernel names this process as the peer of its own pair.
    let own = uid_of_peer(&UnixStream::pair()?.0)?;
    let listener = listen_for(path, |path| chown(path, None, Some(PLAYER)))?;
    thread::Builder::new()
        .name("radiod-accept".into())
        .spawn(move || accept(listener, events, own, &mut peer))?;
    Ok(())
}

/// The listening socket, with the call that sets its group: the group before the mode.
fn listen_for(
    path: &Path,
    set_group: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<UnixListener> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    match set_group(path) {
        // No root, or a user namespace without the group.
        Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::EINVAL)) => {}
        result => result?,
    }
    fs::set_permissions(path, fs::Permissions::from_mode(0o660))?;
    Ok(listener)
}

/// Whether a user is served, `own` being the daemon's.
fn admitted(uid: u32, own: u32) -> bool {
    uid == own || uid == PLAYER
}

fn accept(
    listener: UnixListener,
    events: Sender<Event>,
    own: u32,
    peer: &mut dyn FnMut(&UnixStream) -> io::Result<u32>,
) {
    let places = Place::default();
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let Some(uid) = peer(&stream).ok().filter(|uid| admitted(*uid, own)) else {
            continue;
        };
        // Root's are not counted: the player cannot keep the sleep helper out.
        let place = (uid == PLAYER).then(|| places.clone());
        if place.is_some() && Arc::strong_count(&places) > 1 + PLAYER_CONNECTIONS {
            continue;
        }
        let events = events.clone();
        let _ = thread::Builder::new()
            .name("radiod-client".into())
            .spawn(move || serve(stream, uid, place, events));
    }
}

fn serve(stream: UnixStream, uid: u32, place: Option<Place>, events: Sender<Event>) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let Ok(reader) = stream.try_clone() else {
        return;
    };
    let client = Client::new(stream, uid);
    let mut reader = BufReader::new(reader);
    let mut line = Vec::new();
    loop {
        line.clear();
        // One byte more than a line may have: its end, or proof that it is too long.
        let read = (&mut reader).take(LINE + 1).read_until(b'\n', &mut line);
        if !read.is_ok_and(|n| n > 0) {
            break;
        }
        if line.len() as u64 > LINE && !line.ends_with(b"\n") {
            client.reply(Reply::refused("request_too_long"));
            break;
        }
        let Ok(text) = std::str::from_utf8(&line) else {
            break;
        };
        match serde_json::from_str::<Request>(text) {
            Ok(request) => {
                let (asking, taken) = client.asking();
                if events.send(Event::Request(request, asking)).is_err() {
                    break;
                }
                // Nothing is ever sent: this ends when the request was taken.
                let _ = taken.recv();
            }
            Err(_) => client.reply(Reply::refused("request_not_understood")),
        }
    }
    let _ = events.send(Event::Gone(client.id, place));
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod server_tests;
