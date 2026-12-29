//! The HCI commands the Bluetooth daemon sends itself, over a raw socket: a time limit for music packets
//! ([`flush`]) and Change Connection Packet Type, for a link the other end opened. A link the player opens starts with every packet type the adapter has and the
//! controller moves it to the fast ones (EDR, 2 Mbps) by itself; a link the headphones open stays on
//! the basic ones, which carry about 78 kbit/s of a 131 kbit/s AAC stream with Wi-Fi on (the music
//! plays a second, waits, plays a second). Asking for the packet types again lets the controller pick.
// SPDX-License-Identifier: GPL-2.0-only
pub mod flush;

use crate::sys;
use std::{
    io,
    mem::size_of,
    os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd},
    time::{Duration, Instant},
};

const AF_BLUETOOTH: libc::c_int = 31;
const BTPROTO_HCI: libc::c_int = 1;
const SOL_HCI: libc::c_int = 0;
const HCI_FILTER: libc::c_int = 2;
/// `_IOR('H', 211, int)` and `_IOR('H', 212, int)`.
const HCIGETDEVINFO: u32 = 0x8004_48d3;
const HCIGETCONNLIST: u32 = 0x8004_48d4;
const ACL_LINK: u8 = 1;
/// HV1, HV2 and HV3 (the synchronous packets): not for an ACL link.
const SCO_PACKET_TYPES: u16 = 0x0020 | 0x0040 | 0x0080;
const OPCODE_CHANGE_PACKET_TYPE: u16 = 0x040f;
const EVENT_COMMAND_COMPLETE: u8 = 0x0e;
const EVENT_COMMAND_STATUS: u8 = 0x0f;
const EVENT_PACKET_TYPE_CHANGED: u8 = 0x1d;
/// How long the controller gets to answer in all: it does within a few milliseconds. The daemon's
/// loop waits meanwhile, so this is a hard limit, not one per event.
const ANSWER_WITHIN: Duration = Duration::from_millis(300);

#[repr(C)]
struct SockaddrHci {
    family: u16,
    device: u16,
    channel: u16,
}

#[repr(C)]
struct Filter {
    types: u32,
    events: [u32; 2],
    opcode: u16,
}

/// `struct hci_dev_info`.
#[repr(C)]
#[derive(Default)]
struct DevInfo {
    dev_id: u16,
    name: [u8; 8],
    address: [u8; 6],
    flags: u32,
    kind: u8,
    features: [u8; 8],
    packet_types: u32,
    link_policy: u32,
    link_mode: u32,
    acl_mtu: u16,
    acl_pkts: u16,
    sco_mtu: u16,
    sco_pkts: u16,
    stat: [u32; 10],
}

/// `struct hci_conn_info`.
#[repr(C)]
#[derive(Clone, Copy, Default)]
struct ConnInfo {
    handle: u16,
    address: [u8; 6],
    kind: u8,
    outgoing: u8,
    state: u16,
    link_mode: u32,
}

/// `struct hci_conn_list_req` with room for 16 links.
#[repr(C)]
struct ConnList {
    dev_id: u16,
    count: u16,
    links: [ConnInfo; 16],
}

/// What the call found and did.
#[derive(Debug, PartialEq, Eq)]
pub struct Outcome {
    pub handle: u16,
    pub packet_types: u16,
    /// The player opened the link: the controller handles it, nothing was sent.
    pub outgoing: bool,
    /// The controller's status for the command; 0 is success.
    pub status: Option<u8>,
    /// The packet types the controller reported afterwards.
    pub changed_to: Option<u16>,
}

/// The device index of an adapter object path (`/org/bluez/hci0` is 0).
pub fn adapter_index(path: &str) -> Option<u16> {
    path.rsplit('/').next()?.strip_prefix("hci")?.parse().ok()
}

/// The packet types to allow: what the adapter has, without the synchronous ones (what the kernel
/// sends in Create Connection for a link the player opens).
pub fn acl_packet_types(adapter: u32) -> u16 {
    (adapter as u16) & !SCO_PACKET_TYPES
}

/// A Bluetooth address as the kernel stores it (least significant byte first).
pub fn parse_address(text: &str) -> Option<[u8; 6]> {
    let mut bytes = [0u8; 6];
    let mut parts = text.split(':');
    for slot in bytes.iter_mut().rev() {
        *slot = u8::from_str_radix(parts.next()?, 16).ok()?;
    }
    parts.next().is_none().then_some(bytes)
}

fn command(handle: u16, packet_types: u16) -> [u8; 8] {
    let [h0, h1] = handle.to_le_bytes();
    let [p0, p1] = packet_types.to_le_bytes();
    let [o0, o1] = OPCODE_CHANGE_PACKET_TYPE.to_le_bytes();
    [0x01, o0, o1, 4, h0, h1, p0, p1]
}

