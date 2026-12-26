// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use std::{
    ffi::OsStr,
    fs,
    os::{
        fd::AsRawFd,
        unix::{
            ffi::OsStrExt,
            fs::{symlink, MetadataExt, PermissionsExt},
            net::UnixListener,
        },
    },
    process::Command,
    sync::mpsc,
};

const TOP: &str = "/data/reborn";
const LARGE: Limits = Limits {
    entries: 1000,
    needed: Duration::MAX,
    rest: Duration::MAX,
};

fn few(entries: usize) -> Limits {
    Limits { entries, ..LARGE }
}

/// The owner everything in a fixture has already.
fn mine(fixture: &Fixture) -> (u32, u32) {
    let meta = fs::metadata(fixture.base()).unwrap();
    (meta.uid(), meta.gid())
}

/// The device path an open descriptor is on.
fn path_of(fixture: &Fixture, fd: BorrowedFd<'_>) -> String {
    let path = fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).unwrap();
    let base = fs::canonicalize(fixture.base()).unwrap();
    let inside = path.strip_prefix(base).expect("only below the fixture");
    format!("/{}", inside.display())
}

/// Repair for an owner nothing has yet; `change` stands for the change, which nothing here may do.
fn repair_with(
    fixture: &Fixture,
    tree: Tree,
    limits: Limits,
    mut change: impl FnMut(&str) -> io::Result<()>,
) -> (Report, Vec<String>) {
    let (uid, gid) = mine(fixture);
    let mut order = Vec::new();
    let mut record = |fd: BorrowedFd<'_>| {
        let path = path_of(fixture, fd);
        change(&path)?;
        order.push(path);
        Ok(())
    };
    let repair = Repair::new(tree, limits, (uid + 1, gid + 1), &mut record);
    let report = repair.run(&fixture.root);
    assert_eq!(report.changed, order.len());
    (report, order)
}

fn repair(fixture: &Fixture, tree: Tree, limits: Limits) -> (Report, Vec<String>) {
    repair_with(fixture, tree, limits, |_| Ok(()))
}

fn at(order: &[String], path: &str) -> usize {
    let found = order.iter().position(|p| p == path);
    found.unwrap_or_else(|| panic!("{path} is not in {order:?}"))
}

fn has(order: &[String], path: &str) -> bool {
    order.iter().any(|p| p == path)
}

fn reason<'a>(report: &'a Report, path: &str) -> &'a str {
    let found = report.left.iter().find(|left| left.path == path);
    &found.unwrap_or_else(|| panic!("{path}: {report:?}")).reason
}

fn player() -> Fixture {
    let fixture = Fixture::new();
    for name in [
        "state/a.json",
        "state/deep/b.json",
        "state/deep/deeper/c.json",
        "cache/d",
        "logs/e",
        "library.db",
        "library.db-wal",
        "other",
    ] {
        fixture.put(&format!("{TOP}/{name}"), name);
    }
    fixture.mkdir(&format!("{TOP}/empty"));
    fixture
}

#[test]
fn files_come_before_their_folder_and_the_top_comes_last() {
    let fixture = player();
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(report.state, State::Ready);
    assert!(report.left.is_empty(), "{report:?}");
    assert_eq!(order.len(), 8 + 6 + 1);
    assert_eq!(order.last().unwrap(), TOP);
    // Wherever the run is cut off, no folder was changed before all it holds.
    for (index, folder) in order.iter().enumerate() {
        let inside = format!("{folder}/");
        assert!(!order[index..].iter().any(|p| p.starts_with(&inside)));
    }
}

#[test]
fn nothing_is_changed_twice() {
    let fixture = player();
    let (_, order) = repair(&fixture, Tree::Player, LARGE);
    let once: HashSet<&String> = order.iter().collect();
    assert_eq!(once.len(), order.len());
    // What has the owner already is not touched, but looked at: a run may have been cut off in it.
    let mut refuse = |_: BorrowedFd<'_>| panic!("changed again");
    let report = Repair::new(Tree::Player, LARGE, mine(&fixture), &mut refuse).run(&fixture.root);
    assert_eq!((report.state, report.changed), (State::Ready, 0));
    assert_eq!(report.seen, 8 + 6);
}

#[test]
fn a_link_is_neither_followed_nor_changed() {
    let fixture = player();
    fixture.put("/data/updates/state.json", "root's");
    let link = |target: &str, name: &str| {
        symlink(fixture.path(target), fixture.path(&format!("{TOP}/{name}"))).unwrap();
    };
    link("/data/updates", "state/folder");
    link("/data/updates/state.json", "state/file");
    link("/data/updates", "diagnostics");
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert!(order.iter().all(|p| p.starts_with(TOP)), "{order:?}");
    for name in ["state/folder", "state/file", "diagnostics"] {
        let path = format!("{TOP}/{name}");
        assert_eq!(reason(&report, &path), "link");
        assert!(!has(&order, &path));
    }
    // Also when the tree itself is one.
    let fixture = Fixture::new();
    fixture.put("/data/updates/state.json", "root's");
    symlink("updates", fixture.path(TOP)).unwrap();
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(reason(&report, TOP), "link");
    assert!(order.is_empty());
}

#[test]
fn a_device_or_pipe_is_left_and_named() {
    let fixture = player();
    let pipe = format!("{TOP}/state/pipe");
    make_pipe(&fixture, &pipe);
    let socket = format!("{TOP}/state/socket");
    let _listener = UnixListener::bind(fixture.path(&socket)).unwrap();
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(reason(&report, &pipe), "pipe");
    assert_eq!(reason(&report, &socket), "socket");
    assert!(!has(&order, &pipe) && !has(&order, &socket));
    let device = Stat {
        mode: libc::S_IFBLK,
        ..Stat::default()
    };
    assert_eq!(kind(&device), "device");
}

