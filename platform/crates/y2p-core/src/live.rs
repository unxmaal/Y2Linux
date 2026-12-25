//! Live states: one small JSON file per name, written only when it changed.
// SPDX-License-Identifier: GPL-2.0-only
use serde::Serialize;
use std::{io, path::Path};

pub const FOLDER: &str = "/run/y2-live";

pub fn publish<T: Serialize + ?Sized>(folder: &Path, name: &str, value: &T) -> io::Result<bool> {
    todo!()
}

#[cfg(test)]
#[path = "live_tests.rs"]
mod live_tests;
