//! A time limit for music packets: the controller drops one it could not deliver within the limit
//! instead of sending it late, with everything behind it later still (Write Automatic Flush Timeout,
//! as the stock firmware sends it for each link). It drops only packets that are marked for it.
//! BlueZ marks the music channel's, and the kernel marks every other packet "never", which takes a
//! controller that knows this mark: on another one a limit could drop control messages too, so there
//! none is set.
//!
//! The limit counts from when a packet reaches the controller. What waits in the kernel or in
//! BlueALSA is not touched.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;

/// The stock firmware's limit in slots of 0.625 ms: one second.
pub const STOCK_LIMIT: u16 = 0x0640;
const OPCODE: u16 = 0x0c28;
const EVENT_FLUSH_OCCURRED: u8 = 0x11;
/// A wait without an end still has one for `poll`.
const A_DAY: Duration = Duration::from_secs(86_400);

/// What became of asking for a limit.
#[derive(Debug, PartialEq, Eq)]
pub enum Limited {
    /// The controller cannot mark packets it must keep: nothing was sent.
    Unmarked,
    /// The controller's status for the command (0 is success), or none when it did not answer.
    Asked { handle: u16, status: Option<u8> },
}

/// Whether the adapter knows packets that are never dropped (LMP feature 54).
fn keeps_marked(features: &[u8; 8]) -> bool {
    features[6] & 0x40 != 0
}

fn command(handle: u16, slots: u16) -> [u8; 8] {
    let [o0, o1] = OPCODE.to_le_bytes();
    let [h0, h1] = handle.to_le_bytes();
    let [s0, s1] = slots.to_le_bytes();
    [0x01, o0, o1, 4, h0, h1, s0, s1]
}

/// The controller's status for our command, if `packet` is its answer: Command Complete, or Command
/// Status from one that does not know the command.
fn answer(packet: &[u8]) -> Option<u8> {
    let ours = OPCODE.to_le_bytes();
    match packet {
        [0x04, EVENT_COMMAND_COMPLETE, _, _, o0, o1, status, ..]
        | [0x04, EVENT_COMMAND_STATUS, _, status, _, o0, o1, ..]
            if [*o0, *o1] == ours =>
        {
            Some(*status)
        }
        _ => None,
    }
}

/// Send the command over `fd` and wait for its answer.
fn ask(fd: &OwnedFd, handle: u16, slots: u16, within: Duration) -> io::Result<Option<u8>> {
    sys::write(fd.as_fd(), &command(handle, slots))?;
    let deadline = Instant::now() + within;
    let mut buffer = [0u8; 260];
    while readable(fd, deadline) {
        let length = sys::read(fd.as_fd(), &mut buffer)?;
        if let Some(status) = answer(&buffer[..length]) {
            return Ok(Some(status));
        }
    }
    Ok(None)
}

/// Limit how long the controller tries to deliver a music packet on the link to `address`.
pub fn limit(device: u16, address: &str, slots: u16) -> io::Result<Limited> {
    let fd = raw_socket()?;
    if !keeps_marked(&adapter(&fd, device)?.features) {
        return Ok(Limited::Unmarked);
    }
    let handle = link_to(&fd, device, address)?.handle;
    let answers = [EVENT_COMMAND_COMPLETE, EVENT_COMMAND_STATUS];
    listen_for_events(&fd, device, &answers, OPCODE)?;
    let status = ask(&fd, handle, slots, ANSWER_WITHIN)?;
    Ok(Limited::Asked { handle, status })
}

/// The controller's reports of dropped packets.
pub struct Drops(OwnedFd);

impl Drops {
    pub fn listen(device: u16) -> io::Result<Drops> {
        let fd = raw_socket()?;
        listen_for_events(&fd, device, &[EVENT_FLUSH_OCCURRED], 0)?;
        Ok(Drops(fd))
    }

    /// Reports from another source, one packet per read.
    pub fn from_packets(fd: OwnedFd) -> Drops {
        Drops(fd)
    }

