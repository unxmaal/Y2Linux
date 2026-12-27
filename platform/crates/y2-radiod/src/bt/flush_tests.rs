//! The limit on each link and the rows about it, with a controller that only says what it is told.
use super::*;
use crate::{desired::Desired, journal::Journal, wake::Wake};
use std::{
    cell::RefCell,
    collections::VecDeque,
    os::fd::{AsFd, FromRawFd, OwnedFd},
    path::PathBuf,
    sync::mpsc,
};
use y2p_core::Root;

const ADDRESS: &str = "12:34:56:78:90:AB";
const MS: Duration = Duration::from_millis(1);

thread_local! {
    static ASKED: RefCell<Vec<(u16, String, u16)>> = const { RefCell::new(Vec::new()) };
    static ANSWERS: RefCell<VecDeque<io::Result<Limited>>> = const { RefCell::new(VecDeque::new()) };
    static LISTENED: RefCell<u32> = const { RefCell::new(0) };
}

fn limit(device: u16, address: &str, slots: u16) -> io::Result<Limited> {
    ASKED.with_borrow_mut(|asked| asked.push((device, address.into(), slots)));
    ANSWERS
        .with_borrow_mut(|a| a.pop_front())
        .expect("an answer")
}

/// Two ends that keep packets apart, as the raw socket does, and see the other one go.
fn packets() -> (OwnedFd, OwnedFd) {
    let mut fds = [0; 2];
    // SAFETY: an array for the two descriptors, each owned once right after it is made.
    unsafe {
        let made = libc::socketpair(libc::AF_UNIX, libc::SOCK_SEQPACKET, 0, fds.as_mut_ptr());
        assert_eq!(made, 0);
        (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1]))
    }
}

/// A listener that ends at once: the adapter is gone.
fn listen(_: u16) -> io::Result<Drops> {
    LISTENED.with_borrow_mut(|n| *n += 1);
    Ok(Drops::from_packets(packets().0))
}

