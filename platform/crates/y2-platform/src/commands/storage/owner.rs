//! `y2-platform data-owner repair player|music`: the player's own files, and the music, belong to
//! the player's user. No path can be given.
//!
//! A folder is given last, when nothing in it failed and a look through it finds nothing new: the
//! player loses settings when a folder is its own and a file in it is not. So it does not matter
//! where a run is interrupted, and the next one goes into folders that are the player's too. The
//! top alone is also given after an error in what the player can do without.
//! Everything goes by open descriptor; what is looked at is what is changed.
// SPDX-License-Identifier: GPL-2.0-only
use crate::commands::power::unix::PLAYER;
use crate::reply::{live_state, Failure, Outcome, Reply};
use serde::Serialize;
use std::{
    collections::{HashMap, HashSet},
    ffi::{CStr, CString},
    io,
    os::fd::{AsFd, BorrowedFd, OwnedFd},
    time::{Duration, Instant},
};
use y2p_contract::live::{MusicOwner, MusicOwnerState, MUSIC_OWNER};
use y2p_core::{
    live, lock,
    os_text::{backslashreplace, fsdecode},
    sys::{self, Stat},
    Root,
};

const REPORTED: usize = 20;
/// A longer path is shown without its middle.
const SHOWN: usize = 512;
/// Folders of the current branch kept open; one further up is opened again through `..`.
const OPEN: usize = 64;
/// How often a folder is looked through again while new files keep coming.
const ROUNDS: u32 = 8;
/// What the player cannot do without. Done first; an error or a limit counts only here and in the
/// top itself.
const NEEDED: [&CStr; 5] = [
    c"state",
    c"library.db",
    c"library.db-wal",
    c"library.db-shm",
    c"library.db-journal",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tree {
    Player,
    Music,
    /// Another user's card, mounted here: only what is root's alone.
    Card(&'static str),
}

impl Tree {
    pub fn named(name: &str) -> Option<Tree> {
        match name {
            "player" => Some(Tree::Player),
            "music" => Some(Tree::Music),
            _ => None,
        }
    }

    fn tops(self) -> Vec<&'static str> {
        match self {
            Tree::Player => vec!["/data/reborn"],
            Tree::Music => vec!["/media/internal/music", "/data/music"],
            Tree::Card(place) => vec![place],
        }
    }

    fn limits(self) -> Limits {
        match self {
            // Under the 20 s the player's start waits, with room for the answer.
            Tree::Player => Limits {
                entries: 50_000,
                needed: Duration::from_secs(18),
                rest: Duration::from_secs(14),
            },
            // The player no longer waits for one that began 15 minutes ago.
            Tree::Music => Limits {
                entries: 400_000,
                needed: Duration::from_secs(14 * 60),
                rest: Duration::from_secs(14 * 60),
            },
            // Nobody waits for it but the owner who asked.
            Tree::Card(_) => Limits {
                entries: 2_000_000,
                needed: Duration::from_secs(30 * 60),
                rest: Duration::from_secs(30 * 60),
            },
        }
    }
}

/// How many entries, and how long after the start, for what is needed and for the rest.
#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub entries: usize,
    pub needed: Duration,
    pub rest: Duration,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum State {
    Ready,
    Incomplete,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Left {
    pub path: String,
    pub reason: String,
}

#[derive(Debug, Serialize)]
pub struct Report {
    schema: &'static str,
    pub state: State,
    pub seen: usize,
    pub changed: usize,
    /// What failed first, then what was left on purpose.
    pub left: Vec<Left>,
}

pub fn run(root: &Root, tree: Tree) -> Outcome {
    match tree {
        Tree::Player => answer(&repaired(root, tree)),
        Tree::Music => music(root, false),
        Tree::Card(_) => Err(Failure::Value("only `media own` does a card".into())),
    }
}

fn repaired(root: &Root, tree: Tree) -> Report {
    let mut give = |fd: BorrowedFd<'_>| sys::chown_open(fd, PLAYER, PLAYER);
    Repair::new(tree, tree.limits(), (PLAYER, PLAYER), &mut give).run(root)
}

fn answer(report: &Report) -> Outcome {
    Reply::sorted(report, u8::from(report.state != State::Ready))
}

/// What `media own` gave to the player on a card.
#[derive(Debug, Serialize)]
pub struct Given {
    pub state: State,
    /// How many files and folders were root's alone and are the player's now.
    pub given: usize,
    /// How many of other users stayed as they are.
    pub others: usize,
    /// What could not be changed first, then what was left on purpose.
    pub left: Vec<Left>,
}

/// Give what is root's alone on the card mounted at `place`.
pub fn card(root: &Root, place: &'static str) -> Given {
    let tree = Tree::Card(place);
    let mut give = |fd: BorrowedFd<'_>| sys::chown_open(fd, PLAYER, PLAYER);
    let repair = Repair::new(tree, tree.limits(), (PLAYER, PLAYER), &mut give);
    let (report, others) = repair.run_counting(root);
    let shown = |left: Left| Left {
        path: left.path.replacen(place, "/media/sd", 1),
        reason: left.reason,
    };
    Given {
        state: report.state,
        given: report.changed,
        others,
        left: report.left.into_iter().map(shown).collect(),
    }
}

/// Held for as long as a repair of the music works.
pub const LOCK: &str = "/run/y2/music-owner.lock";
/// How long one repair of the music waits for another.
const WAIT: Duration = Duration::from_secs(15 * 60);

/// `repair music`; with `wait` after another one that works.
pub fn music(root: &Root, wait: bool) -> Outcome {
    let _ = sys::give_way(); // without it the work is the same, only less polite
    let wait = if wait { WAIT } else { Duration::ZERO };
    match alone(root, wait, || repaired(root, Tree::Music))? {
        Some(report) => answer(&report),
        None => Err(Failure::Value("another repair works".to_owned())),
    }
}

/// `work` as the only repair of the music, told in the live state; none when another one works for
/// longer than `wait`.
pub fn alone(
    root: &Root,
    wait: Duration,
    work: impl FnOnce() -> Report,
) -> Result<Option<Report>, Failure> {
    let lock = lock::exclusive_within(&root.path(LOCK), wait);
    let (boottime_s, before) = (now(root), total(told(root).as_ref()));
    let tell = |state, changed| {
        let state = MusicOwner {
            state,
            boottime_s,
            changed,
        };
        live_state(root, MUSIC_OWNER, &state);
    };
    let _lock = match lock {
        Ok(Some(lock)) => lock,
        Ok(None) => return Ok(None),
        Err(error) => {
            tell(MusicOwnerState::Incomplete, before); // or the player would wait
            return Err(error.into());
        }
    };
    tell(MusicOwnerState::Running, before);
    let report = work();
    let end = match report.state {
        State::Ready => MusicOwnerState::Ready,
        State::Incomplete => MusicOwnerState::Incomplete,
    };
    tell(end, before.saturating_add(report.changed as u64));
    Ok(Some(report))
}

/// For a repair of the music that ended without its result.
pub fn give_up(root: &Root) -> Outcome {
    let lock = lock::try_exclusive(&root.path(LOCK))?;
    let told = told(root);
    let ended = told
        .as_ref()
        .is_some_and(|told| told.state != MusicOwnerState::Running);
    let given_up = lock.is_some() && !ended;
    if given_up {
        let state = MusicOwner {
            state: MusicOwnerState::Incomplete,
            boottime_s: told.as_ref().map_or_else(|| now(root), |t| t.boottime_s),
            changed: total(told.as_ref()),
        };
        live_state(root, MUSIC_OWNER, &state);
    }
    Reply::sorted(&serde_json::json!({ "given_up": given_up }), 0)
}

fn told(root: &Root) -> Option<MusicOwner> {
    let path = root.path(live::FOLDER).join(format!("{MUSIC_OWNER}.json"));
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

/// What was changed so far. Under the lock a `Running` is one that was cut off: it counts as one.
fn total(told: Option<&MusicOwner>) -> u64 {
    told.map_or(0, |told| {
        let cut_off = told.state == MusicOwnerState::Running;
        told.changed.saturating_add(u64::from(cut_off))
    })
}

fn now(root: &Root) -> f64 {
    root.clock().boottime_ns() as f64 / 1e9
}

type Change<'a> = &'a mut dyn FnMut(BorrowedFd<'_>) -> io::Result<()>;
type Id = (u64, u64);

fn id(stat: &Stat) -> Id {
    (stat.dev, stat.ino)
}

/// What a folder was found to hold: a file that takes a handled one's place is a new one, also with
/// its inode number.
type Handled = (Id, Option<(i64, i64, i64)>);

fn handled(stat: &Stat) -> Handled {
    let content = (stat.size, stat.mtime, stat.mtime_nsec);
    (id(stat), (!stat.is_dir()).then_some(content))
}

/// The entry `name` of an open folder and what it is, neither followed nor waited for; none when it
/// is gone.
fn look(folder: BorrowedFd<'_>, name: &CStr) -> io::Result<Option<(OwnedFd, Stat)>> {
    let flags = libc::O_PATH | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    match sys::openat(Some(folder), name, flags, 0) {
        Ok(fd) => {
            let stat = sys::fstat(fd.as_fd())?;
            Ok(Some((fd, stat)))
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

/// At most `limit` names in the folder that was looked at (`O_PATH` cannot be read); none when it
/// is gone.
fn list(folder: BorrowedFd<'_>, expected: Id, limit: usize) -> io::Result<Vec<CString>> {
    let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    let names = sys::openat(Some(folder), c".", flags, 0).and_then(|fd| {
        if id(&sys::fstat(fd.as_fd())?) != expected {
            return Err(io::Error::from_raw_os_error(libc::ESTALE));
        }
        sys::dir_names(fd.as_fd(), limit)
    });
    match names {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        names => names,
    }
}

struct Folder {
    name: CString,
    /// None for a folder further up than `OPEN`.
    fd: Option<OwnedFd>,
    id: Id,
    /// Still to do, from the end.
    names: Vec<CString>,
    handled: HashSet<Handled>,
    /// How often the names were read again.
    rounds: u32,
    /// Something was done since the names were read.
    fresh: bool,
    given: bool,
    failed: bool,
}

/// The branch from the top (always open) down to the current folder.
struct Branch(Vec<Folder>);

impl Branch {
    fn enter(&mut self, name: CString, (fd, stat): (OwnedFd, &Stat), names: Vec<CString>) {
        self.0.push(Folder {
            name,
            fd: Some(fd),
            id: id(stat),
            names,
            handled: HashSet::new(),
            rounds: 0,
            fresh: false,
            given: false,
            failed: false,
        });
        let far = self.0.len().saturating_sub(OPEN);
        if far > 0 {
            self.0[far].fd = None;
        }
    }

    fn fd(&self) -> io::Result<BorrowedFd<'_>> {
        let fd = self.0.last().and_then(|folder| folder.fd.as_ref());
        fd.map(AsFd::as_fd)
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EBADF))
    }

    /// Back to the folder above, which must be the one it was entered from.
    fn leave(&mut self) -> io::Result<()> {
        let (Some(done), Some(above)) = (self.0.pop(), self.0.last_mut()) else {
            return Ok(());
        };
        if above.fd.is_some() {
            return Ok(());
        }
        let found = match &done.fd {
            Some(fd) => look(fd.as_fd(), c"..")?,
            None => None,
        };
        match found {
            Some((fd, stat)) if id(&stat) == above.id => above.fd = Some(fd),
            _ => return Err(io::Error::from_raw_os_error(libc::ESTALE)),
        }
        Ok(())
    }
}

/// Entries and time of one part of the work.
struct Budget {
    entries: usize,
    until: Duration,
    over: bool,
}

impl Budget {
    fn new(entries: usize, until: Duration) -> Budget {
        Budget {
            entries,
            until,
            over: false,
        }
    }

    fn late(&mut self, start: Instant) -> bool {
        self.over |= start.elapsed() >= self.until;
        self.over
    }

    fn take(&mut self) -> bool {
        self.over |= self.entries == 0;
        self.entries = self.entries.saturating_sub(1);
        !self.over
    }
}

/// The files with more than one name: their link count and how many names the tree has.
#[derive(Default)]
struct Links(HashMap<Id, (u64, u64)>);

impl Links {
    /// Count below `names` of the folder `top`; false when the budget ended it. What cannot be read
    /// is met again by the pass that changes, and names missed here only leave a file.
    fn count(
        &mut self,
        top: (OwnedFd, Stat),
        names: Vec<CString>,
        mut budget: Budget,
        start: Instant,
    ) -> bool {
        let limit = budget.entries.saturating_add(1);
        let device = top.1.dev;
        let mut branch = Branch(Vec::new());
        branch.enter(CString::default(), (top.0, &top.1), names);
        while let Some(folder) = branch.0.last_mut() {
            let Some(name) = folder.names.pop() else {
                if branch.leave().is_err() {
                    return true;
                }
                continue;
            };
            if budget.late(start) {
                return false;
            }
            let Ok(Some((fd, stat))) = branch.fd().and_then(|folder| look(folder, &name)) else {
                continue;
            };
            if !budget.take() {
                return false;
            }
            if stat.dev != device {
                continue;
            }
            if stat.is_dir() {
                if let Ok(names) = list(fd.as_fd(), id(&stat), limit) {
                    branch.enter(name, (fd, &stat), names);
                }
            } else if stat.is_file() && stat.nlink > 1 {
                self.name_of(&stat);
            }
        }
        true
    }

    fn name_of(&mut self, stat: &Stat) {
        let (links, names) = self.0.entry(id(stat)).or_insert((stat.nlink, 0));
        *names += 1;
        if *links != stat.nlink {
            *links = 0; // it changes while we count: no later count will match
        }
    }

    fn misses_names(&self) -> bool {
        self.0.values().any(|(links, names)| names < links)
    }

    /// Whether every name of the file is in the tree, and as many as when they were counted.
    fn complete(&self, stat: &Stat) -> bool {
        match self.0.get(&id(stat)) {
            Some((links, names)) => *links == stat.nlink && names >= links,
            None => stat.nlink == 1,
        }
    }
}

pub struct Repair<'a> {
    tree: Tree,
    limits: Limits,
    owner: (u32, u32),
    /// Whose entries a card's walk gives.
    from: (u32, u32),
    change: Change<'a>,
    start: Instant,
    needed: Budget,
    rest: Budget,
    branch: Branch,
    links: Links,
    /// The names in the top besides the needed ones, until they are counted.
    uncounted: Vec<CString>,
    /// The top's device, the only one entered.
    device: u64,
    seen: usize,
    changed: usize,
    /// Entries that are neither the player's nor `from`'s.
    others: usize,
    failures: Vec<Left>,
    /// What failed in what the player can do without.
    spared: Vec<Left>,
    left: Vec<Left>,
}

fn note(notes: &mut Vec<Left>, path: String, reason: String) {
    let new = Left { path, reason };
    if notes.len() < REPORTED && !notes.contains(&new) {
        notes.push(new);
    }
}

fn failure(what: &str, error: &io::Error) -> String {
    match error.raw_os_error() {
        Some(errno) => format!("{what}: errno {errno}"),
        None => format!("{what}: {error}"),
    }
}

impl<'a> Repair<'a> {
    pub fn new(tree: Tree, limits: Limits, owner: (u32, u32), change: Change<'a>) -> Repair<'a> {
        Repair {
            tree,
            limits,
            owner,
            from: (0, 0),
            change,
            start: Instant::now(),
            needed: Budget::new(limits.entries, limits.needed),
            rest: Budget::new(limits.entries, limits.rest),
            branch: Branch(Vec::new()),
            links: Links::default(),
            uncounted: Vec::new(),
            device: 0,
            seen: 0,
            changed: 0,
            others: 0,
            failures: Vec::new(),
            spared: Vec::new(),
            left: Vec::new(),
        }
    }

    pub fn run(self, root: &Root) -> Report {
        self.run_counting(root).0
    }

    /// `run`, and how many entries of other users it met.
    pub fn run_counting(mut self, root: &Root) -> (Report, usize) {
        for top in self.tree.tops() {
            match self.open(root, top) {
                Ok(true) => self.walk(),
                Ok(false) => {}
                Err(error) => {
                    let reason = failure("open_failed", &error);
                    note(&mut self.failures, top.to_owned(), reason);
                }
            }
        }
        let others = self.others;
        (self.report(), others)
    }

    fn report(mut self) -> Report {
        let state = if self.failures.is_empty() {
            State::Ready
        } else {
            State::Incomplete
        };
        let mut left = self.failures;
        left.append(&mut self.spared);
        left.append(&mut self.left);
        left.truncate(REPORTED);
        Report {
            schema: "org.y2linux.data-owner/v1",
            state,
            seen: self.seen,
            changed: self.changed,
            left,
        }
    }

    /// The top folder as the start of the branch; false when there is nothing to do in it.
    fn open(&mut self, root: &Root, top: &str) -> io::Result<bool> {
        let base = CString::new(root.path("/").into_os_string().into_encoded_bytes())?;
        let flags = libc::O_PATH | libc::O_DIRECTORY | libc::O_CLOEXEC;
        let mut fd = sys::openat(None, &base, flags, 0)?;
        let mut stat = sys::fstat(fd.as_fd())?;
        for part in top.split('/').filter(|part| !part.is_empty()) {
            match look(fd.as_fd(), &CString::new(part)?)? {
                Some(found) => (fd, stat) = found,
                None => return Ok(false),
            }
        }
        if !stat.is_dir() {
            note(&mut self.left, top.to_owned(), kind(&stat).to_owned());
            return Ok(false);
        }
        let names = self.names(fd.as_fd(), id(&stat), true)?;
        self.device = stat.dev;
        self.count_other(&stat);
        self.enter(CString::new(top)?, (fd, &stat), names);
        Ok(true)
    }

    fn enter(&mut self, name: CString, (fd, stat): (OwnedFd, &Stat), names: Vec<CString>) {
        let top = self.branch.0.is_empty();
        self.branch.enter(name, (fd, stat), names);
        let given = !self.to_give(stat, top);
        if let Some(folder) = self.branch.0.last_mut() {
            folder.given = given;
        }
    }

    /// A folder's names, the first to do at the end.
    fn names(&self, fd: BorrowedFd<'_>, id: Id, top: bool) -> io::Result<Vec<CString>> {
        let mut names = list(fd, id, self.limits.entries.saturating_add(1))?;
        if top && self.tree == Tree::Player {
            // By name, not as found: a crowded top must not hide them. The cache comes last.
            names.retain(|name| !NEEDED.contains(&name.as_c_str()));
            names.sort_by_key(|name| name.as_c_str() != c"cache");
            names.extend(NEEDED.iter().rev().map(|&name| name.to_owned()));
        } else if top && matches!(self.tree, Tree::Card(_)) {
            names.retain(|name| name.as_c_str() != c"lost+found"); // e2fsck's own
        } else if top {
            // So the lists can be changed while the songs go on.
            names.sort_by_key(|name| name.as_c_str() == c"Playlists");
        }
        Ok(names)
    }

    /// Whether the entry is to be changed. On a card: what is `from`'s alone, and the top.
    fn to_give(&self, stat: &Stat, top: bool) -> bool {
        let ids = (stat.uid, stat.gid);
        match self.tree {
            Tree::Card(_) => ids == self.from && (top || stat.mode & 0o077 == 0),
            Tree::Player | Tree::Music => ids != self.owner,
        }
    }

    fn count_other(&mut self, stat: &Stat) {
        let ids = (stat.uid, stat.gid);
        self.others += usize::from(ids != self.owner && ids != self.from);
    }

    fn walk(&mut self) {
        if self.tree == Tree::Player && !self.count_needed() {
            return self.stop();
        }
        while let Some(folder) = self.branch.0.last_mut() {
            match folder.names.pop() {
                Some(name) => self.entry(name),
                None => self.end_of_folder(),
            }
        }
    }

    /// Count the names of what is needed, and of the rest if one is missing; false over the limit.
    fn count_needed(&mut self) -> bool {
        let Some(top) = self.branch.0.last() else {
            return true;
        };
        let (needed, rest) = top
            .names
            .iter()
            .cloned()
            .partition(|name| NEEDED.contains(&name.as_c_str()));
        self.uncounted = rest;
        if !self.count(needed, self.limits.needed) {
            return false;
        }
        if self.links.misses_names() {
            // The needed files keep most of the time.
            self.count_rest(self.start.elapsed().saturating_add(self.limits.rest / 4));
        }
        true
    }

    fn count_rest(&mut self, until: Duration) {
        let names = std::mem::take(&mut self.uncounted);
        self.count(names, until.min(self.limits.rest));
    }

    fn count(&mut self, names: Vec<CString>, until: Duration) -> bool {
        let top = self.branch.0.first().and_then(|top| top.fd.as_ref());
        let copy = top.and_then(|fd| {
            let copy = fd.try_clone().ok()?;
            let stat = sys::fstat(copy.as_fd()).ok()?;
            Some((copy, stat))
        });
        let budget = Budget::new(self.limits.entries, until);
        copy.is_none_or(|top| self.links.count(top, names, budget, self.start))
    }

    /// Whether the player needs `name` of the current folder.
    fn is_needed(&self, name: &CStr) -> bool {
        let below_top = self.branch.0.get(1);
        let first = below_top.map_or(name, |folder| folder.name.as_c_str());
        self.tree != Tree::Player || NEEDED.contains(&first)
    }

    fn budget(&mut self, needed: bool) -> &mut Budget {
        if needed {
            &mut self.needed
        } else {
            &mut self.rest
        }
    }

    fn entry(&mut self, name: CString) {
        let (needed, start) = (self.is_needed(&name), self.start);
        if !needed && !self.uncounted.is_empty() {
            self.count_rest(self.limits.rest);
        }
        if self.budget(needed).late(start) {
            return self.over(&name, needed);
        }
        let (fd, stat) = match self.branch.fd().and_then(|folder| look(folder, &name)) {
            Ok(Some(found)) => found,
            Ok(None) => return,
            Err(error) => return self.fail(Some(&name), failure("open_failed", &error)),
        };
        let Some(folder) = self.branch.0.last() else {
            return;
        };
        let known = folder.handled.contains(&handled(&stat));
        if known && folder.rounds > 0 {
            return;
        }
        if !self.budget(needed).take() {
            return self.over(&name, needed);
        }
        self.seen += 1;
        if known {
            return; // another name of a file in this folder
        }
        if let Some(folder) = self.branch.0.last_mut() {
            folder.handled.insert(handled(&stat));
        }
        self.count_other(&stat);
        self.settle(name, fd, &stat);
    }

    fn settle(&mut self, name: CString, fd: OwnedFd, stat: &Stat) {
        if stat.dev != self.device {
            self.leave_be(&name, "other_mount");
        } else if stat.is_dir() {
            match self.names(fd.as_fd(), id(stat), false) {
                Ok(names) => {
                    self.refresh();
                    self.enter(name, (fd, stat), names);
                }
                Err(error) => self.fail(Some(&name), failure("read_failed", &error)),
            }
        } else if !stat.is_file() {
            self.leave_be(&name, kind(stat));
        } else if self.to_give(stat, false) {
            if !self.links.complete(stat) {
                return self.leave_be(&name, "other_names");
            }
            match (self.change)(fd.as_fd()) {
                Ok(()) => {
                    self.changed += 1;
                    self.refresh();
                }
                Err(error) => self.fail(Some(&name), failure("change_failed", &error)),
            }
        }
    }

    fn refresh(&mut self) {
        if let Some(folder) = self.branch.0.last_mut() {
            folder.fresh = true;
        }
    }

    /// All names done: give the folder once a look through it brings nothing new, look once more,
    /// and go up.
    fn end_of_folder(&mut self) {
        let Some(folder) = self.branch.0.last() else {
            return;
        };
        if folder.failed || (folder.given && !folder.fresh) {
            return self.go_up();
        }
        if folder.rounds > 0 && !folder.fresh {
            if let Err(error) = self.give() {
                return self.fail(None, failure("change_failed", &error));
            }
        }
        if let Err(reason) = self.look_again() {
            self.fail(None, reason);
        }
    }

    /// The current folder to the player, looked at again through the descriptor that is changed.
    fn give(&mut self) -> io::Result<()> {
        let (fd, top) = (self.branch.fd()?, self.branch.0.len() == 1);
        if self.to_give(&sys::fstat(fd)?, top) {
            (self.change)(fd)?;
            self.changed += 1;
        }
        if let Some(folder) = self.branch.0.last_mut() {
            folder.given = true;
        }
        Ok(())
    }

    fn look_again(&mut self) -> Result<(), String> {
        let top = self.branch.0.len() == 1;
        let names = match (self.branch.0.last(), self.branch.fd()) {
            (Some(folder), _) if folder.rounds >= ROUNDS => return Err("busy".to_owned()),
            (Some(folder), Ok(fd)) => self.names(fd, folder.id, top),
            (_, Err(error)) => Err(error),
            (None, Ok(_)) => return Ok(()),
        }
        .map_err(|error| failure("read_failed", &error))?;
        if let Some(folder) = self.branch.0.last_mut() {
            folder.names = names;
            folder.rounds += 1;
            folder.fresh = false;
        }
        Ok(())
    }

    fn go_up(&mut self) {
        if let Err(error) = self.branch.leave() {
            // Moved while we were below it: only the top is still certain.
            self.fail(None, failure("moved", &error));
            self.branch.0.truncate(1);
        }
    }

    fn leave_be(&mut self, name: &CStr, reason: &str) {
        let path = self.path(Some(name));
        note(&mut self.left, path, reason.to_owned());
    }

    /// Neither the current folder nor one above it is given any more; the top still is if the player
    /// can do without what failed.
    fn fail(&mut self, name: Option<&CStr>, reason: String) {
        let path = self.path(name);
        // Neither a name nor a folder below the top: the top itself.
        let top = name.is_none() && self.branch.0.len() < 2;
        let counts = top || self.is_needed(name.unwrap_or_default());
        let notes = if counts {
            &mut self.failures
        } else {
            &mut self.spared
        };
        note(notes, path, reason);
        for folder in self.branch.0.iter_mut().skip(usize::from(!counts)) {
            folder.failed = true;
        }
    }

    fn over(&mut self, name: &CStr, needed: bool) {
        if needed {
            return self.stop();
        }
        // The player can do without the rest: what is under way stays as it is.
        self.branch.0.truncate(2);
        let inside = self.branch.0.len() == 2;
        let path = self.path((!inside).then_some(name));
        self.branch.0.truncate(1);
        note(&mut self.left, path, "limit".to_owned());
    }

    fn stop(&mut self) {
        self.fail(None, "limit".to_owned());
        self.branch.0.clear();
    }

    /// The path of `name` in the current folder (of the folder itself without one), as text: a byte
    /// that is no UTF-8 as `\udcXX`.
    fn path(&self, name: Option<&CStr>) -> String {
        let folders = self.branch.0.iter().map(|folder| folder.name.as_bytes());
        let parts: Vec<&[u8]> = folders.chain(name.map(CStr::to_bytes)).collect();
        let text = backslashreplace(&fsdecode(&parts.join(&b'/')));
        let length = text.chars().count();
        if length <= SHOWN {
            return text;
        }
        let head: String = text.chars().take(SHOWN / 2).collect();
        let tail: String = text.chars().skip(length - SHOWN / 2).collect();
        format!("{head}[...]{tail}")
    }
}

fn kind(stat: &Stat) -> &'static str {
    match stat.mode & libc::S_IFMT {
        libc::S_IFLNK => "link",
        libc::S_IFIFO => "pipe",
        libc::S_IFSOCK => "socket",
        libc::S_IFCHR | libc::S_IFBLK => "device",
        _ => "not_a_folder",
    }
}

#[cfg(test)]
#[path = "owner_tests.rs"]
mod owner_tests;