fn make_pipe(fixture: &Fixture, name: &str) {
    let made = Command::new("mkfifo").arg(fixture.path(name)).status();
    assert!(made.unwrap().success());
}

#[test]
fn what_is_left_does_not_block_its_folder() {
    let fixture = player();
    symlink("a.json", fixture.path(&format!("{TOP}/state/link"))).unwrap();
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(report.state, State::Ready);
    assert_eq!(report.left.len(), 1);
    assert!(has(&order, &format!("{TOP}/state")));
    assert!(has(&order, TOP));
}

#[test]
fn a_name_that_vanishes_is_skipped() {
    let fixture = Fixture::new();
    for name in ["a", "b", "c"] {
        fixture.put(&format!("{TOP}/state/{name}"), "");
        fixture.put(&format!("{TOP}/state/{name}.d/inside"), "");
    }
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        let state = fixture.path(&format!("{TOP}/state"));
        if fixture.path(path).parent() == Some(&state) {
            for entry in fs::read_dir(&state).unwrap().flatten() {
                if entry.path() == fixture.path(path) {
                } else if entry.path().is_dir() {
                    fs::remove_dir_all(entry.path()).unwrap();
                } else {
                    fs::remove_file(entry.path()).unwrap();
                }
            }
        }
        Ok(())
    });
    assert_eq!(report.state, State::Ready, "{report:?}");
    assert!(report.left.is_empty());
    assert_eq!(
        order[order.len() - 2..],
        [format!("{TOP}/state"), TOP.into()]
    );
}

#[test]
fn a_missing_tree_is_ready() {
    let fixture = Fixture::new();
    for tree in [Tree::Player, Tree::Music] {
        let (report, _) = repair(&fixture, tree, LARGE);
        assert_eq!((report.state, report.seen), (State::Ready, 0));
        assert!(report.left.is_empty());
    }
    fixture.put("/data/music/a.mp3", "");
    let (report, order) = repair(&fixture, Tree::Music, LARGE);
    assert_eq!(report.state, State::Ready);
    assert_eq!(order, ["/data/music/a.mp3", "/data/music"]);
}

#[test]
fn a_file_whose_link_count_changed_since_the_count_is_left() {
    let fixture = Fixture::new();
    let state = format!("{TOP}/state");
    for name in ["a", "b"] {
        fixture.put(&format!("{state}/{name}"), "");
    }
    fixture.put(&format!("{state}/twice"), "");
    let path = |name: &str| fixture.path(&format!("{state}/{name}"));
    fs::hard_link(path("twice"), path("again")).unwrap();
    let mut linked = Vec::new();
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |changed| {
        if linked.is_empty() {
            for name in ["a", "b", "twice"] {
                let whole = format!("{state}/{name}");
                let same = fs::metadata(path(name)).unwrap().ino()
                    == fs::metadata(fixture.path(changed)).unwrap().ino();
                if !same {
                    fs::hard_link(path(name), fixture.path(&format!("/data/{name}"))).unwrap();
                    linked.push(whole);
                }
            }
        }
        Ok(())
    });
    assert!(linked.len() >= 2);
    for file in &linked {
        assert!(!has(&order, file), "{file} in {order:?}");
    }
    assert!(report.left.iter().all(|left| left.reason == "other_names"));
    assert!(report.left.len() >= 2);
    assert_eq!(report.state, State::Ready);
}

#[test]
fn music_leaves_every_file_with_two_names() {
    let fixture = Fixture::new();
    let top = "/media/internal/music";
    fixture.put(&format!("{top}/Album/one.mp3"), "");
    fixture.put(&format!("{top}/Apps/app"), "");
    let one = fixture.path(&format!("{top}/Album/one.mp3"));
    fs::hard_link(one, fixture.path(&format!("{top}/two.mp3"))).unwrap();
    let (report, order) = repair(&fixture, Tree::Music, LARGE);
    for name in ["Album/one.mp3", "two.mp3"] {
        assert_eq!(reason(&report, &format!("{top}/{name}")), "other_names");
        assert!(!has(&order, &format!("{top}/{name}")));
    }
    assert!(at(&order, &format!("{top}/Album")) < at(&order, top));
    assert!(has(&order, &format!("{top}/Apps/app")));
    assert_eq!(report.state, State::Ready);
}

#[test]
fn another_mount_is_not_entered() {
    // No mount can be made here: a top on another device makes everything below it another mount's.
    let fixture = player();
    let (uid, gid) = mine(&fixture);
    let mut order = Vec::new();
    let mut record = |fd: BorrowedFd<'_>| {
        order.push(path_of(&fixture, fd));
        Ok(())
    };
    let mut repair = Repair::new(Tree::Player, LARGE, (uid + 1, gid + 1), &mut record);
    assert!(repair.open(&fixture.root, TOP).unwrap());
    repair.device += 1;
    repair.walk();
    let report = repair.report();
    assert_eq!(order, [TOP]);
    assert_eq!(report.state, State::Ready);
    for name in ["state", "cache", "library.db"] {
        assert_eq!(reason(&report, &format!("{TOP}/{name}")), "other_mount");
    }
    assert_eq!(report.seen, 7, "nothing below them");
}

#[test]
fn a_file_with_a_name_outside_the_tree_is_left_and_named() {
    let fixture = player();
    fixture.put("/data/updates/secret", "root's");
    let inside = [
        format!("{TOP}/state/planted"),
        format!("{TOP}/cache/planted"),
    ];
    for name in &inside {
        fs::hard_link(fixture.path("/data/updates/secret"), fixture.path(name)).unwrap();
    }
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    for name in &inside {
        assert_eq!(reason(&report, name), "other_names");
        assert!(!has(&order, name));
    }
    assert_eq!(report.state, State::Ready);
    assert!(has(&order, &format!("{TOP}/state")));
}

