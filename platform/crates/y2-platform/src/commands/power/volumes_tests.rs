//! `volumes-release`: who is found, who never, and that the power-off waits for nothing.
use super::*;
use crate::testing::Fixture;
use std::{
    fs::File,
    os::unix::fs::symlink,
    process::{Child, Command},
};

/// The device of a fixture's files, as a mount table names it.
fn device(fixture: &Fixture) -> Device {
    fixture.put("/data/x", "");
    let dev = fs::metadata(fixture.path("/data/x")).unwrap().dev() as libc::dev_t;
    (libc::major(dev) as u32, libc::minor(dev) as u32)
}

/// Processes as files: `link` puts an open file, a link in a fixture counts as opened for writing.
fn process(fixture: &Fixture, pid: i32, parent: i32, name: &str) {
    fixture.put(
        &format!("/proc/{pid}/stat"),
        &format!("{pid} ({name}) S {parent} 1 1 0"),
    );
    fixture.put(&format!("/proc/{pid}/comm"), &format!("{name}\n"));
    fs::create_dir_all(fixture.path(&format!("/proc/{pid}/fd"))).unwrap();
}

fn open(fixture: &Fixture, pid: i32, number: i32, file: &Path) {
    symlink(file, fixture.path(&format!("/proc/{pid}/fd/{number}"))).unwrap();
}

fn search(fixture: &Fixture, me: i32) -> Search<'_> {
    Search {
        root: &fixture.root,
        devices: vec![device(fixture)],
        watchdogs: watchdogs(&fixture.root),
        family: family(&fixture.root, me).unwrap(),
    }
}

fn pids(found: Vec<Holder>) -> Vec<i32> {
    let mut pids: Vec<i32> = found.iter().map(|h| h.pid).collect();
    pids.sort();
    pids
}

/// A real process of its own; ended with the test.
struct Running(Child);

impl Running {
    fn shell(script: &str) -> Self {
        Self::start(Command::new("sh").args(["-c", &format!("{script}; echo; exec sleep 30")]))
    }

    /// Ready when it has said a line.
    fn start(command: &mut Command) -> Self {
        // Not this program's own stderr: it may be a file on the volume under test.
        command.stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = command.spawn().unwrap();
        let mut said = [0; 512];
        let mut out = child.stdout.take().unwrap();
        while out.read(&mut said).unwrap() > 0 && !said.contains(&b'\n') {}
        Self(child)
    }

    fn pid(&self) -> i32 {
        self.0.id() as i32
    }

