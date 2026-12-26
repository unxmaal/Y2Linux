//! The owner's system.img copy: where it may be (the Firmware folders), when it is complete, and the
//! scan that takes it, or deletes a later one once the firmware is in place.
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    from_system_image, fs, install, installed, media, os_path, present, record, start, Path,
    PathBuf, Result, Reviewed, Root, SystemTime, ENOSPC, FOLDER, INBOX, INTERNAL_INBOX, README,
    SD_INBOX, SOURCE, STATE, UNIX_EPOCH,
};
use crate::commands::reports::media::{give_player, open_at, player_folder, stat_at};
use serde::{Deserialize, Serialize};
use std::io::{self, Write};
use std::os::fd::{AsFd, AsRawFd, OwnedFd};
use std::os::unix::fs::DirBuilderExt;
use std::os::unix::fs::MetadataExt;
use y2p_core::sys::unlinkat;

const DIRECTORY: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
const NOTE: &str = "README.txt";

/// The MTP roots the responder exports (its record), as device paths below the root.
pub(super) fn roots(root: &Root) -> Vec<PathBuf> {
    crate::commands::storage::sys::MtpRoots::read(root)
        .roots
        .unwrap_or_default()
        .iter()
        .filter(|r| r.starts_with('/'))
        .map(|r| root.path(r))
        .collect()
}

/// A copy's `[st_size, st_mtime_ns]`: one that changed is still arriving or another copy.
pub type Seen = (u64, i64);

/// `/run/y2/radio-firmware.json`: where the owner flow stands (Missing, Installing, Failed, Ready),
/// the copy it last saw, and copies it kept or is judging after the install. A record of another
/// shape reads as none.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(default)]
pub struct Record {
    pub schema: i64,
    pub state: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seen: Option<Seen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub installed_from: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kept: Option<Seen>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub leftover: Option<Seen>,
}

impl Record {
    fn new(state: &str) -> Record {
        Record {
            schema: 1,
            state: Some(state.into()),
            ..Record::default()
        }
    }

    fn read(root: &Root) -> Record {
        root.read(STATE)
            .and_then(|text| serde_json::from_str(&text).ok())
            .unwrap_or_default()
    }

    fn failed(&self) -> bool {
        self.state.as_deref() == Some("Failed")
    }
}

pub use y2p_contract::radio::FirmwareStatus as Status;

/// True only while the recorded mount is still the live, exact Y2Media mount.
pub fn internal(root: &Root) -> bool {
    crate::commands::storage::internal::ready(root)
}

/// `Path.mkdir(mode, exist_ok=True)`.
fn mkdir_exist_ok(path: &Path, mode: u32) -> Result<()> {
    match fs::DirBuilder::new().mode(mode).create(path) {
        Err(e) if !(e.kind() == std::io::ErrorKind::AlreadyExists && path.is_dir()) => {
            Err(os_path(e, path))
        }
        _ => Ok(()),
    }
}

/// Where the copy goes, created with its note when needed: the Firmware folder on
/// Internal Storage (the player's), else the Firmware drive's folder on Y2DATA (root's).
pub(crate) fn inbox(root: &Root) -> Result<PathBuf> {
    let player = internal(root);
    let folder = root.path(if player { INTERNAL_INBOX } else { INBOX });
    let parent = folder.parent().unwrap_or(Path::new("/"));
    let opened = if player {
        open_folder(root, parent)
            .and_then(|music| player_folder(music.as_fd(), FOLDER))
            .map(|(folder, _)| folder)
    } else {
        crate::reply::mkdir_parents(parent, 0o700)?;
        mkdir_exist_ok(&folder, 0o700)?;
        open_at(None, &folder.to_string_lossy(), DIRECTORY, 0)
    };
    opened.map_err(|e| os_path(e, &folder)).and_then(|opened| {
        leave_note(&opened, player).map_err(|e| os_path(e, &folder.join(NOTE)))
    })?;
    Ok(folder)
}

/// The note in the opened folder, unless something has its name already. It gets that name last, so
/// a link there is not followed and a note is never half written.
fn leave_note(folder: &OwnedFd, player: bool) -> io::Result<()> {
    const NEW: &str = ".README.txt.part";
    if stat_at(folder, NOTE).is_ok() {
        return Ok(());
    }
    let unlink = || unlinkat(folder.as_fd(), c".README.txt.part", 0);
    let _ = unlink();
    let new = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let mut file = fs::File::from(open_at(Some(folder), NEW, new, 0o666)?);
    let written = (|| {
        if player {
            give_player(file.as_fd())?;
        }
        file.write_all(README.as_bytes())?;
        y2p_core::sys::linkat(
            folder.as_fd(),
            c".README.txt.part",
            folder.as_fd(),
            c"README.txt",
        )
    })();
    let _ = unlink();
    match written {
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        result => result,
    }
}