#[test]
fn both_names_inside_the_tree_are_fine() {
    let fixture = player();
    let link = |from: &str, to: &str| {
        let path = |name: &str| fixture.path(&format!("{TOP}/{name}"));
        fs::hard_link(path(from), path(to)).unwrap();
    };
    link("state/a.json", "state/.a.json.tmp");
    link("state/deep/b.json", "cache/b.json");
    link("logs/e", "cache/e");
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(report.state, State::Ready);
    assert!(report.left.is_empty(), "{report:?}");
    let either = ["state/a.json", "state/.a.json.tmp"].map(|n| format!("{TOP}/{n}"));
    assert_eq!(either.iter().filter(|name| has(&order, name)).count(), 1);
    assert!(has(&order, &format!("{TOP}/state/deep/b.json")));
    assert!(has(&order, &format!("{TOP}/logs/e")));
}

#[test]
fn a_name_that_is_no_utf8_is_handled() {
    let fixture = player();
    let state = fixture.path(&format!("{TOP}/state"));
    fs::write(state.join(OsStr::from_bytes(b"caf\xe9")), "").unwrap();
    symlink("a.json", state.join(OsStr::from_bytes(b"\xff\"link"))).unwrap();
    let (report, order) = repair(&fixture, Tree::Player, LARGE);
    assert_eq!(report.state, State::Ready);
    assert!(order
        .iter()
        .any(|p| p.starts_with(&format!("{TOP}/state/caf"))));
    assert_eq!(
        reason(&report, &format!("{TOP}/state/\\udcff\"link")),
        "link"
    );
    let text = Reply::sorted(&report, 0).unwrap().stdout;
    let read: serde_json::Value = serde_json::from_str(&text).unwrap();
    let path = read.pointer("/left/0/path").unwrap();
    assert_eq!(path, &format!("{TOP}/state/\\udcff\"link"));
}

#[test]
fn the_first_error_leaves_its_folder_and_every_folder_above_unchanged() {
    let fixture = player();
    let bad = format!("{TOP}/state/deep/b.json");
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        if path == bad {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    });
    assert_eq!(report.state, State::Incomplete);
    assert_eq!(reason(&report, &bad), "change_failed: errno 5");
    for folder in ["/state/deep", "/state", ""] {
        assert!(!has(&order, &format!("{TOP}{folder}")), "{folder}");
    }
    assert!(has(&order, &format!("{TOP}/state/deep/deeper")));
    // A folder that cannot be changed holds up those above it too.
    let bad = format!("{TOP}/state/deep");
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        if path == bad {
            return Err(io::Error::from_raw_os_error(libc::EROFS));
        }
        Ok(())
    });
    assert_eq!(report.state, State::Incomplete);
    assert!(has(&order, &format!("{TOP}/logs")) && !has(&order, TOP));
    assert!(!has(&order, &format!("{TOP}/state")));
}

#[test]
fn an_error_in_what_the_player_can_do_without_is_still_ready() {
    let fixture = player();
    fixture.put(&format!("{TOP}/cache/a/x"), "");
    // The first one looked at in its folder, a later one, a folder, and a file in the top.
    for (bad, unchanged) in [
        ("cache/a/x", &["cache/a", "cache"][..]),
        ("cache/d", &["cache"]),
        ("logs", &[]),
        ("other", &[]),
    ] {
        let bad = format!("{TOP}/{bad}");
        let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
            if path == bad {
                return Err(io::Error::from_raw_os_error(libc::EIO));
            }
            Ok(())
        });
        assert_eq!(report.state, State::Ready, "{bad}");
        assert_eq!(reason(&report, &bad), "change_failed: errno 5");
        assert_eq!(report.left.len(), 1, "{report:?}");
        for folder in unchanged {
            assert!(!has(&order, &format!("{TOP}/{folder}")), "{bad}: {folder}");
        }
        // All else is done, and the top last.
        assert_eq!(order.len(), 9 + 7 + 1 - 1 - unchanged.len(), "{order:?}");
        assert_eq!(order.last().unwrap(), TOP);
    }
}

#[test]
fn a_folder_that_keeps_changing_or_moves_away_is_ready_only_outside_what_is_needed() {
    for (folder, state) in [("cache", State::Ready), ("state", State::Incomplete)] {
        let fixture = Fixture::new();
        let busy = format!("{TOP}/{folder}");
        fixture.put(&format!("{busy}/0"), "");
        let mut made = 0;
        let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
            if path.starts_with(&busy) {
                made += 1;
                fixture.put(&format!("{busy}/{made}"), "");
            }
            Ok(())
        });
        assert_eq!(reason(&report, &busy), "busy");
        assert_eq!(report.state, state, "{folder}");
        assert_eq!(has(&order, TOP), state == State::Ready);

        // Deeper than the folders kept open, so that it is entered again from below.
        let fixture = Fixture::new();
        let deep = "d/".repeat(OPEN + 8);
        fixture.put(&format!("{TOP}/{folder}/{deep}x"), "");
        fixture.mkdir("/data/elsewhere");
        let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
            if path.ends_with("/x") {
                let above = format!("{TOP}/{folder}/d/d/d");
                let away = fixture.path("/data/elsewhere/d");
                fs::rename(fixture.path(&above), away).unwrap();
            }
            Ok(())
        });
        let moved = |left: &Left| left.reason.starts_with("moved: ");
        assert!(report.left.iter().any(moved), "{report:?}");
        assert_eq!(report.state, state, "{folder}");
        assert_eq!(has(&order, TOP), state == State::Ready);
        assert!(!has(&order, &format!("{TOP}/{folder}")));
    }
}

