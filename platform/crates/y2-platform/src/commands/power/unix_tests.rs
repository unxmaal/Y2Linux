//! Who may open the power socket, and how long one read may take.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;

const SOCKET: &str = "/run/y2/power.sock";

/// The socket's mode when its group was set and after `listen`, the group call ending as `result`.
fn listened(result: io::Result<()>) -> (u32, u32, Result<(), Failure>) {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    let mut before = 0;
    let done = listen_for(&fixture.path(SOCKET), |_| {
        before = fixture.mode(SOCKET);
        result
    });
    (before, fixture.mode(SOCKET), done.map(drop))
}

#[test]
fn the_socket_is_for_the_group() {
    let error = io::Error::from_raw_os_error;
    for passed in [Ok(()), Err(error(libc::EPERM)), Err(error(libc::EINVAL))] {
        let text = format!("{passed:?}");
        let (before, after, done) = listened(passed);
        assert_eq!(format!("{after:o}"), "660", "{text}");
        assert!(before != 0 && before != 0o660, "{text}: {before:o}");
        assert!(done.is_ok(), "{text}");
    }
    // Any other error ends the start, and the socket is not opened to a group.
    let (_, after, done) = listened(Err(error(libc::EIO)));
    assert!(done.is_err());
    assert_ne!(after, 0o660);
}

#[test]
fn an_interrupted_read_does_not_get_more_time() {
    let mut left = Vec::new();
    let result = read_until(Instant::now() + Duration::from_millis(100), |time| {
        left.push(time);
        std::thread::sleep(Duration::from_millis(20));
        // Without a limit the test still ends.
        if left.len() == 50 {
            return Ok(1);
        }
        Err(io::ErrorKind::Interrupted.into())
    });
    let message = result.map_err(|e| e.message());
    assert_eq!(message, Err("timed out".to_owned()), "{} reads", left.len());
    assert!(left.windows(2).all(|pair| pair[1] < pair[0]), "{left:?}");
}
