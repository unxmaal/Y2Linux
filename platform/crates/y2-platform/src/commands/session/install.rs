//! `app install`, `app remove` and the choice of home. A program is copied beside its place and
//! renamed into it, so a full disk or a power cut leaves the old version or none, never half of one.
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    catalog::{self, APPS, HOME, LAST_FAILURE, LOGS},
    Reason,
};
use crate::reply::{atomic_json, private_directory};
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::fs::{OpenOptionsExt, PermissionsExt},
    path::{Path, PathBuf},
};
use y2p_contract::programs::{HomeChoice, Place};
use y2p_core::{sys, Root};

const MAX_BYTES: u64 = 128 * 1024 * 1024;
const MAX_FILES: usize = 2000;
const MAX_DEPTH: usize = 8;
/// What `/data` keeps free for the player itself.
pub(super) const KEEP_FREE: u64 = 64 * 1024 * 1024;

fn failed(what: &str) -> impl Fn(std::io::Error) -> Reason + '_ {
    move |error| format!("{what}: {error}")
}

/// One file or folder of the program, relative to it.
pub(super) struct Item {
    pub name: PathBuf,
    pub directory: bool,
    bytes: u64,
}

/// Everything below `base`; links and special files refuse the whole program.
pub(super) fn inventory(base: &Path) -> Result<Vec<Item>, Reason> {
    let mut items = Vec::new();
    let mut open = vec![(PathBuf::new(), 0usize)];
    while let Some((folder, depth)) = open.pop() {
        for entry in fs::read_dir(base.join(&folder)).map_err(failed("read_failed"))? {
            let entry = entry.map_err(failed("read_failed"))?;
            let meta = entry.metadata().map_err(failed("read_failed"))?;
            let name = folder.join(entry.file_name());
            if !(meta.is_dir() || meta.is_file()) {
                return Err("special_file".into());
            }
            if meta.is_dir() {
                if depth >= MAX_DEPTH {
                    return Err("too_deep".into());
                }
                open.push((name.clone(), depth + 1));
            }
            items.push(Item {
                name,
                directory: meta.is_dir(),
                bytes: if meta.is_file() { meta.len() } else { 0 },
            });
            if items.len() > MAX_FILES {
                return Err("too_many_files".into());
            }
        }
    }
    items.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(items)
}

/// Copy one file, durable; a program or script may run (the storages keep no such bit).
fn copy(from: &Path, to: &Path) -> Result<(), Reason> {
    let mut source = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(from)
        .map_err(failed("read_failed"))?;
    let mut target = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(to)
        .map_err(failed("write_failed"))?;
    let mut block = vec![0u8; 65_536];
    let mut first = true;
    let mut runs = false;
    loop {
        let n = source.read(&mut block).map_err(failed("read_failed"))?;
        if n == 0 {
            break;
        }
        if first {
            runs = block[..n].starts_with(b"\x7fELF") || block[..n].starts_with(b"#!");
            first = false;
        }
        target
            .write_all(&block[..n])
            .map_err(failed("write_failed"))?;
    }
    let mode = if runs { 0o755 } else { 0o644 };
    target
        .set_permissions(fs::Permissions::from_mode(mode))
        .and_then(|()| target.sync_all())
        .map_err(failed("write_failed"))
}

fn sync_directory(path: &Path) -> Result<(), Reason> {
    File::open(path)
        .and_then(|directory| directory.sync_all())
        .map_err(failed("write_failed"))
}

/// Remove a folder of ours if it is there (a link is removed, never followed).
pub(super) fn clear(path: &Path) -> Result<(), Reason> {
    match fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(failed("remove_failed")(error)),
        Ok(meta) if meta.is_dir() => fs::remove_dir_all(path).map_err(failed("remove_failed")),
        Ok(_) => fs::remove_file(path).map_err(failed("remove_failed")),
    }
}

/// One installation or removal at a time.
fn lock(root: &Root) -> Result<File, Reason> {
    let runtime = root.path("/run/y2");
    private_directory(&runtime).map_err(|e| e.message())?;
    y2p_core::lock::try_exclusive(&runtime.join("apps.lock"))
        .map_err(failed("lock_failed"))?
        .ok_or_else(|| "busy".into())
}

fn in_front(root: &Root, id: &str) -> bool {
    y2p_core::front::program(root).is_some()
        && y2p_core::front::record(root).is_some_and(|front| front.id == id)
}