#[test]
fn an_error_is_named_before_what_was_left_on_purpose() {
    let fixture = player();
    for index in 0..REPORTED + 5 {
        symlink("a", fixture.path(&format!("{TOP}/state/{index}"))).unwrap();
    }
    let bad = format!("{TOP}/cache/d");
    let (report, _) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        if path == bad {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    });
    assert_eq!(report.state, State::Ready);
    assert_eq!(report.left.len(), REPORTED);
    assert_eq!(report.left[0].path, bad);
    assert_eq!(report.left[1].reason, "link");
}

#[test]
fn over_the_limit_no_folder_is_changed() {
    let fixture = player();
    let (report, order) = repair(&fixture, Tree::Player, few(4));
    assert_eq!(report.state, State::Incomplete);
    assert_eq!(reason(&report, TOP), "limit");
    let folder = |path: &String| fixture.path(path).is_dir();
    assert!(!order.iter().any(folder), "{order:?}");
    // Out of time.
    let none = Limits {
        needed: Duration::ZERO,
        ..LARGE
    };
    let (report, order) = repair(&fixture, Tree::Player, none);
    assert_eq!(report.state, State::Incomplete);
    assert!(order.is_empty());
    let fixture = Fixture::new();
    for index in 0..6 {
        fixture.put(&format!("/data/music/Album/{index}"), "");
    }
    let (report, order) = repair(&fixture, Tree::Music, few(5));
    assert_eq!(report.state, State::Incomplete);
    assert!(!has(&order, "/data/music/Album") && !has(&order, "/data/music"));
    let (report, _) = repair(&fixture, Tree::Music, few(7));
    assert_eq!(report.state, State::Ready, "exactly as many as allowed");
}

#[test]
fn only_the_two_known_trees_are_accepted() {
    let routed = |args: &[&str]| match crate::cli::parse(args) {
        crate::cli::Outcome::Parsed(canonical) => {
            let canonical: Vec<&str> = canonical.iter().map(String::as_str).collect();
            crate::commands::route(&canonical).is_some()
        }
        _ => false,
    };
    assert!(routed(&["data-owner", "repair", "player"]), "no command");
    assert!(routed(&["data-owner", "repair", "music"]));
    for args in [
        &["data-owner", "repair", "/data/updates"][..],
        &["data-owner", "repair", "/data/reborn"],
        &["data-owner", "repair", "player", "/data"],
        &["data-owner", "repair", "player", "--path", "/data"],
        &["data-owner", "repair"],
        &["data-owner", "player"],
    ] {
        assert!(!routed(args), "{args:?}");
        assert!(crate::commands::route(args).is_none(), "{args:?}");
    }
    assert_eq!(Tree::Player.tops(), ["/data/reborn"]);
    let music = ["/media/internal/music", "/data/music"];
    assert_eq!(Tree::Music.tops(), music);
}

#[test]
fn a_pipe_nobody_writes_to_does_not_stop_the_walk() {
    let (done, wait) = mpsc::channel();
    std::thread::spawn(move || {
        let fixture = player();
        make_pipe(&fixture, &format!("{TOP}/state/pipe"));
        make_pipe(&fixture, &format!("{TOP}/library.db-shm"));
        let (report, _) = repair(&fixture, Tree::Player, LARGE);
        done.send(report.state).unwrap();
    });
    let state = wait.recv_timeout(Duration::from_secs(20));
    assert_eq!(state.expect("it waits at the pipe"), State::Ready);
}

#[test]
fn over_the_limit_in_the_cache_is_still_ready() {
    let fixture = player();
    for index in 0..30 {
        fixture.put(&format!("{TOP}/cache/covers/{index}"), "");
    }
    let no_time = Limits {
        rest: Duration::ZERO,
        ..LARGE
    };
    for limits in [few(20), no_time] {
        let (report, order) = repair(&fixture, Tree::Player, limits);
        assert_eq!(report.state, State::Ready);
        assert_eq!(reason(&report, &format!("{TOP}/cache")), "limit");
        for folder in ["cache", "cache/covers"] {
            assert!(!has(&order, &format!("{TOP}/{folder}")));
        }
        assert!(at(&order, &format!("{TOP}/state")) < at(&order, TOP));
        assert!(has(&order, &format!("{TOP}/library.db-wal")));
    }
}

#[test]
fn state_and_library_are_done_first() {
    let fixture = player();
    let (_, order) = repair(&fixture, Tree::Player, LARGE);
    let needed = ["state", "library.db", "library.db-wal"];
    let last = needed.map(|name| at(&order, &format!("{TOP}/{name}")));
    let last = last.into_iter().max().unwrap();
    assert_eq!(last, 7, "{order:?}");
    assert!(at(&order, &format!("{TOP}/logs")) < at(&order, &format!("{TOP}/cache/d")));
}

#[test]
fn a_file_made_during_the_walk_comes_before_its_folder_or_right_after() {
    let fixture = player();
    let state = format!("{TOP}/state");
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        if path == format!("{state}/a.json") {
            fixture.put(&format!("{state}/new"), "");
        } else if path == state {
            fixture.put(&format!("{state}/late"), "");
        }
        Ok(())
    });
    assert_eq!(report.state, State::Ready);
    assert!(at(&order, &format!("{state}/new")) < at(&order, &state));
    assert_eq!(at(&order, &format!("{state}/late")), at(&order, &state) + 1);
    // New ones without an end: not given, and it ends.
    let mut made = 0;
    let (report, order) = repair_with(&fixture, Tree::Player, LARGE, |path| {
        if path.starts_with(&format!("{state}/")) {
            made += 1;
            fixture.put(&format!("{state}/more-{made}"), "");
        }
        Ok(())
    });
    assert_eq!(report.state, State::Incomplete);
    assert_eq!(reason(&report, &state), "busy");
    assert!(!has(&order, &state) && !has(&order, TOP));
}