/// Where an owner's copy may be: the Firmware drive, or a Firmware folder on
/// Internal Storage or the SD card (also while no computer is connected).
pub fn candidates(root: &Root) -> Vec<PathBuf> {
    let mut places = vec![root.path(INBOX), root.path(SD_INBOX)];
    if internal(root) {
        places.insert(0, root.path(INTERNAL_INBOX));
    }
    let inbox = root.path(INBOX);
    places.extend(
        roots(root)
            .into_iter()
            .filter(|r| *r != inbox)
            .map(|r| r.join(FOLDER)),
    );
    let mut seen: Vec<PathBuf> = Vec::new();
    for folder in places {
        if !seen.contains(&folder) {
            seen.push(folder);
        }
    }
    seen.into_iter().map(|f| f.join(SOURCE)).collect()
}

/// Delete the used system.img; on the SD card inside a write window of its own (the
/// card is read-only between writes, storage::media).
pub(super) fn remove(root: &Root, source: &Path, copy: Held) {
    let on_sd = source
        .to_string_lossy()
        .starts_with(&*root.path(SD_INBOX).to_string_lossy());
    if !on_sd {
        copy.delete();
        return;
    }
    let Ok(answer) = media::write_window(root, "radiofw", 30, false) else {
        return;
    };
    copy.delete();
    if answer.holders.is_some_and(|holders| !holders.is_empty()) {
        let _ = media::write_window(root, "radiofw", 30, true);
    }
}

/// After the install the Internal Storage Firmware folder goes away again (only its
/// note; anything the owner put there stays).
pub(super) fn tidy(root: &Root) {
    let path = root.path(INTERNAL_INBOX);
    let Some(Ok(music)) = path.parent().map(|music| open_folder(root, music)) else {
        return;
    };
    let folder = open_at(Some(&music), FOLDER, DIRECTORY, 0);
    if folder.is_ok_and(|folder| unlinkat(folder.as_fd(), c"README.txt", 0).is_ok()) {
        let _ = unlinkat(music.as_fd(), c"Firmware", libc::AT_REMOVEDIR);
    }
}

fn record_state(root: &Root, record: &Record) -> Result<()> {
    let path = root.path(STATE);
    record::atomic_json(&path, record, false, 0o644).map_err(|e| os_path(e, &path))
}

/// `firmware status`: Ready, the scan's Installing or Failed, or Missing with where the copy goes
/// (and `no_space` when the computer's copy did not fit, #39).
pub fn state(root: &Root) -> Status {
    if present(root) {
        return Status::of("Ready", None);
    }
    let record = Record::read(root);
    if let Some(state @ ("Installing" | "Failed")) = record.state.as_deref() {
        return Status::of(state, record.reason);
    }
    // The responder refuses a copy that does not fit before writing anything (mtp-safe space()), so
    // nothing is left behind; only say why (#39).
    let full = crate::commands::service::usb::Activity::record(root).error == Some(ENOSPC);
    Status {
        state: "Missing".into(),
        reason: full.then(|| "no_space".into()),
        folder: Some(FOLDER.into()),
        file: Some(SOURCE.into()),
        location: Some(if internal(root) { "internal" } else { "drive" }.into()),
    }
}

/// `[st_size, st_mtime_ns]` and whether the copy is still arriving (changed within the last 5 s).
/// A time ahead of the player's clock is not "arriving" (#180): a player without radio firmware
/// has no network time, so its clock can be a day or more behind the computer that dated the copy
/// (the SD card, or an MTP date). The unchanged size and time between two passes still decide.
pub(super) fn seen(meta: &fs::Metadata) -> (Seen, bool) {
    let mtime_ns = meta.mtime() as i128 * 1_000_000_000 + meta.mtime_nsec() as i128;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |d| d.as_secs_f64());
    let mtime = meta.mtime() as f64 + meta.mtime_nsec() as f64 / 1e9;
    (
        (meta.len(), mtime_ns as i64),
        (0.0..5.0).contains(&(now - mtime)),
    )
}

/// A folder, no part of its path below the root a link: the player's user can put one there.
fn open_folder(root: &Root, path: &Path) -> io::Result<OwnedFd> {
    let base = root.path("/");
    let refused = || io::Error::from(io::ErrorKind::InvalidInput);
    let below = path.strip_prefix(&base).map_err(|_| refused())?;
    let mut folder = open_at(None, &base.to_string_lossy(), DIRECTORY, 0)?;
    for part in below {
        let part = part.to_str().filter(|p| *p != "..").ok_or_else(refused)?;
        folder = open_at(Some(&folder), part, DIRECTORY, 0)?;
    }
    Ok(folder)
}

/// A copy of the owner's, opened once: what was looked at is what is read and deleted.
pub(super) struct Held {
    folder: OwnedFd,
    file: fs::File,
    meta: fs::Metadata,
}

