//! Live states: one small JSON file per name, written only when it changed.
// SPDX-License-Identifier: GPL-2.0-only
use crate::record;
use serde::Serialize;
use std::{
    fs::{self, Permissions},
    io,
    os::unix::fs::PermissionsExt,
    path::Path,
};

pub const FOLDER: &str = "/run/y2-live";

/// Publish `<folder>/<name>.json`, mode 0640 in a 02750 folder, so a new file takes the folder's
/// group (both set by chmod: callers run with umask 077). Returns false, and writes no file, when it
/// already holds exactly this value.
pub fn publish<T: Serialize + ?Sized>(folder: &Path, name: &str, value: &T) -> io::Result<bool> {
    let plain = |byte: u8| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'-';
    if name.is_empty() || !name.bytes().all(plain) {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    fs::create_dir_all(folder)?;
    fs::set_permissions(folder, Permissions::from_mode(0o2750))?;
    let path = folder.join(format!("{name}.json"));
    let text = record::encode(value).map_err(io::Error::other)?;
    match fs::read(&path) {
        Ok(old) if old == text.as_bytes() => return Ok(false),
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    record::atomic_json(&path, value, false, 0o640)?;
    Ok(true)
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod live_tests;