#[test]
fn a_file_swapped_under_its_name_is_not_the_one_changed() {
    let fixture = Fixture::new();
    let name = format!("{TOP}/state/a");
    fixture.put(&name, "the file looked at");
    let (path, aside) = (fixture.path(&name), fixture.path("/data/aside"));
    let old = fs::File::open(&path).unwrap();
    let (uid, gid) = mine(&fixture);
    let mut changed = Vec::new();
    let mut record = |fd: BorrowedFd<'_>| {
        let stat = sys::fstat(fd)?;
        if stat.is_file() && changed.is_empty() {
            fs::write(&aside, "another file").unwrap();
            fs::rename(&aside, &path).unwrap();
            let before = fs::metadata(&path).unwrap();
            let time = |meta: &fs::Metadata| (meta.ctime(), meta.ctime_nsec());
            let was = time(&old.metadata().unwrap());
            std::thread::sleep(Duration::from_millis(20));
            // The real change, to the owner it has: only its time tells which file it met.
            sys::chown_open(fd, uid, gid)?;
            assert_eq!(time(&fs::metadata(&path).unwrap()), time(&before));
            assert_ne!(time(&old.metadata().unwrap()), was);
        }
        changed.push(stat.ino);
        Ok(())
    };
    let repair = Repair::new(Tree::Player, LARGE, (uid + 1, gid + 1), &mut record);
    let report = repair.run(&fixture.root);
    assert_eq!(report.state, State::Ready);
    assert_eq!(changed[0], old.metadata().unwrap().ino());
    // The other one is met by the look before its folder is given.
    assert_eq!(changed[1], fs::metadata(&path).unwrap().ino());
    assert_eq!(changed.len(), 4);
}

#[test]
fn a_deep_tree_needs_neither_stack_nor_descriptors() {
    const DEPTH: usize = 3000;
    let fixture = player();
    let mut folder: OwnedFd = fs::File::open(fixture.path(&format!("{TOP}/state")))
        .unwrap()
        .into();
    for _ in 0..DEPTH {
        sys::mkdirat(folder.as_fd(), c"d", 0o755).unwrap();
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_CLOEXEC;
        folder = sys::openat(Some(folder.as_fd()), c"d", flags, 0).unwrap();
    }
    drop(sys::openat(Some(folder.as_fd()), c"file", libc::O_CREAT, 0o644).unwrap());
    drop(folder);
    let (uid, gid) = mine(&fixture);
    let (mut most, mut inodes) = (0, HashSet::new());
    let mut record = |fd: BorrowedFd<'_>| {
        most = most.max(fd.as_raw_fd());
        inodes.insert(sys::fstat(fd)?.ino);
        Ok(())
    };
    let limits = few(DEPTH + 100);
    let repair = Repair::new(Tree::Player, limits, (uid + 1, gid + 1), &mut record);
    let report = repair.run(&fixture.root);
    let gone = Command::new("rm")
        .arg("-rf")
        .arg(fixture.path(TOP))
        .status();
    assert!(gone.unwrap().success());
    assert_eq!(report.state, State::Ready, "{report:?}");
    assert_eq!(report.changed, DEPTH + 1 + 15);
    assert_eq!(inodes.len(), report.changed);
    assert!(most < 1000, "descriptor {most}");
}

#[test]
fn music_gives_way() {
    let nice = std::thread::spawn(|| {
        let fixture = Fixture::new();
        fixture.mkdir("/run/y2");
        run(&fixture.root, Tree::Music).unwrap();
        let stat = fs::read_to_string("/proc/thread-self/stat").unwrap();
        let fields = stat.rsplit_once(") ").unwrap().1;
        fields.split(' ').nth(16).unwrap().to_owned()
    });
    assert_eq!(nice.join().unwrap(), "19");
}

// ---- the music beside the player ---------------------------------------------------------------

const INTERNAL: &str = "/media/internal/music";
const STATE: &str = "/run/y2-live/music-owner.json";

/// Four files in three folders, and the folder of the locks.
fn songs() -> Fixture {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    for name in ["A/1.mp3", "A/2.mp3", "Z/3.mp3", "Playlists/x.m3u8"] {
        fixture.put(&format!("{INTERNAL}/{name}"), name);
    }
    fixture
}

fn hold(fixture: &Fixture) -> fs::File {
    let lock = y2p_core::lock::try_exclusive(&fixture.path(LOCK)).unwrap();
    lock.expect("the lock is free")
}

fn is_free(fixture: &Fixture) -> bool {
    let lock = y2p_core::lock::try_exclusive(&fixture.path(LOCK));
    lock.unwrap().is_some()
}

fn told(state: &str, boottime_s: f64, changed: u64) -> String {
    format!("{{\"state\":\"{state}\",\"boottime_s\":{boottime_s:?},\"changed\":{changed}}}\n")
}

/// The state and its total.
fn state(fixture: &Fixture) -> (String, u64) {
    let state = fixture.json(STATE);
    assert!(state["boottime_s"].as_f64().unwrap() > 0.0, "{state}");
    let name = state["state"].as_str().unwrap().to_owned();
    (name, state["changed"].as_u64().unwrap())
}

fn is(name: &str, changed: u64) -> (String, u64) {
    (name.to_owned(), changed)
}

/// The repair as the only one, for an owner nothing has yet; `change` stands for each change.
fn alone_with(
    fixture: &Fixture,
    change: impl FnMut(&str) -> io::Result<()>,
) -> (Report, Vec<String>) {
    let mut order = Vec::new();
    let report = alone(&fixture.root, Duration::ZERO, || {
        let (report, done) = repair_with(fixture, Tree::Music, LARGE, change);
        order = done;
        report
    });
    (report.unwrap().expect("nothing else works"), order)
}

/// A repair that finds everything done.
fn alone_with_nothing_to_do(fixture: &Fixture) -> Report {
    let owner = mine(fixture);
    let report = alone(&fixture.root, Duration::ZERO, || {
        let mut refuse = |_: BorrowedFd<'_>| panic!("changed again");
        Repair::new(Tree::Music, LARGE, owner, &mut refuse).run(&fixture.root)
    });
    report.unwrap().expect("nothing else works")
}