/// A controller whose /data keeps a journal, and its folder.
fn controller(name: &str, answers: Vec<io::Result<Limited>>) -> (Controller, PathBuf) {
    let dir = std::env::temp_dir().join(format!("y2-radiod-flush-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    for (file, text) in [
        ("data/.y2data-schema", "1"),
        ("data/bluetooth/enabled", "1"),
        ("data/system/platform/x", ""),
        ("run/y2-data-device", "/dev/y2data"),
        (
            "proc/self/mountinfo",
            "30 22 179:9 / /data rw - ext4 /dev/y2data rw\n",
        ),
    ] {
        let path = dir.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let root = Root::new(&dir);
    let (events, _) = mpsc::channel();
    let (_, orders) = mpsc::channel();
    let (journal, desired) = (Journal::new(&root), Desired::load(&root));
    let wake = Wake::new().unwrap();
    let mut controller = Controller::new(&root, journal, events, orders, wake, desired);
    controller.flush.limit = limit;
    controller.flush.listen = listen;
    ANSWERS.set(answers.into());
    (controller, dir)
}

/// The journal's rows about the limit.
fn rows(dir: &std::path::Path) -> Vec<Value> {
    let journal = dir.join("data/system/platform/bluetooth-journal.jsonl");
    let text = std::fs::read_to_string(journal).unwrap_or_default();
    let rows = text
        .lines()
        .map(|l| serde_json::from_str::<Value>(l).unwrap());
    rows.filter(|r| r["event"].as_str().unwrap().starts_with("flush_limit"))
        .collect()
}

fn dev(audio: bool) -> world::Dev {
    world::Dev {
        address: ADDRESS.into(),
        connected: true,
        audio,
        ..world::Dev::default()
    }
}

const fn asked(status: Option<u8>) -> io::Result<Limited> {
    Ok(Limited::Asked { handle: 50, status })
}

#[test]
fn every_new_link_gets_the_stock_limit() {
    let (mut controller, dir) = controller("new", vec![asked(Some(0)), asked(None)]);
    // A first pairing is not known as headphones yet when its link comes.
    controller.connected(&dev(true), Instant::now());
    controller.connected(&dev(false), Instant::now());
    let one = (0, ADDRESS.to_owned(), 1600);
    assert_eq!(ASKED.take(), [one.clone(), one]);
    let rows = rows(&dir);
    assert_eq!(rows.len(), 2, "{rows:?}");
    assert_eq!(rows[0]["event"], "flush_limit");
    assert_eq!(rows[0]["ms"], 1000);
    assert_eq!(rows[0]["handle"], 50);
    assert_eq!(rows[0]["status"], 0);
    assert_eq!(rows[1]["status"], Value::Null);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_refusal_is_said_once_and_nothing_listens() {
    let gone = || Err(io::Error::from(io::ErrorKind::NotFound));
    let answers = vec![
        asked(Some(1)),
        asked(Some(1)),
        Ok(Limited::Unmarked),
        gone(),
    ];
    let (mut controller, dir) = controller("refused", answers);
    for _ in 0..4 {
        controller.connected(&dev(true), Instant::now());
    }
    let rows = rows(&dir);
    assert_eq!(rows.len(), 3, "{rows:?}");
    assert!(rows.iter().all(|r| r["event"] == "flush_limit_failed"));
    assert_eq!(rows[0]["status"], 1);
    assert_eq!(rows[1]["unsupported"], true);
    assert!(rows[2]["error"].is_string());
    assert_eq!(LISTENED.take(), 0);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn one_listener_runs_and_a_new_one_after_it_ended() {
    let answers = (0..3).map(|_| asked(Some(0))).collect();
    let (mut controller, dir) = controller("listener", answers);
    controller.connected(&dev(true), Instant::now());
    let end = Instant::now() + 5000 * MS;
    while !controller.flush.listener.as_ref().unwrap().is_finished() {
        assert!(Instant::now() < end, "it goes on without an adapter");
        std::thread::sleep(MS);
    }
    controller.connected(&dev(true), Instant::now());
    assert_eq!(LISTENED.take(), 2);
    // One that still runs is kept.
    let (stop, stopped) = mpsc::channel::<()>();
    controller.flush.listener = Some(std::thread::spawn(move || {
        let _ = stopped.recv();
    }));
    controller.connected(&dev(true), Instant::now());
    assert_eq!(LISTENED.take(), 0);
    drop(stop);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn a_file_switches_the_limit_off_for_the_next_link() {
    let (mut controller, dir) = controller("off", vec![asked(Some(0))]);
    let switch = dir.join("data/bluetooth/flush-limit");
    std::fs::write(&switch, "off\n").unwrap();
    controller.connected(&dev(true), Instant::now());
    assert_eq!(ASKED.take(), []);
    assert_eq!(rows(&dir)[0]["off"], true);
    std::fs::remove_file(switch).unwrap();
    controller.connected(&dev(true), Instant::now());
    assert_eq!(ASKED.take().len(), 1);
    std::fs::remove_dir_all(dir).unwrap();
}

#[test]
fn dropped_packets_share_a_row_with_their_number_and_time() {
    let (ours, chip) = packets();
    let drops = Drops::from_packets(ours);
    let dropped = || y2p_core::sys::write(chip.as_fd(), &[0x04, 0x11, 2, 50, 0]).unwrap();
    let (row, told) = mpsc::channel();
    let watcher = std::thread::spawn(move || {
        watch(&drops, 300 * MS, |r| {
            let _ = row.send(r);
        })
    });
    let before = y2p_core::clock::wall();
    for _ in 0..3 {
        dropped();
        std::thread::sleep(20 * MS);
    }
    let first = told.recv_timeout(5000 * MS).expect("a row");
    assert_eq!(first["flushes"], 3);
    assert_eq!(first["handle"], 50);
    let from = first["from"].as_f64().unwrap();
    assert!((before - 0.01..before + 0.25).contains(&from), "{from}");
    let seconds = first["seconds"].as_f64().unwrap();
    assert!((0.03..0.3).contains(&seconds), "{seconds}");
    // Nothing more is said until something is dropped, and what was is not lost with the adapter.
    assert!(told.recv_timeout(400 * MS).is_err());
    dropped();
    std::thread::sleep(20 * MS);
    drop(chip);
    let last = told.recv_timeout(5000 * MS).expect("a row");
    assert_eq!(last["flushes"], 1);
    watcher.join().unwrap();
}
