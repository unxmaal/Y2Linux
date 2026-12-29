//! The picture between two programs (`tools/graphics/y2-curtain.c`): the last one of the program
//! that ends, with moving dots, until the next one has drawn. Without it the panel is dark meanwhile.
// SPDX-License-Identifier: GPL-2.0-only
use std::{
    io::Read,
    os::fd::AsRawFd,
    process::{ChildStdin, ChildStdout, Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc,
    },
    time::Duration,
};
use y2p_core::{sys, Root};

const CURTAIN: &str = "/usr/libexec/y2/y2-curtain";
/// For each of its two words: it copies one picture, and waits for one page flip.
const ANSWER: Duration = Duration::from_secs(1);

/// How the picture of the program that ends is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Look {
    /// As it is: Reborn drew it for the app that opens.
    Open,
    /// Darker: the owner leaves it.
    Back,
}

pub struct Curtain {
    /// It ends once this is closed.
    _until: ChildStdin,
    says: ChildStdout,
    /// The display is free for the next program.
    free: bool,
    ended: Arc<AtomicBool>,
}

impl Curtain {
    /// Over what `program` shows; `None` when it shows nothing (a dark screen, a crash).
    pub fn over(root: &Root, program: u32, look: Look) -> Option<Self> {
        let look = match look {
            Look::Open => "open",
            Look::Back => "back",
        };
        let mut child = Command::new(root.path(CURTAIN))
            .args([&program.to_string(), look])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let (until, says) = (child.stdin.take()?, child.stdout.take()?);
        let ended = Arc::new(AtomicBool::new(false));
        let told = ended.clone();
        std::thread::spawn(move || {
            let _ = child.wait();
            told.store(true, Ordering::Release);
        });
        let mut curtain = Self {
            _until: until,
            says,
            free: false,
            ended,
        };
        curtain.hears(b"1\n").then_some(curtain)
    }

    fn hears(&mut self, word: &[u8; 2]) -> bool {
        let mut said = [libc::pollfd {
            fd: self.says.as_raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let mut answer = [0u8; 2];
        matches!(sys::poll(&mut said, ANSWER, sys::Rounding::Up), Ok(1..))
            && self.says.read_exact(&mut answer).is_ok()
            && answer == *word
    }

    /// Once the program is gone: whether its picture stays while the next one starts.
    pub fn free(&mut self) -> bool {
        self.free = self.free || self.hears(b"2\n");
        self.free && self.up()
    }

    /// No program has drawn over it yet.
    pub fn up(&self) -> bool {
        !self.ended.load(Ordering::Acquire)
    }
}
