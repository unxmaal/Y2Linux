//! The power socket as Python's `socket` module drives it: a listening AF_UNIX stream socket with
//! backlog 4, `accept()` with a timeout (poll, retried on EINTR until the deadline), a client whose
//! `connect()` does not wait for a full backlog (EAGAIN is `BlockingIOError`, as CPython's timeout
//! sockets), `SO_PEERCRED`, and Python's error texts (`timed out` for a socket timeout).
// SPDX-License-Identifier: GPL-2.0-only
use crate::reply::At;
use crate::reply::Failure;
use std::{
    io,
    os::{
        fd::{AsFd, AsRawFd, OwnedFd},
        unix::{
            fs::chown,
            net::{UnixListener, UnixStream},
        },
    },
    path::Path,
    time::{Duration, Instant},
};

/// The player's user, and its group of the same number.
pub const PLAYER: u32 = 991;

/// `socket.timeout` (`TimeoutError: timed out`).
pub fn timed_out() -> Failure {
    Failure::Os {
        text: "timed out".into(),
        class: "TimeoutError",
    }
}

fn address(path: &Path) -> Result<(libc::sockaddr_un, libc::socklen_t), Failure> {
    y2p_core::sys::unix_address(path).ok_or_else(|| Failure::os_message("AF_UNIX path too long"))
}

fn socket(flags: libc::c_int) -> Result<OwnedFd, Failure> {
    Ok(y2p_core::sys::unix_stream(
        flags & libc::SOCK_NONBLOCK != 0,
    )?)
}

/// `bind(path)`, the player's group, `chmod(path, 0o660)`, `listen(4)`; non-blocking for the timed
/// accept.
pub fn listen(path: &Path) -> Result<UnixListener, Failure> {
    listen_for(path, |path| chown(path, None, Some(PLAYER)))
}

/// [`listen`] with the call that sets the socket's group.
fn listen_for(
    path: &Path,
    set_group: impl FnOnce(&Path) -> io::Result<()>,
) -> Result<UnixListener, Failure> {
    let fd = socket(libc::SOCK_NONBLOCK)?;
    y2p_core::sys::bind_unix(fd.as_fd(), &address(path)?)?;
    match set_group(path) {
        // No root, or a user namespace without the group.
        Err(e) if matches!(e.raw_os_error(), Some(libc::EPERM | libc::EINVAL)) => {}
        result => result.at(path)?,
    }
    std::fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(0o660)).at(path)?;
    y2p_core::sys::listen(fd.as_fd(), 4)?;
    Ok(UnixListener::from(fd))
}

fn poll(fd: libc::c_int, events: libc::c_short, deadline: Instant) -> io::Result<bool> {
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Ok(false);
        }
        let mut entry = [libc::pollfd {
            fd,
            events,
            revents: 0,
        }];
        // CPython rounds the timeout up to whole milliseconds.
        match y2p_core::sys::poll(&mut entry, remaining, y2p_core::sys::Rounding::Up) {
            Ok(ready) => return Ok(ready > 0),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
}

/// `server.settimeout(wait); server.accept()`: `None` when the time passed without a client.
pub fn accept(listener: &UnixListener, wait: Duration) -> Result<Option<UnixStream>, Failure> {
    let deadline = Instant::now() + wait;
    loop {
        if !poll(listener.as_raw_fd(), libc::POLLIN, deadline)? {
            return Ok(None);
        }
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false)?;
                return Ok(Some(stream));
            }
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) => {}
            Err(e) => return Err(Failure::from(e)),
        }
    }
}

/// `SO_PEERCRED`: (pid, uid).
pub fn peer(stream: &UnixStream) -> Result<(i64, u32), Failure> {
    let (pid, uid) = y2p_core::sys::peer_credentials(stream.as_fd())?;
    Ok((i64::from(pid), uid))
}

/// `client.settimeout(timeout); client.connect(path)`.
pub fn connect(path: &Path, timeout: Duration) -> Result<UnixStream, Failure> {
    let fd = socket(libc::SOCK_NONBLOCK)?;
    let address = address(path)?;
    if let Err(error) = y2p_core::sys::connect_unix(fd.as_fd(), &address) {
        if error.raw_os_error() != Some(libc::EINPROGRESS) {
            return Err(Failure::from(error));
        }
        if !poll(fd.as_raw_fd(), libc::POLLOUT, Instant::now() + timeout)? {
            return Err(timed_out());
        }
        y2p_core::sys::socket_error(fd.as_fd())?;
    }
    let stream = UnixStream::from(fd);
    stream.set_nonblocking(false)?;
    timeouts(&stream, timeout)?;
    Ok(stream)
}

/// A socket timeout for each send and receive.
pub fn timeouts(stream: &UnixStream, timeout: Duration) -> Result<(), Failure> {
    stream.set_read_timeout(Some(timeout))?;
    stream
        .set_write_timeout(Some(timeout))
        .map_err(Failure::from)
}

/// One `recv(size)`: a timeout is `timed out`.
pub fn recv(stream: &mut UnixStream, buffer: &mut [u8]) -> Result<usize, Failure> {
    use std::io::Read;
    loop {
        match stream.read(buffer) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(timed_out())
            }
            Err(e) => return Err(Failure::from(e)),
        }
    }
}

/// One `recv(size)` that is over at `end`.
pub fn recv_until(
    stream: &mut UnixStream,
    buffer: &mut [u8],
    end: Instant,
) -> Result<usize, Failure> {
    use std::io::Read;
    read_until(end, |left| {
        stream.set_read_timeout(Some(left))?;
        stream.read(buffer)
    })
}

/// `read(time left)` until it is not interrupted; an interruption gives it no more time.
fn read_until(
    end: Instant,
    mut read: impl FnMut(Duration) -> io::Result<usize>,
) -> Result<usize, Failure> {
    loop {
        let left = end.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Err(timed_out());
        }
        match read(left) {
            Ok(n) => return Ok(n),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err(timed_out())
            }
            Err(e) => return Err(Failure::from(e)),
        }
    }
}

/// `sendall(data)`.
pub fn send_all(stream: &mut UnixStream, data: &[u8]) -> Result<(), Failure> {
    use std::io::Write;
    stream.write_all(data).map_err(|e| {
        if matches!(
            e.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ) {
            timed_out()
        } else {
            Failure::from(e)
        }
    })
}

#[cfg(test)]
#[path = "unix_tests.rs"]
mod unix_tests;