#[test]
fn the_state_goes_from_running_to_ready_with_the_number_changed() {
    let fixture = songs();
    let mut during = Vec::new();
    let (report, order) = alone_with(&fixture, |_| {
        during.push(fixture.read(STATE));
        assert!(!is_free(&fixture), "nothing holds the lock");
        Ok(())
    });
    assert_eq!((report.state, order.len()), (State::Ready, 4 + 3 + 1));
    assert_eq!(during.len(), 8);
    let began = fixture.json(STATE)["boottime_s"].as_f64().unwrap();
    assert!(began > 0.0);
    for state in &during {
        assert_eq!(*state, told("Running", began, 0));
    }
    assert_eq!(fixture.read(STATE), told("Ready", began, 8));
    // The folder's group reads it; only root can put another in its place.
    assert_eq!(fixture.mode(STATE) & 0o7777, 0o640);
    assert_eq!(fixture.mode("/run/y2-live") & 0o7777, 0o2750);
    assert_eq!(fixture.mode(LOCK) & 0o7777, 0o600);
}

#[test]
fn two_repairs_one_after_the_other_add_up() {
    let fixture = songs();
    alone_with(&fixture, |_| Ok(()));
    let first = fixture.json(STATE);
    std::thread::sleep(Duration::from_millis(5));
    let mut during = None;
    alone_with(&fixture, |_| {
        during.get_or_insert_with(|| fixture.read(STATE));
        Ok(())
    });
    assert_eq!(state(&fixture), is("Ready", 16));
    let began = fixture.json(STATE)["boottime_s"].as_f64().unwrap();
    assert_eq!(during.unwrap(), told("Running", began, 8));
    assert!(began > first["boottime_s"].as_f64().unwrap());
}

#[test]
fn an_error_ends_in_incomplete() {
    let fixture = songs();
    let refused = format!("{INTERNAL}/A/1.mp3");
    let (report, order) = alone_with(&fixture, |path| {
        if path == refused {
            return Err(io::Error::from_raw_os_error(libc::EIO));
        }
        Ok(())
    });
    assert_eq!(report.state, State::Incomplete);
    assert!(!order.is_empty());
    assert_eq!(state(&fixture), is("Incomplete", order.len() as u64));
    assert!(is_free(&fixture));
}

#[test]
fn a_repair_that_cannot_lock_is_incomplete() {
    let fixture = songs();
    fixture.mkdir(LOCK);
    fixture.put(STATE, &told("Ready", 9.5, 3));
    let result = alone(&fixture.root, Duration::ZERO, || panic!("without the lock"));
    assert!(result.is_err());
    assert_eq!(state(&fixture), is("Incomplete", 3));
}

#[test]
fn a_state_that_cannot_be_written_does_not_end_the_repair() {
    let fixture = songs();
    fixture.mkdir(&format!("{STATE}/x"));
    let (report, order) = alone_with(&fixture, |_| Ok(()));
    assert_eq!((report.state, order.len()), (State::Ready, 8));
}

#[test]
fn a_second_run_changes_nothing_and_says_0() {
    let fixture = songs();
    let report = alone_with_nothing_to_do(&fixture);
    assert_eq!((report.changed, report.seen), (0, 4 + 3));
    assert_eq!(state(&fixture), is("Ready", 0));
    // After one that changed something the total stays as it was.
    fixture.put(STATE, &told("Ready", 9.5, 8));
    alone_with_nothing_to_do(&fixture);
    assert_eq!(state(&fixture), is("Ready", 8));
}

#[test]
fn a_killed_repair_between_two_others_loses_nothing_and_shows() {
    // With give-up between it and the next one, and when the next one had the lock first.
    for given_up in [true, false] {
        let fixture = songs();
        alone_with(&fixture, |_| Ok(()));
        let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            alone(&fixture.root, Duration::ZERO, || panic!("killed"))
        }));
        assert!(killed.is_err());
        assert_eq!(state(&fixture), is("Running", 8));
        if given_up {
            assert_eq!(give_up(&fixture.root).unwrap().code, 0);
            assert_eq!(state(&fixture), is("Incomplete", 9));
        }
        // What the killed one changed is done, and nobody counted it: the total still moves.
        alone_with_nothing_to_do(&fixture);
        assert_eq!(state(&fixture), is("Ready", 9));
    }
}

#[test]
fn without_internal_storage_it_ends_as_ready() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    assert_eq!(music(&fixture.root, false).unwrap().code, 0);
    assert_eq!(state(&fixture), is("Ready", 0));
    assert!(is_free(&fixture));
}

#[test]
fn a_second_repair_at_the_same_time_ends_at_once_and_writes_no_state() {
    let fixture = songs();
    let first = hold(&fixture);
    let began = Instant::now();
    assert!(music(&fixture.root, false).is_err());
    assert!(began.elapsed() < Duration::from_secs(5));
    assert!(!fixture.exists(STATE));
    drop(first);
    assert!(is_free(&fixture));
}

#[test]
fn with_wait_a_second_repair_runs_after_the_first() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    let first = hold(&fixture);
    std::thread::scope(|scope| {
        let second = scope.spawn(|| music(&fixture.root, true).unwrap().code);
        std::thread::sleep(Duration::from_millis(700));
        assert!(!second.is_finished() && !fixture.exists(STATE));
        // The end of the first, written before it lets go, is what the second goes on from.
        fixture.put(STATE, &told("Ready", 9.5, 3));
        drop(first);
        assert_eq!(second.join().unwrap(), 0);
    });
    assert_eq!(state(&fixture), is("Ready", 3));
    assert!(fixture.json(STATE)["boottime_s"] != 9.5);
}

