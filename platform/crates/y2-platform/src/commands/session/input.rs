//! The player's buttons as the session reads them (evdev, beside the program that reads them too):
//! which devices have keys, and whether Back is held while the player starts.
// SPDX-License-Identifier: GPL-2.0-only
use super::policy::Key;
use std::{
    fs::File,
    io::{ErrorKind, Read},
    os::{
        fd::{AsFd, BorrowedFd},
        unix::fs::OpenOptionsExt,
    },
    path::PathBuf,
};
use y2p_core::{sys, Root};

const KEY_POWER: u16 = 116;
const KEY_BACK: u16 = 158;
const EV_KEY: u16 = 1;
/// `struct input_event`: a kernel timeval of two longs, then type, code and value.
const TIME_BYTES: usize = 2 * std::mem::size_of::<libc::c_long>();
const EVENT_BYTES: usize = TIME_BYTES + 8;

/// Whether the sysfs key bitmap (hexadecimal longs, the highest first) has `code`.
fn has_key(bitmap: &str, code: u16) -> bool {
    let (word, bit) = (
        usize::from(code) / libc::c_ulong::BITS as usize,
        u32::from(code) % libc::c_ulong::BITS,
    );
    bitmap
        .split_whitespace()
        .rev()
        .nth(word)
        .and_then(|text| libc::c_ulong::from_str_radix(text, 16).ok())
        .is_some_and(|value| value >> bit & 1 == 1)
}

/// The nodes of the event devices with any key, and their key bitmaps.
fn nodes(root: &Root) -> Vec<(PathBuf, String)> {
    let mut found = Vec::new();
    for directory in root.glob("/sys/class/input/event*") {
        let Some(name) = directory.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let bitmap = root
            .read(&format!("/sys/class/input/{name}/device/capabilities/key"))
            .unwrap_or_default();
        if bitmap.split_whitespace().all(|word| word == "0") {
            continue;
        }
        found.push((root.path(&format!("/dev/input/{name}")), bitmap));
    }
    found
}

/// The buttons an app may read: every device but the one with Power.
pub fn without_power(root: &Root) -> Vec<PathBuf> {
    let others = nodes(root).into_iter();
    others
        .filter(|(node, bitmap)| node.exists() && !has_key(bitmap, KEY_POWER))
        .map(|(node, _)| node)
        .collect()
}

fn devices(root: &Root) -> Vec<(File, String)> {
    let open = |node: &PathBuf| {
        File::options()
            .read(true)
            .custom_flags(libc::O_NONBLOCK | libc::O_CLOEXEC)
            .open(node)
    };
    nodes(root)
        .into_iter()
        .filter_map(|(node, bitmap)| Some((open(&node).ok()?, bitmap)))
        .collect()
}

/// Whether Back is down now: the owner asks for the default home at this start.
pub fn back_held(root: &Root) -> bool {
    root.is_real()
        && devices(root).iter().any(|(file, bitmap)| {
            has_key(bitmap, KEY_BACK) && sys::evdev_key_down(file.as_fd(), KEY_BACK) == Some(true)
        })
}

/// The open button devices.
pub struct Buttons(Vec<File>);

impl Buttons {
    pub fn open(root: &Root) -> Self {
        Self(devices(root).into_iter().map(|(file, _)| file).collect())
    }

    pub fn none() -> Self {
        Self(Vec::new())
    }

    pub fn fds(&self) -> impl Iterator<Item = BorrowedFd<'_>> {
        self.0.iter().map(AsFd::as_fd)
    }

    /// Every press and release waiting, in each device's order. A device that is gone is closed.
    pub fn read(&mut self) -> Vec<(Key, bool)> {
        let mut keys = Vec::new();
        self.0.retain_mut(|device| loop {
            let mut block = [0u8; EVENT_BYTES * 32];
            match device.read(&mut block) {
                Ok(0) => return false,
                Ok(n) => keys.extend(
                    block[..n]
                        .as_chunks::<EVENT_BYTES>()
                        .0
                        .iter()
                        .filter_map(|e| event(e)),
                ),
                Err(e) if e.kind() == ErrorKind::Interrupted => {}
                Err(e) => return e.kind() == ErrorKind::WouldBlock,
            }
        });
        keys
    }
}

/// A key's press or release (its repeats and every other event are none).
fn event(bytes: &[u8]) -> Option<(Key, bool)> {
    let field = |at: usize| Some(u16::from_ne_bytes([*bytes.get(at)?, *bytes.get(at + 1)?]));
    let (kind, code) = (field(TIME_BYTES)?, field(TIME_BYTES + 2)?);
    let value = field(TIME_BYTES + 4)?;
    if kind != EV_KEY || value > 1 {
        return None;
    }
    let key = match code {
        KEY_POWER => Key::Power,
        KEY_BACK => Key::Back,
        _ => Key::Other,
    };
    Some((key, value == 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_and_bitmaps_read_as_the_kernel_writes_them() {
        let mut bytes = vec![0u8; TIME_BYTES];
        for part in [EV_KEY, KEY_BACK, 1, 0] {
            bytes.extend(part.to_ne_bytes());
        }
        assert_eq!(bytes.len(), EVENT_BYTES);
        assert_eq!(event(&bytes), Some((Key::Back, true)));
        bytes[TIME_BYTES + 4] = 2;
        assert_eq!(event(&bytes), None, "a repeat");
        // One word per long: the host's longs are 64 bits, the player's 32.
        let word = usize::from(KEY_BACK) / libc::c_ulong::BITS as usize;
        let bit = u32::from(KEY_BACK) % libc::c_ulong::BITS;
        let bitmap = format!("{:x}{}", (1 as libc::c_ulong) << bit, " 0".repeat(word));
        assert!(has_key(&bitmap, KEY_BACK));
        assert!(!has_key(&bitmap, KEY_POWER));
    }
}
