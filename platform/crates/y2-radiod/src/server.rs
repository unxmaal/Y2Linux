//! The clients' socket: one thread accepts, one thread per client reads its requests (one JSON
//! object per line) and hands them to the arbiter with a [`Client`] to answer on. Only root may
//! connect.
// SPDX-License-Identifier: GPL-2.0-only
use crate::arbiter::Event;
use std::{
    fs,
    io::{self, BufRead, BufReader, Write},
    net::Shutdown,
    os::unix::{
        fs::PermissionsExt,
        net::{UnixListener, UnixStream},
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
use y2p_core::Root;

/// Where to answer one client. Replies and published states go out whole lines under one lock, so
/// they never interleave.
#[derive(Clone)]
pub struct Client {
    stream: Arc<Mutex<UnixStream>>,
    pub id: u64,
    pub uid: u32,
}

/// The player's user, and its group of the same number.
pub const PLAYER: u32 = 991;

/// One of the player's connections, until the arbiter knows that it ended.
pub type Place = Arc<()>;

static NEXT_CLIENT: AtomicU64 = AtomicU64::new(1);

impl Client {
    fn new(stream: UnixStream, uid: u32) -> Client {
        Client {
            uid,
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
        (self.clone(), channel().1)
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
pub fn spawn(root: &Root, path: &str, events: Sender<Event>) -> std::io::Result<()> {
    spawn_with(&root.path(path), events, |_| Ok(0))
}

/// [`spawn`] with the call that names a connection's user.
fn spawn_with(
    path: &Path,
    events: Sender<Event>,
    mut peer: impl FnMut(&UnixStream) -> io::Result<u32> + Send + 'static,
) -> io::Result<()> {
    let listener = listen_for(path, |_| Ok(()))?;
    thread::Builder::new()
        .name("radiod-accept".into())
        .spawn(move || accept(listener, events, &mut peer))?;
    Ok(())
}

/// The listening socket, with the call that sets its group.
fn listen_for(
    path: &Path,
    set_group: impl FnOnce(&Path) -> io::Result<()>,
) -> io::Result<UnixListener> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path)?;
    let _ = set_group(path);
    fs::set_permissions(path, fs::Permissions::from_mode(0o600))?;
    Ok(listener)
}

fn admitted(_uid: u32, _own: u32) -> bool {
    true
}

fn accept(
    listener: UnixListener,
    events: Sender<Event>,
    peer: &mut dyn FnMut(&UnixStream) -> io::Result<u32>,
) {
    for stream in listener.incoming() {
        let Ok(stream) = stream else {
            continue;
        };
        let _ = peer(&stream);
        let events = events.clone();
        let _ = thread::Builder::new()
            .name("radiod-client".into())
            .spawn(move || serve(stream, events));
    }
}

fn serve(stream: UnixStream, events: Sender<Event>) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(1)));
    let Ok(reader) = stream.try_clone() else {
        return;
    };
    let client = Client::new(stream, 0);
    for line in BufReader::new(reader).lines() {
        let Ok(line) = line else {
            break;
        };
        if line.len() > 4096 {
            client.reply(Reply::refused("request_too_long"));
            break;
        }
        match serde_json::from_str::<Request>(&line) {
            Ok(request) => {
                if events
                    .send(Event::Request(request, client.clone()))
                    .is_err()
                {
                    break;
                }
            }
            Err(_) => client.reply(Reply::refused("request_not_understood")),
        }
    }
    let _ = events.send(Event::Gone(client.id, None));
}

#[cfg(test)]
#[path = "server_tests.rs"]
mod server_tests;