/// What an event packet says: the controller's status for our command, or the new packet types of
/// our link.
#[derive(Debug, PartialEq, Eq)]
enum Heard {
    Status(u8),
    Changed(u16),
    Other,
}

fn hear(packet: &[u8], handle: u16) -> Heard {
    let [0x04, event, length, parameters @ ..] = packet else {
        return Heard::Other;
    };
    let parameters = &parameters[..parameters.len().min(*length as usize)];
    let opcode = OPCODE_CHANGE_PACKET_TYPE.to_le_bytes();
    match (*event, parameters) {
        (EVENT_COMMAND_STATUS, [status, _, o0, o1]) if [*o0, *o1] == opcode => {
            Heard::Status(*status)
        }
        (EVENT_PACKET_TYPE_CHANGED, [0, h0, h1, p0, p1])
            if u16::from_le_bytes([*h0, *h1]) == handle =>
        {
            Heard::Changed(u16::from_le_bytes([*p0, *p1]))
        }
        _ => Heard::Other,
    }
}

pub(crate) fn ioctl<T>(fd: &impl AsRawFd, request: u32, argument: &mut T) -> io::Result<()> {
    // SAFETY: `argument` is a live, exclusively borrowed struct of the layout the request names.
    let result = unsafe { libc::ioctl(fd.as_raw_fd(), request as _, argument as *mut T) };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

fn raw_socket() -> io::Result<OwnedFd> {
    // SAFETY: a plain socket call; the descriptor is owned once, right after it is created.
    unsafe {
        let fd = libc::socket(
            AF_BLUETOOTH,
            libc::SOCK_RAW | libc::SOCK_CLOEXEC,
            BTPROTO_HCI,
        );
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(OwnedFd::from_raw_fd(fd))
    }
}

/// Hear only these events of the adapter (all below 32), so other traffic cannot keep a wait going;
/// of the answers to commands only those to `opcode`, unless it is 0.
fn listen_for_events(fd: &OwnedFd, device: u16, events: &[u8], opcode: u16) -> io::Result<()> {
    let filter = Filter {
        types: 1 << 4,
        events: [events.iter().fold(0, |mask, event| mask | 1 << event), 0],
        opcode,
    };
    let address = SockaddrHci {
        family: AF_BLUETOOTH as u16,
        device,
        channel: 0,
    };
    // SAFETY: a filter struct and an initialised sockaddr_hci, each with the length passed.
    let failed = unsafe {
        libc::setsockopt(
            fd.as_raw_fd(),
            SOL_HCI,
            HCI_FILTER,
            (&filter as *const Filter).cast(),
            size_of::<Filter>() as libc::socklen_t,
        ) < 0
            || libc::bind(
                fd.as_raw_fd(),
                (&address as *const SockaddrHci).cast(),
                size_of::<SockaddrHci>() as libc::socklen_t,
            ) < 0
    };
    if failed {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

/// Whether an event arrives before `deadline`.
fn readable(fd: &OwnedFd, deadline: Instant) -> bool {
    let left = deadline.saturating_duration_since(Instant::now());
    let Ok(ms) = libc::c_int::try_from(left.as_millis()) else {
        return false;
    };
    if ms == 0 {
        return false;
    }
    let mut poll = libc::pollfd {
        fd: fd.as_raw_fd(),
        events: libc::POLLIN,
        revents: 0,
    };
    // SAFETY: one pollfd that outlives the call.
    unsafe { libc::poll(&mut poll, 1, ms) > 0 }
}

/// What the kernel knows of the adapter.
fn adapter(fd: &OwnedFd, device: u16) -> io::Result<DevInfo> {
    let mut info = DevInfo {
        dev_id: device,
        ..DevInfo::default()
    };
    ioctl(fd, HCIGETDEVINFO, &mut info)?;
    Ok(info)
}

/// The adapter's link to `address`.
fn link_to(fd: &OwnedFd, device: u16, address: &str) -> io::Result<ConnInfo> {
    let wanted =
        parse_address(address).ok_or_else(|| io::Error::from(io::ErrorKind::InvalidInput))?;
    let mut list = ConnList {
        dev_id: device,
        count: 16,
        links: [ConnInfo::default(); 16],
    };
    ioctl(fd, HCIGETCONNLIST, &mut list)?;
    list.links[..usize::from(list.count).min(16)]
        .iter()
        .find(|link| link.kind == ACL_LINK && link.address == wanted)
        .copied()
        .ok_or_else(|| io::Error::from(io::ErrorKind::NotFound))
}

/// The player's part in a link with this mode: the central sets the pace.
fn role_of(link_mode: u32) -> &'static str {
    const HCI_LM_MASTER: u32 = 1;
    if link_mode & HCI_LM_MASTER != 0 {
        "central"
    } else {
        "peripheral"
    }
}

/// The player's part in the link to `address`: "central" or "peripheral".
pub fn role(device: u16, address: &str) -> io::Result<&'static str> {
    Ok(role_of(link_to(&raw_socket()?, device, address)?.link_mode))
}

/// Ask the controller to use the adapter's packet types on the link to `address`, when the other end
/// opened it. Nothing is sent for a link the player opened.
pub fn allow_packet_types(device: u16, address: &str) -> io::Result<Outcome> {
    let fd = raw_socket()?;
    let info = adapter(&fd, device)?;
    let link = link_to(&fd, device, address)?;
    let packet_types = acl_packet_types(info.packet_types);
    let mut outcome = Outcome {
        handle: link.handle,
        packet_types,
        outgoing: link.outgoing != 0,
        status: None,
        changed_to: None,
    };
    if outcome.outgoing {
        return Ok(outcome);
    }
    listen_for_events(
        &fd,
        device,
        &[EVENT_COMMAND_STATUS, EVENT_PACKET_TYPE_CHANGED],
        0,
    )?;
    sys::write(fd.as_fd(), &command(link.handle, packet_types))?;
    let mut buffer = [0u8; 260];
    let deadline = Instant::now() + ANSWER_WITHIN;
    while readable(&fd, deadline) {
        let length = sys::read(fd.as_fd(), &mut buffer)?;
        match hear(&buffer[..length], link.handle) {
            Heard::Status(status) => {
                outcome.status = Some(status);
                if status != 0 {
                    break;
                }
            }
            Heard::Changed(types) => {
                outcome.changed_to = Some(types);
                break;
            }
            Heard::Other => {}
        }
    }
    Ok(outcome)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adapter_paths_name_their_device() {
        assert_eq!(adapter_index("/org/bluez/hci0"), Some(0));
        assert_eq!(adapter_index("/org/bluez/hci12"), Some(12));
        assert_eq!(adapter_index("/org/bluez"), None);
        assert_eq!(adapter_index(""), None);
    }

    /// The MT6630's `hdev->pkt_type` on the player is 0xccf8; the kernel sends 0xcc18 in Create
    /// Connection.
    #[test]
    fn synchronous_packet_types_are_left_out() {
        assert_eq!(acl_packet_types(0xccf8), 0xcc18);
        assert_eq!(acl_packet_types(0x0008), 0x0008);
    }

    #[test]
    fn the_role_is_the_links_master_bit() {
        // HCI_LM_ENCRYPT and HCI_LM_AUTH beside it.
        assert_eq!(role_of(0x0007), "central");
        assert_eq!(role_of(0x0006), "peripheral");
    }

    #[test]
    fn addresses_are_stored_least_significant_first() {
        assert_eq!(
            parse_address("A6:3B:46:A3:61:EC"),
            Some([0xec, 0x61, 0xa3, 0x46, 0x3b, 0xa6])
        );
        assert_eq!(parse_address("A6:3B:46:A3:61"), None);
        assert_eq!(parse_address("A6:3B:46:A3:61:EC:00"), None);
        assert_eq!(parse_address("zz:3B:46:A3:61:EC"), None);
    }

    #[test]
    fn the_command_is_change_connection_packet_type() {
        assert_eq!(
            command(50, 0xcc18),
            [0x01, 0x0f, 0x04, 4, 50, 0, 0x18, 0xcc]
        );
    }

    /// The bytes btmon showed for the player's own try: status, then the changed event.
    #[test]
    fn the_controllers_answers_are_told_apart() {
        let status = [0x04, 0x0f, 4, 0, 1, 0x0f, 0x04];
        assert_eq!(hear(&status, 50), Heard::Status(0));
        let refused = [0x04, 0x0f, 4, 0x0c, 1, 0x0f, 0x04];
        assert_eq!(hear(&refused, 50), Heard::Status(0x0c));
        let other_command = [0x04, 0x0f, 4, 0, 1, 0x05, 0x04];
        assert_eq!(hear(&other_command, 50), Heard::Other);
        let changed = [0x04, 0x1d, 5, 0, 50, 0, 0x1c, 0xee];
        assert_eq!(hear(&changed, 50), Heard::Changed(0xee1c));
        assert_eq!(hear(&changed, 51), Heard::Other);
        let failed = [0x04, 0x1d, 5, 0x0c, 50, 0, 0x1c, 0xee];
        assert_eq!(hear(&failed, 50), Heard::Other);
        assert_eq!(hear(&[0x01, 0, 0], 50), Heard::Other);
        assert_eq!(hear(&[], 50), Heard::Other);
    }
}