    fn holds(&self, device: Device) -> bool {
        holds(Path::new(&format!("/proc/{}", self.pid())), &[device], &[])
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn only_volumes_mounted_for_writing_count() {
    let fixture = Fixture::new();
    fixture.put(
        "/proc/self/mountinfo",
        "30 22 179:9 / /data rw - ext4 /dev/a rw\n\
         31 22 179:33 / /media/sd ro - exfat /dev/b ro\n\
         32 22 0:20 / /run rw - tmpfs tmpfs rw\n\
         33 22 179:9 /system/bt /var/lib/bluetooth rw - ext4 /dev/a rw\n",
    );
    assert_eq!(devices(&fixture.root), [(179, 9)]);
    fixture.put("/proc/self/mountinfo", "");
    assert_eq!(devices(&fixture.root), []);
}

#[test]
fn this_process_its_parents_and_init_are_never_ended() {
    let fixture = Fixture::new();
    let kept = fixture.path("/data/kept");
    fixture.put("/data/kept", "");
    // init, rcK, its shell for the script (a name with brackets), the command, its second process.
    for (pid, parent, name) in [
        (1, 0, "init"),
        (50, 1, "rcK"),
        (60, 50, "S00 (y2) runtime"),
        (70, 60, "y2-platform"),
        (71, 70, "y2-platform"),
        (80, 1, "stubborn"),
        // Another child of rcK, left behind by a script: no parent of this one.
        (81, 50, "left-behind"),
    ] {
        process(&fixture, pid, parent, name);
        open(&fixture, pid, 3, &kept);
    }
    assert_eq!(pids(search(&fixture, 71).all()), [80, 81]);
}

#[test]
fn a_family_that_does_not_read_ends_nobody() {
    let fixture = Fixture::new();
    process(&fixture, 71, 70, "y2-platform");
    assert_eq!(family(&fixture.root, 71), None);
}

#[test]
fn the_feeder_of_the_watchdog_is_never_ended() {
    let fixture = Fixture::new();
    let device = device(&fixture);
    fixture.put("/data/kept", "");
    fs::create_dir_all(fixture.path("/dev")).unwrap();
    symlink("/dev/null", fixture.path("/dev/watchdog")).unwrap();
    process(&fixture, 1, 0, "init");
    process(&fixture, 90, 1, "feeder");
    // The file first and the watchdog first: the order of the descriptors does not matter.
    open(&fixture, 90, 3, &fixture.path("/data/kept"));
    open(&fixture, 90, 4, Path::new("/dev/null"));
    assert_eq!(search(&fixture, 1).all(), []);
    // The same process without the watchdog.
    let search = Search {
        watchdogs: vec![],
        ..search(&fixture, 1)
    };
    assert_eq!(search.devices, [device]);
    assert_eq!(pids(search.all()), [90]);
}

#[test]
fn a_mapping_whose_descriptor_is_closed_counts() {
    let fixture = Fixture::new();
    let (major, minor) = device(&fixture);
    process(&fixture, 1, 0, "init");
    let line = |access: &str, end: &str| {
        format!("7f00-7f01 {access} 00000000 {major:02x}:{minor:02x} 12 /data/a b{end}\n")
    };
    for (pid, maps) in [
        (10, line("rw-s", "")),
        (11, line("r--p", " (deleted)")),
        (20, line("r--s", "")),
        (21, line("rw-p", "")),
        (
            22,
            "7f00-7f01 rw-s 00000000 fe:fe 12 /elsewhere\n7f02-7f03 rw-p 0 00:00 0\n".into(),
        ),
    ] {
        process(&fixture, pid, 1, "app");
        fixture.put(&format!("/proc/{pid}/maps"), &maps);
    }
    assert_eq!(pids(search(&fixture, 1).all()), [10, 11]);
}

#[test]
fn a_real_process_counts_by_how_it_opened_the_file() {
    let fixture = Fixture::new();
    let device = device(&fixture);
    let file = fixture.path("/data/f");
    let file = file.display();
    for (script, held) in [
        (format!("exec 4>{file}"), true),
        (format!("exec 4<>{file}"), true),
        (format!("exec 4<{file}"), false),
        // A pipe by name takes no write access to its filesystem.
        (format!("mkfifo {file}.p; exec 4<>{file}.p"), false),
        // Deleted, open only for reading.
        (
            format!("echo >{file}.d; exec 4<{file}.d; rm {file}.d"),
            true,
        ),
        (format!("mkdir {file}.c; cd {file}.c; rmdir {file}.c"), true),
        (format!("mkdir {file}.e; cd {file}.e"), false),
    ] {
        let running = Running::shell(&script);
        assert_eq!(running.holds(device), held, "{script}");
    }
}

/// Not a test of its own: the process of the next one, this same program started again.
#[test]
fn mapped_by_another() {
    let Ok(file) = std::env::var("Y2_TEST_MAPS") else {
        return;
    };
    let access = match std::env::var("Y2_TEST_ACCESS").as_deref() {
        Ok("write") => libc::PROT_READ | libc::PROT_WRITE,
        _ => libc::PROT_READ,
    };
    let opened = File::options()
        .read(true)
        .write(std::env::var("Y2_TEST_ACCESS").as_deref() != Ok("reader"))
        .open(file)
        .unwrap();
    // SAFETY: a new mapping of an open file that nobody reads or writes.
    let at = unsafe {
        libc::mmap(
            std::ptr::null_mut(),
            4096,
            access,
            libc::MAP_SHARED,
            opened.as_raw_fd(),
            0,
        )
    };
    assert_ne!(at, libc::MAP_FAILED);
    drop(opened);
    eprintln!("mapped");
    sleep(Duration::from_secs(30));
}

#[test]
fn a_real_mapping_counts_by_how_the_file_was_opened() {
    let fixture = Fixture::new();
    let device = device(&fixture);
    fixture.put("/data/m", &"x".repeat(4096));
    // `read`: opened for writing, mapped only for reading; the kernel counts the opening.
    for (access, held) in [("write", true), ("read", true), ("reader", false)] {
        let mut child = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--nocapture"])
            .arg("commands::power::volumes::volumes_tests::mapped_by_another")
            .env("Y2_TEST_MAPS", fixture.path("/data/m"))
            .env("Y2_TEST_ACCESS", access)
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut said = [0; 6];
        let mut out = child.stderr.take().unwrap();
        out.read_exact(&mut said).unwrap();
        let running = Running(child);
        assert_eq!(&said, b"mapped");
        assert_eq!(running.holds(device), held, "{access}");
    }
}

/// `end` over these processes only, on the real /proc; what it said and how long it took.
fn ended(device: Device, running: &[&Running]) -> (Vec<(Note, i32)>, Duration) {
    let real = Root::new("/");
    let search = Search {
        root: &real,
        devices: vec![device],
        watchdogs: vec![],
        family: BTreeSet::from([1]),
    };
    let find = || {
        let mut all = search.all();
        all.retain(|h| running.iter().any(|r| r.pid() == h.pid));
        all
    };
    let mut notes = Vec::new();
    let start = Instant::now();
    end(
        &find,
        &|pid| search.has(pid),
        &mut |note, who| notes.push((note, who.pid)),
        Duration::from_millis(300),
        Duration::from_millis(5000),
    );
    (notes, start.elapsed())
}

#[test]
fn sigterm_first_and_sigkill_for_who_ignores_it() {
    let fixture = Fixture::new();
    let device = device(&fixture);
    let file = fixture.path("/data/f");
    let file = file.display();
    let polite = Running::shell(&format!("exec 4>{file}.1"));
    let (notes, took) = ended(device, &[&polite]);
    assert_eq!(
        notes,
        [(Note::Asked, polite.pid()), (Note::Ended, polite.pid())]
    );
    assert!(took < Duration::from_millis(300), "{took:?}");

    let stubborn = Running::shell(&format!("trap '' TERM; exec 4>{file}.2"));
    let (notes, took) = ended(device, &[&stubborn]);
    let pid = stubborn.pid();
    assert_eq!(
        notes,
        [(Note::Asked, pid), (Note::Asked, pid), (Note::Ended, pid)]
    );
    assert!(took >= Duration::from_millis(300), "{took:?}");

    let reader = Running::shell(&format!("exec 4<{file}.2"));
    assert_eq!(ended(device, &[&reader]).0, []);
}

#[test]
fn who_closes_its_file_and_lives_on_is_left_alone() {
    let fixture = Fixture::new();
    let device = device(&fixture);
    let file = fixture.path("/data/f");
    let careful = Running::start(Command::new("sh").args([
        "-c",
        &format!(
            "exec 4>{}; trap 'exec 4>&-' TERM; echo; while :; do sleep 0.05; done",
            file.display()
        ),
    ]));
    let pid = careful.pid();
    let (notes, _) = ended(device, &[&careful]);
    assert_eq!(notes, [(Note::Asked, pid), (Note::LetGo, pid)]);
}

#[test]
fn a_search_that_hangs_does_not_keep_the_power_off() {
    let start = Instant::now();
    let said = listen(
        Command::new("sh").args([
            "-c",
            "trap '' TERM; echo 'Asked 7 app'; while :; do sleep 9; done",
        ]),
        Duration::from_millis(300),
    );
    let took = start.elapsed();
    assert!(
        (Duration::from_millis(300)..Duration::from_millis(900)).contains(&took),
        "{took:?}"
    );
    assert_eq!(line(&said), "volumes-release: still busy: app (7)");
    // One that ends by itself is not waited for until the limit; one that does not start, not at all.
    let start = Instant::now();
    let mut quick = Command::new("true");
    assert_eq!(listen(&mut quick, Duration::from_secs(9)), "");
    assert_eq!(
        listen(&mut Command::new("/missing"), Duration::from_secs(9)),
        ""
    );
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_limits_stay_below_one_second() {
    assert!(GRACE < LIMIT && LIMIT < Duration::from_secs(1));
}

#[test]
fn one_line_names_whom_it_ended_without_a_path() {
    let notes = "Asked 5 sh\nAsked 6 app\nAsked 7 quiet\nEnded 5 sh\nLetGo 7 quiet\nAsked 6 app\n";
    assert_eq!(
        line(notes),
        "volumes-release: ended sh (5); still busy: app (6)"
    );
    assert_eq!(line(""), "");
    let fixture = Fixture::new();
    fixture.put("/proc/9/comm", "/data/a b\n");
    assert_eq!(name(&fixture.path("/proc/9")), "?data?a?b");
}
