//! The owner that new files and folders on the media get, written down instead of changed: a test has
//! no root, and what matters is which file it was, and when.
// SPDX-License-Identifier: GPL-2.0-only
use crate::{commands::power::unix::PLAYER, testing::Fixture};
use std::{
    cell::RefCell,
    fs, io,
    os::{
        fd::{AsRawFd, BorrowedFd},
        unix::fs::MetadataExt,
    },
    path::{Path, PathBuf},
    rc::Rc,
};

/// A name, and the device and inode it had.
type Given = (PathBuf, (u64, u64));
type Answer = Box<dyn FnMut(&Path, (u32, u32)) -> io::Result<()>>;

thread_local! {
    static WATCHED: RefCell<Option<Answer>> = const { RefCell::new(None) };
}

/// `sys::chown_open`, answered by the test's [`Owners`] while there is one.
pub(crate) fn chown_open(fd: BorrowedFd<'_>, uid: u32, gid: u32) -> io::Result<()> {
    WATCHED.with_borrow_mut(|watched| match watched {
        None => y2p_core::sys::chown_open(fd, uid, gid),
        Some(answer) => {
            let path = fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap();
            answer(&path, (uid, gid))
        }
    })
}

/// Everything this thread gave to the one owner, in order: its name then, and which file it is.
pub(crate) struct Owners {
    given: Rc<RefCell<Vec<Given>>>,
}

fn identity(path: &Path) -> (u64, u64) {
    let meta = fs::symlink_metadata(path).unwrap();
    (meta.dev(), meta.ino())
}

impl Owners {
    pub(crate) fn watch() -> Owners {
        Owners::answering(|_| None)
    }

    /// The change fails with the error number that `answer` has for a name.
    pub(crate) fn answering(answer: impl FnMut(&str) -> Option<i32> + 'static) -> Owners {
        Owners::expecting((PLAYER, PLAYER), answer)
    }

    /// As `answering`, for another owner than the player.
    pub(crate) fn expecting(
        owner: (u32, u32),
        mut answer: impl FnMut(&str) -> Option<i32> + 'static,
    ) -> Owners {
        let given = Rc::new(RefCell::new(Vec::new()));
        let log = Rc::clone(&given);
        WATCHED.set(Some(Box::new(move |path, given_to| {
            assert_eq!(given_to, owner);
            log.borrow_mut().push((path.to_owned(), identity(path)));
            match answer(&path.file_name().unwrap().to_string_lossy()) {
                Some(number) => Err(io::Error::from_raw_os_error(number)),
                None => Ok(()),
            }
        })));
        Owners { given }
    }

    pub(crate) fn count(&self) -> usize {
        self.given.borrow().len()
    }

    /// `path` was given: a folder under its name, a file before it had it.
    #[track_caller]
    pub(crate) fn has(&self, fixture: &Fixture, path: &str) {
        let path = fs::canonicalize(fixture.path(path)).unwrap();
        let given = self.given.borrow();
        let same = given.iter().find(|(_, file)| *file == identity(&path));
        let (name, _) = same.unwrap_or_else(|| panic!("no owner is set: {path:?} in {given:?}"));
        assert_eq!(
            *name == path,
            path.is_dir(),
            "{path:?} was given as {name:?}"
        );
    }
}

impl Drop for Owners {
    fn drop(&mut self) {
        WATCHED.set(None);
    }
}