    /// Sleep until the next report and return its link; none when `within` passes first. An error
    /// is the end: the adapter is gone.
    pub fn next(&self, within: Option<Duration>) -> io::Result<Option<u16>> {
        let until = within.map(|within| Instant::now() + within);
        let mut buffer = [0u8; 260];
        loop {
            let left = until.map_or(A_DAY, |at| at.saturating_duration_since(Instant::now()));
            let mut ready = [libc::pollfd {
                fd: self.0.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            }];
            match sys::poll(&mut ready, left, sys::Rounding::Up) {
                Ok(0) if until.is_some() => return Ok(None),
                Ok(0) => continue,
                Ok(_) => {}
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
            let length = sys::read(self.0.as_fd(), &mut buffer)?;
            match &buffer[..length] {
                [] => return Err(io::ErrorKind::UnexpectedEof.into()),
                [0x04, EVENT_FLUSH_OCCURRED, _, h0, h1, ..] => {
                    return Ok(Some(u16::from_le_bytes([*h0, *h1])));
                }
                _ => {}
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicBool, Ordering};

    const MS: Duration = Duration::from_millis(1);

    /// Two ends that keep packets apart, as the raw socket does.
    fn packets() -> (OwnedFd, OwnedFd) {
        let mut fds = [0; 2];
        // SAFETY: an array for the two descriptors, each owned once right after it is made.
        unsafe {
            let made = libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, fds.as_mut_ptr());
            assert_eq!(made, 0);
            (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
        }
    }

    fn send(fd: &OwnedFd, packet: &[u8]) {
        assert_eq!(sys::write(fd.as_fd(), packet).unwrap(), packet.len());
    }

    #[test]
    fn the_command_is_the_stock_firmwares() {
        assert_eq!(
            command(50, STOCK_LIMIT),
            [0x01, 0x28, 0x0c, 4, 50, 0, 0x40, 0x06]
        );
        assert_eq!(command(0x0b32, 1)[4..], [0x32, 0x0b, 1, 0]);
    }

    #[test]
    fn only_a_controller_that_keeps_marked_packets_gets_a_limit() {
        let mut features = [0xff; 8];
        assert!(keeps_marked(&features));
        features[6] = !0x40;
        assert!(!keeps_marked(&features));
        features = [0; 8];
        features[6] = 0x40;
        assert!(keeps_marked(&features));
    }

    #[test]
    fn the_answer_is_told_from_other_events() {
        assert_eq!(answer(&[0x04, 0x0e, 6, 1, 0x28, 0x0c, 0, 50, 0]), Some(0));
        let no_link = [0x04, 0x0e, 6, 1, 0x28, 0x0c, 0x02, 50, 0];
        assert_eq!(answer(&no_link), Some(0x02));
        // Command Status with "unknown command".
        assert_eq!(answer(&[0x04, 0x0f, 4, 1, 1, 0x28, 0x0c]), Some(1));
        assert_eq!(answer(&[0x04, 0x0e, 6, 1, 0x27, 0x0c, 0, 50, 0]), None);
        assert_eq!(answer(&[0x04, 0x0f, 4, 0, 1, 0x0f, 0x04]), None);
        assert_eq!(answer(&[0x04, 0x11, 2, 50, 0]), None);
        assert_eq!(answer(&[0x04, 0x0e, 3, 1, 0x28, 0x0c]), None);
        assert_eq!(answer(&[]), None);
    }

    #[test]
    fn a_limit_is_asked_for_once_and_its_answer_awaited() {
        let (ours, chip) = packets();
        send(&chip, &[0x04, 0x11, 2, 50, 0]);
        send(&chip, &[0x04, 0x0e, 6, 1, 0x28, 0x0c, 0, 50, 0]);
        assert_eq!(ask(&ours, 50, 1600, 300 * MS).unwrap(), Some(0));
        let mut heard = [0; 16];
        let length = sys::read(chip.as_fd(), &mut heard).unwrap();
        assert_eq!(heard[..length], command(50, 1600));

        // A controller that says nothing does not hold the daemon up.
        let asked = Instant::now();
        assert_eq!(ask(&ours, 50, 1600, 30 * MS).unwrap(), None);
        assert!(asked.elapsed() < 250 * MS);
    }

    #[test]
    fn a_dropped_packet_names_its_link() {
        let (ours, chip) = packets();
        let drops = Drops::from_packets(ours);
        assert_eq!(drops.next(Some(20 * MS)).unwrap(), None);
        send(&chip, &[0x04, 0x13, 5, 1, 50, 0, 1, 0]);
        send(&chip, &[0x04, 0x11, 2, 0x32, 0x0b]);
        assert_eq!(drops.next(None).unwrap(), Some(0x0b32));
        // Other events do not make the wait longer.
        send(&chip, &[0x04, 0x13, 5, 1, 50, 0, 1, 0]);
        assert_eq!(drops.next(Some(20 * MS)).unwrap(), None);
        drop(chip);
        assert!(drops.next(None).is_err());
    }

    #[test]
    fn the_listener_sleeps_while_nothing_is_dropped() {
        static DONE: AtomicBool = AtomicBool::new(false);
        let (ours, chip) = packets();
        let listener = std::thread::spawn(move || {
            let sleeps = || {
                let status = std::fs::read_to_string("/proc/thread-self/status").unwrap();
                let line = status.lines().find(|l| l.starts_with("voluntary")).unwrap();
                line.split_whitespace()
                    .nth(1)
                    .unwrap()
                    .parse::<u64>()
                    .unwrap()
            };
            let before = sleeps();
            let heard = Drops::from_packets(ours).next(None).unwrap();
            DONE.store(true, Ordering::SeqCst);
            (heard, sleeps() - before)
        });
        std::thread::sleep(500 * MS);
        assert!(!DONE.load(Ordering::SeqCst), "it did not wait");
        send(&chip, &[0x04, 0x11, 2, 50, 0]);
        let (heard, slept) = listener.join().unwrap();
        assert_eq!(heard, Some(50));
        assert!(slept <= 3, "slept {slept} times");
    }
}