impl Held {
    /// None for a link, a pipe or a file with a second name (it may be one of root's).
    pub(super) fn open(root: &Root, path: &Path) -> Option<Held> {
        let folder = open_folder(root, path.parent()?).ok()?;
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_CLOEXEC;
        let file = fs::File::from(open_at(Some(&folder), SOURCE, flags, 0).ok()?);
        let meta = file.metadata().ok()?;
        (meta.is_file() && meta.nlink() == 1).then_some(Held { folder, file, meta })
    }

    /// `read` gets a path that leads to the open file, whatever has its name by now. None when the
    /// file changed meanwhile.
    pub(super) fn read<T>(&self, read: impl FnOnce(&Path) -> T) -> Option<T> {
        let done = read(Path::new(&format!(
            "/proc/self/fd/{}",
            self.file.as_raw_fd()
        )));
        let now = self.file.metadata().ok()?;
        (seen(&now).0 == seen(&self.meta).0).then_some(done)
    }

    /// Another file that has the name by now stays. Closed first: with a deleted file still open
    /// the card would not become read-only again.
    fn delete(self) {
        let same = stat_at(&self.folder, SOURCE)
            .is_ok_and(|now| (now.dev, now.ino) == (self.meta.dev(), self.meta.ino()));
        drop(self.file);
        if same {
            let _ = unlinkat(self.folder.as_fd(), c"system.img", 0);
        }
    }
}

/// One pass of the owner flow: make the Firmware folder visible, then take a finished
/// system.img copy from it. Returns the new state.
pub(super) fn scan(root: &Root, reviewed: &Reviewed) -> Result<Status> {
    if installed(root, reviewed) {
        return leftover(root, reviewed);
    }
    let previous = Record::read(root);
    let _ = inbox(root);
    for source in candidates(root) {
        let Some(copy) = Held::open(root, &source) else {
            continue;
        };
        let (seen, arriving) = seen(&copy.meta);
        let unfinished = || {
            let state = Record {
                seen: Some(seen),
                ..Record::new("Missing")
            };
            record_state(root, &state).map(|()| Status::of("Missing", None))
        };
        // A copy still arriving over USB changes size or time between passes.
        if previous.seen != Some(seen) || arriving {
            return unfinished();
        }
        if previous.failed() {
            return Ok(Status::of("Failed", previous.reason));
        }
        record_state(
            root,
            &Record {
                seen: Some(seen),
                ..Record::new("Installing")
            },
        )?;
        let Some(files) = copy.read(|image| from_system_image(reviewed, image)) else {
            return unfinished();
        };
        if let Err(error) = files.and_then(|files| install(root, reviewed, files)) {
            let reason: String = error.text().chars().take(80).collect();
            record_state(
                root,
                &Record {
                    reason: Some(reason.clone()),
                    seen: Some(seen),
                    ..Record::new("Failed")
                },
            )?;
            return Ok(Status::of("Failed", Some(reason)));
        }
        // The same image holds the FM tuner's two files (optional).
        copy.read(|image| super::fm::take(root, image));
        remove(root, &source, copy);
        tidy(root);
        record_state(
            root,
            &Record {
                installed_from: Some("system.img".into()),
                ..Record::new("Ready")
            },
        )?;
        start(root);
        return Ok(Status::of("Ready", None));
    }
    if previous.failed() {
        // The rejected copy is gone: back to asking for it.
        record_state(root, &Record::new("Missing"))?;
    }
    Ok(Status::of("Missing", None))
}

/// With the firmware in place, a finished system.img copy that arrives later
/// (copied again, or after the recovery kept the files) holds 520–860 MB of the owner's storage for
/// nothing: delete it like the first one. Only the firmware package's image goes; any other file of
/// that name stays.
pub(super) fn leftover(root: &Root, reviewed: &Reviewed) -> Result<Status> {
    let previous = Record::read(root);
    let mut value = Record {
        kept: previous.kept,
        ..Record::new("Ready")
    };
    for source in candidates(root) {
        let Some(copy) = Held::open(root, &source) else {
            continue;
        };
        let (seen, arriving) = seen(&copy.meta);
        if Some(seen) == previous.kept {
            continue;
        }
        // A copy still arriving changes size or time between passes.
        if previous.leftover != Some(seen) || arriving {
            value.leftover = Some(seen);
            break;
        }
        match copy.read(|image| from_system_image(reviewed, image)) {
            None => {
                value.leftover = Some(seen);
                break;
            }
            Some(Err(_)) => {
                value.kept = Some(seen);
                break;
            }
            Some(Ok(_)) => {}
        }
        // A player that has its radio firmware gets the FM tuner's files from this later copy.
        copy.read(|image| super::fm::take(root, image));
        remove(root, &source, copy);
        tidy(root);
    }
    if value != previous {
        record_state(root, &value)?;
    }
    Ok(Status::of("Ready", None))
}

/// Cheap check for the service: a copy leftover() has not judged yet.
pub fn leftover_waiting(root: &Root) -> bool {
    let kept = Record::read(root).kept;
    candidates(root)
        .iter()
        .any(|source| Held::open(root, source).is_some_and(|c| Some(seen(&c.meta).0) != kept))
}