#[test]
fn the_lock_ends_with_the_repair_whatever_it_started() {
    let fixture = songs();
    let mut child = None;
    alone_with(&fixture, |_| {
        child.get_or_insert_with(|| Command::new("sleep").arg("60").spawn().unwrap());
        Ok(())
    });
    let mut child = child.unwrap();
    let free = is_free(&fixture);
    child.kill().unwrap();
    child.wait().unwrap();
    assert!(free, "a program it started holds the lock");
}

#[test]
fn playlists_come_first() {
    let fixture = songs();
    for name in ["B", "C", "D", "Playlists.d", "playlists"] {
        fixture.put(&format!("{INTERNAL}/{name}/y"), "");
        fixture.put(&format!("/data/music/{name}/y"), "");
    }
    fixture.put("/data/music/Playlists/z.m3u8", "");
    let (_, order) = alone_with(&fixture, |_| Ok(()));
    // With its folder, so that a list can be added while the songs go on.
    let lists = format!("{INTERNAL}/Playlists");
    assert_eq!(order[..2], [format!("{lists}/x.m3u8"), lists]);
    let old = order.iter().position(|p| p.starts_with("/data/music/"));
    assert_eq!(order[old.unwrap()], "/data/music/Playlists/z.m3u8");
}

#[test]
fn music_that_comes_and_goes_meanwhile_is_no_error() {
    let fixture = songs();
    let mut first = true;
    let (report, order) = alone_with(&fixture, |_| {
        if std::mem::take(&mut first) {
            fs::remove_dir_all(fixture.path(&format!("{INTERNAL}/Z"))).unwrap();
            fixture.put(&format!("{INTERNAL}/New/5.mp3"), "");
            fixture.put(&format!("{INTERNAL}/Playlists/new.m3u8"), "");
        }
        Ok(())
    });
    assert_eq!(report.state, State::Ready, "{report:?}");
    for name in ["New/5.mp3", "New", "Playlists/new.m3u8", "Playlists"] {
        assert!(has(&order, &format!("{INTERNAL}/{name}")), "{name}");
    }
    assert!(!has(&order, &format!("{INTERNAL}/Z")));
}

#[test]
fn the_repair_of_the_music_ends_before_the_player_gives_up_on_it() {
    assert!(Tree::Music.limits().needed < Duration::from_secs(15 * 60));
    let fixture = songs();
    let none = Limits {
        needed: Duration::ZERO,
        ..LARGE
    };
    let (report, _) = repair(&fixture, Tree::Music, none);
    assert_eq!(report.state, State::Incomplete);
}

#[test]
fn giving_up_while_another_repair_works_changes_nothing() {
    let fixture = songs();
    let running = told("Running", 9.5, 3);
    fixture.put(STATE, &running);
    let first = hold(&fixture);
    assert_eq!(give_up(&fixture.root).unwrap().code, 0);
    assert_eq!(fixture.read(STATE), running);
    fixture.remove(STATE);
    assert_eq!(give_up(&fixture.root).unwrap().code, 0);
    assert!(!fixture.exists(STATE));
    drop(first);
}

#[test]
fn giving_up_tells_only_what_was_not_told() {
    for (before, after) in [
        ("Running", told("Incomplete", 9.5, 4)),
        ("Ready", told("Ready", 9.5, 3)),
        ("Incomplete", told("Incomplete", 9.5, 3)),
    ] {
        let fixture = songs();
        fixture.put(STATE, &told(before, 9.5, 3));
        assert_eq!(give_up(&fixture.root).unwrap().code, 0);
        assert_eq!(fixture.read(STATE), after, "{before}");
        assert!(is_free(&fixture));
    }
    // It was ended before it began.
    let fixture = songs();
    assert_eq!(give_up(&fixture.root).unwrap().code, 0);
    assert_eq!(state(&fixture), is("Incomplete", 0));
}

#[test]
fn the_player_reads_the_state_and_cannot_replace_it() {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    if !status.lines().any(|l| l.starts_with("Uid:\t0\t0\t")) {
        eprintln!("not root: the_player_reads_the_state_and_cannot_replace_it did not run");
        return;
    }
    let fixture = songs();
    fs::set_permissions(fixture.base(), fs::Permissions::from_mode(0o755)).unwrap();
    fixture.mkdir("/run/y2-live");
    std::os::unix::fs::chown(fixture.path("/run/y2-live"), None, Some(PLAYER)).unwrap();
    assert_eq!(music(&fixture.root, false).unwrap().code, 0);
    let song = fs::metadata(fixture.path(&format!("{INTERNAL}/A/1.mp3"))).unwrap();
    assert_eq!((song.uid(), song.gid()), (PLAYER, PLAYER));
    let script = "cat \"$1\" && ! { echo x >\"$1\"; } && ! rm -f \"$1\" && \
        ! touch \"${1%/*}/new\" && ! mv \"$1\" \"$1.old\"";
    let output = Command::new("setpriv")
        .args(["--reuid=991", "--regid=991", "--clear-groups"])
        .args(["sh", "-c", script, "sh"])
        .arg(fixture.path(STATE))
        .output()
        .unwrap();
    assert!(output.status.success(), "{output:?}");
    assert_eq!(state(&fixture), is("Ready", 8));
    assert_eq!(fixture.read(STATE).as_bytes(), output.stdout);
}

#[test]
fn the_music_can_be_waited_for_and_given_up() {
    let fixture = Fixture::new();
    fixture.mkdir("/run/y2");
    let runs = |args: &[&str]| match crate::cli::parse(args) {
        crate::cli::Outcome::Parsed(canonical) => {
            let canonical: Vec<&str> = canonical.iter().map(String::as_str).collect();
            let command = crate::commands::route(&canonical).expect("no such command");
            command(&fixture.root).is_ok()
        }
        _ => panic!("{args:?} is not in the parser"),
    };
    assert!(runs(&["data-owner", "repair", "music", "--wait"]));
    assert!(runs(&["data-owner", "give-up", "music"]));
    // The player's own files have neither a lock nor a state.
    fixture.remove(STATE);
    assert!(!runs(&["data-owner", "repair", "player", "--wait"]));
    assert!(!runs(&["data-owner", "give-up", "player"]));
    assert!(!runs(&["data-owner", "give-up", "music", "--wait"]));
    assert!(!fixture.exists(STATE));
}