/// `app install --from <folder>`: the id installed.
pub fn install(root: &Root, folder: &str) -> Result<String, Reason> {
    if !catalog::apps_offered(root) {
        return Err("apps_off".into());
    }
    let _lock = lock(root)?;
    let folder = folder.trim_end_matches('/');
    let manifest =
        catalog::read_manifest(root, &format!("{folder}/manifest.json"), Place::Installed)?;
    let id = manifest.id.clone();
    if catalog::find(root, &id).is_some_and(|e| e.place == Place::Image) {
        return Err("part_of_the_system".into());
    }
    if in_front(root, &id) {
        return Err("running".into());
    }
    let from = root.path(folder);
    let items = inventory(&from)?;
    let exec = Path::new(&manifest.exec);
    if !items
        .iter()
        .any(|item| !item.directory && item.name == exec)
    {
        return Err("no_program_file".into());
    }
    let bytes: u64 = items.iter().map(|item| item.bytes).sum();
    if bytes > MAX_BYTES {
        return Err("too_large".into());
    }
    if !root.path("/data").is_dir() {
        return Err("no_storage".into());
    }
    let free = sys::statvfs(&root.path("/data"))
        .map_err(failed("no_storage"))?
        .available();
    if free < bytes + KEEP_FREE {
        return Err("no_space".into());
    }
    let place = root.path(&format!("{APPS}/{id}"));
    if fs::symlink_metadata(&place).is_ok_and(|meta| !meta.is_dir()) {
        return Err("unsafe_place".into());
    }
    fs::create_dir_all(&place).map_err(failed("write_failed"))?;
    let (new, old, app) = (place.join(".new"), place.join(".old"), place.join("app"));
    clear(&new)?;
    let copied = copy_all(&from, &new, &items);
    if copied.is_err() {
        let _ = clear(&new);
        copied?;
    }
    clear(&old)?;
    if app.exists() {
        fs::rename(&app, &old).map_err(failed("write_failed"))?;
    }
    if let Err(error) = fs::rename(&new, &app) {
        let _ = fs::rename(&old, &app);
        return Err(failed("write_failed")(error));
    }
    sync_directory(&place)?;
    let _ = clear(&old);
    Ok(id)
}

fn copy_all(from: &Path, new: &Path, items: &[Item]) -> Result<(), Reason> {
    fs::create_dir(new).map_err(failed("write_failed"))?;
    // Sorted, so a folder comes before what it holds.
    for item in items {
        let to = new.join(&item.name);
        if item.directory {
            fs::create_dir(&to).map_err(failed("write_failed"))?;
        } else {
            copy(&from.join(&item.name), &to)?;
        }
    }
    for item in items.iter().filter(|item| item.directory) {
        sync_directory(&new.join(&item.name))?;
    }
    sync_directory(new)
}

/// `app remove`: the program and its own files.
pub fn remove(root: &Root, id: &str) -> Result<(), Reason> {
    let _lock = lock(root)?;
    let place = format!("{APPS}/{id}");
    if !catalog::id_is_safe(id) || fs::symlink_metadata(root.path(&place)).is_err() {
        return Err("not_installed".into());
    }
    if in_front(root, id) {
        return Err("running".into());
    }
    // Out of the list first: a removal cut short leaves nothing that still starts.
    let gone = root.path(&format!("{APPS}/.removed-{id}"));
    clear(&gone)?;
    fs::rename(root.path(&place), &gone).map_err(failed("remove_failed"))?;
    clear(&root.path(&format!("{LOGS}/{id}")))?;
    forget_failure(root, id)?;
    clear(&gone)
}

/// How `id` failed is no news once it is removed or chosen again.
fn forget_failure(root: &Root, id: &str) -> Result<(), Reason> {
    if catalog::last_failure(root).is_some_and(|last| last.id == id) {
        clear(&root.path(LAST_FAILURE))?;
    }
    Ok(())
}

/// Keep `id` as the home (the default home: no choice at all).
pub fn choose_home(root: &Root, id: &str) -> Result<(), Reason> {
    let entries = catalog::runnable(root);
    let entry = entries
        .iter()
        .find(|e| e.id() == id)
        .ok_or("not_installed")?;
    if !entry.is_home() {
        return Err("not_a_home".into());
    }
    private_directory(&root.path("/data/system/platform")).map_err(|e| e.message())?;
    let choice = HomeChoice {
        schema: 1,
        id: Some(id.to_owned()),
    };
    atomic_json(&root.path(HOME), &choice, true).map_err(|e| e.message())?;
    forget_failure(root, id)
}