// ---- a card that an older image filled ---------------------------------------------------------

const CARD: &str = "/run/y2/card";

/// A card's walk where the test's own user stands for root; `change` stands for each change.
fn card_with(
    fixture: &Fixture,
    from: (u32, u32),
    mut change: impl FnMut(&str) -> io::Result<()>,
) -> (Report, usize, Vec<String>) {
    let mut order = Vec::new();
    let mut record = |fd: BorrowedFd<'_>| {
        let path = path_of(fixture, fd);
        change(&path)?;
        order.push(path);
        Ok(())
    };
    let (uid, gid) = mine(fixture);
    let mut repair = Repair::new(Tree::Card(CARD), LARGE, (uid + 1, gid + 1), &mut record);
    repair.from = from;
    let (report, others) = repair.run_counting(&fixture.root);
    (report, others, order)
}

/// An old card: root's own songs and folders, some that everybody may read, and lost+found.
fn old_card() -> Fixture {
    let fixture = Fixture::new();
    for (name, folder, file) in [
        ("Album", 0o700, 0o600),
        ("Open", 0o755, 0o644),
        ("Group", 0o750, 0o640),
        ("lost+found", 0o700, 0o600),
        ("Album/lost+found", 0o700, 0o600),
    ] {
        fixture.put_mode(&format!("{CARD}/{name}/song"), "", file);
        mode(&fixture, name, folder);
    }
    fixture.put_mode(&format!("{CARD}/Open/private"), "", 0o600);
    fixture.put_mode(&format!("{CARD}/open"), "", 0o644);
    mode(&fixture, "", 0o755);
    fixture
}

fn mode(fixture: &Fixture, name: &str, mode: u32) {
    let path = fixture.path(&format!("{CARD}/{name}"));
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

#[test]
fn of_a_card_only_what_is_roots_alone_and_the_top_change() {
    let fixture = old_card();
    let (report, others, mut order) = card_with(&fixture, mine(&fixture), |_| Ok(()));
    assert_eq!((report.state, others), (State::Ready, 0), "{report:?}");
    assert_eq!(order.last().unwrap(), CARD);
    order.sort();
    let expected = [
        "",
        "/Album",
        "/Album/lost+found",
        "/Album/lost+found/song",
        "/Album/song",
        "/Open/private",
    ];
    assert_eq!(order, expected.map(|name| format!("{CARD}{name}")));
    assert_eq!(report.changed, order.len());
}

#[test]
fn of_a_card_nothing_of_another_user_changes() {
    let fixture = old_card();
    let (uid, gid) = mine(&fixture);
    // The same user with another group is another one too.
    for from in [(uid + 2, gid + 2), (uid, gid + 2), (uid + 2, gid)] {
        let (report, others, order) = card_with(&fixture, from, |_| Ok(()));
        assert_eq!((report.state, report.changed), (State::Ready, 0));
        assert_eq!(order, Vec::<String>::new());
        // Each once: four folders, six files and the top; lost+found is not looked at.
        assert_eq!(others, 4 + 6 + 1, "{report:?}");
    }
}

#[test]
fn a_cut_walk_of_a_card_is_finished_by_the_next() {
    let fixture = old_card();
    let mut first = true;
    let (report, _, order) = card_with(&fixture, mine(&fixture), |_| {
        if std::mem::take(&mut first) {
            return Ok(());
        }
        Err(io::Error::from_raw_os_error(libc::EIO))
    });
    assert_eq!((report.state, order.len()), (State::Incomplete, 1));
    assert!(!has(&order, CARD) && !has(&order, &format!("{CARD}/Album")));
    let (report, _, order) = card_with(&fixture, mine(&fixture), |_| Ok(()));
    assert_eq!((report.state, order.len()), (State::Ready, 6));
}

#[test]
fn a_song_with_a_name_outside_the_card_is_named_and_left() {
    let fixture = old_card();
    let song = fixture.path(&format!("{CARD}/Album/song"));
    fs::hard_link(song, fixture.path("/data-link")).unwrap();
    let (report, _, order) = card_with(&fixture, mine(&fixture), |_| Ok(()));
    let song = format!("{CARD}/Album/song");
    assert_eq!(reason(&report, &song), "other_names");
    assert!(!has(&order, &song) && has(&order, CARD));
}

#[test]
fn what_a_card_was_given_is_told_with_its_own_paths() {
    let fixture = old_card();
    symlink("elsewhere", fixture.path(&format!("{CARD}/link"))).unwrap();
    let given = card(&fixture.root, CARD);
    assert_eq!(given.state, State::Ready, "{given:?}");
    let left: Vec<_> = given.left.iter().map(|l| (&*l.path, &*l.reason)).collect();
    assert_eq!(left, [("/media/sd/link", "link")]);
    let song = fs::metadata(fixture.path(&format!("{CARD}/Album/song"))).unwrap();
    if mine(&fixture) == (0, 0) {
        assert_eq!((given.given, given.others), (6, 0));
        assert_eq!((song.uid(), song.gid()), (PLAYER, PLAYER));
        assert_eq!(
            (song.mode() & 0o7777, card(&fixture.root, CARD).given),
            (0o600, 0)
        );
    } else {
        eprintln!("not root: nothing on this card is root's");
        assert_eq!((given.given, given.others), (0, 12));
        assert_eq!(song.uid(), mine(&fixture).0);
    }
}
