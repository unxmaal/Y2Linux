//! `media own` on the fixture card: the owner gives an old ext4 card's songs to the player.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::away::AWAY;
use super::super::own::{own_with, PLACE};
use super::*;
use crate::commands::storage::owner::{Given, State};
use y2p_core::clock::Clock;

/// How the command waits: `during` runs once in the middle of it.
pub(super) struct Waiting {
    clock: Arc<Manual>,
    during: Mutex<Option<Box<dyn FnOnce() + Send>>>,
    waited: Mutex<Duration>,
}

impl Waiting {
    pub(super) fn of(card: &Card, during: impl FnOnce() + Send + 'static) -> Arc<Waiting> {
        Arc::new(Waiting {
            clock: Arc::clone(&card.clock),
            during: Mutex::new(Some(Box::new(during))),
            waited: Mutex::default(),
        })
    }

    pub(super) fn waited(&self) -> Duration {
        *self.waited.lock().unwrap()
    }
}

impl Clock for Waiting {
    fn monotonic_ns(&self) -> u64 {
        self.clock.monotonic_ns()
    }

    fn boottime_ns(&self) -> u64 {
        self.clock.boottime_ns()
    }

    fn sleep(&self, duration: Duration) {
        *self.waited.lock().unwrap() += duration;
        self.clock.sleep(duration);
        let during = self.during.lock().unwrap().take();
        if let Some(during) = during {
            during();
        }
    }
}

/// Every command to and from the place of the work writes its own mount line, as the kernel does.
fn mounting(card: &Card) {
    let mountinfo = card.path("/proc/self/mountinfo");
    let mut lines: Vec<(String, String)> = Vec::new();
    card.special(move |argv, _| {
        match argv {
            ["umount", place] => lines.retain(|(at, _)| at != place),
            ["mount", .., "-o", options, device, place] => {
                let access = options.split(',').next().unwrap();
                let line = format!("51 1 179:9 / {place} {access} - ext4 {device} {access}\n");
                lines.push((place.to_string(), line));
            }
            _ => return None,
        }
        let text: String = lines.iter().map(|(_, line)| line.as_str()).collect();
        fs::write(&mountinfo, text).unwrap();
        Some(done(""))
    });
}

/// An ext4 card in the player, as reconcile mounted it.
fn old_card() -> Card {
    let card = Card::new("ext4");
    mounting(&card);
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    card.clear();
    card
}

struct Run {
    result: thread::Result<Value>,
    waited: Duration,
    told: Vec<String>,
}

/// `own` with a walk that gives `given`; the wait runs `during`.
fn own_during(card: &Card, given: usize, during: impl FnOnce() + Send + 'static) -> Run {
    let clock = Waiting::of(card, during);
    let root = card.root().clone().with_clock(clock.clone());
    let mut told = Vec::new();
    let mut walk = |root: &Root| {
        assert_eq!(y2p_core::mounts::mounts_at(root, PLACE).len(), 1);
        assert!(y2p_core::mounts::mounts_at(root, "/media/sd").is_empty());
        Given {
            state: State::Ready,
            given,
            others: 2,
            left: Vec::new(),
        }
    };
    let mut tell = |line: &str| told.push(line.to_owned());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        json!(own_with(&root, &mut walk, &mut tell).unwrap())
    }));
    let waited = clock.waited();
    Run {
        result,
        waited,
        told,
    }
}

fn own_card(card: &Card) -> Value {
    own_during(card, 3, || ()).result.unwrap()
}

pub(super) fn place(card: &Card, path: &str) -> usize {
    y2p_core::mounts::mounts_at(card.root(), path).len()
}

/// Whether the service would run `media reconcile` now.
pub(super) fn wanted(root: &Root) -> bool {
    !settled(&lifecycle(root), &inventory(root))
}

#[test]
fn an_old_card_is_walked_at_a_place_of_its_own_and_comes_back() {
    let card = old_card();
    let result = own_card(&card);
    assert_eq!(pair(&result, "state", "action"), json!(["Ready", "own"]));
    assert_eq!(result["read_only"], "protected");
    assert_eq!(
        result["owner"],
        json!({"state": "Ready", "given": 3, "others": 2, "left": []})
    );
    let calls: Vec<_> = card
        .argvs()
        .into_iter()
        .filter(|a| a[0] != "blkid")
        .collect();
    let device = "/dev/mmcblk1p1";
    let options = |access| format!("{access},nosuid,nodev,noexec,noatime");
    let expected: [&[&str]; 6] = [
        &["umount", "/media/sd"],
        &["e2fsck", "-n", device],
        &["mount", "-t", "ext4", "-o", &options("rw"), device, PLACE],
        &["umount", PLACE],
        &["e2fsck", "-n", device],
        &[
            "mount",
            "-t",
            "ext4",
            "-o",
            &options("ro"),
            device,
            "/media/sd",
        ],
    ];
    assert_eq!(calls, expected);
    assert_eq!((place(&card, PLACE), place(&card, "/media/sd")), (0, 1));
    assert_eq!(card.fixture.mode(PLACE) & 0o7777, 0o700);
    assert!(
        !wanted(card.root()),
        "nothing is left to do for the service"
    );
}

#[test]
fn the_card_stays_away_only_after_a_change() {
    let card = old_card();
    let run = own_during(&card, 1, || ());
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert_eq!(run.waited, AWAY);
    assert!(AWAY > Duration::from_secs(10));
    assert_eq!(run.told.len(), 1);
    assert!(run.told[0].contains("12 s"), "{:?}", run.told);
    let run = own_during(&card, 0, || ());
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert_eq!((run.waited, run.told.len()), (Duration::ZERO, 0));
}

#[test]
fn the_time_away_counts_from_the_unmount() {
    let card = old_card();
    let clock = Arc::clone(&card.clock);
    let mut walk = |_: &Root| {
        clock.sleep(Duration::from_secs(60));
        Given {
            state: State::Ready,
            given: 1,
            others: 0,
            left: Vec::new(),
        }
    };
    let mut told = 0;
    own_with(card.root(), &mut walk, &mut |_| told += 1).unwrap();
    assert_eq!((told, place(&card, "/media/sd")), (0, 1));
}

#[test]
fn a_card_that_was_not_in_the_player_is_not_waited_for() {
    let card = old_card();
    assert_eq!(card.operation("unmount")["state"], "Unavailable");
    let run = own_during(&card, 1, || ());
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert_eq!((run.waited, place(&card, "/media/sd")), (Duration::ZERO, 1));
}

#[test]
fn the_service_does_not_mount_the_card_before_the_command_does() {
    let card = old_card();
    let root = card.root().clone();
    let seen = Arc::new(AtomicBool::new(false));
    let saw = Arc::clone(&seen);
    let run = own_during(&card, 1, move || {
        // It wants to, so that a killed command leaves no card behind, and it cannot.
        assert!(wanted(&root));
        assert!(reconcile(&root).is_err());
        assert!(y2p_core::mounts::mounts_at(&root, "/media/sd").is_empty());
        saw.store(true, Ordering::SeqCst);
    });
    assert_eq!(run.result.unwrap()["state"], "Ready");
    assert!(seen.load(Ordering::SeqCst), "no wait");
    assert!(!wanted(card.root()));
}

#[test]
fn a_card_comes_back_by_itself_when_the_command_is_killed_while_it_waits() {
    let card = old_card();
    let run = own_during(&card, 1, || panic!("killed"));
    assert!(run.result.is_err());
    assert_eq!((place(&card, PLACE), place(&card, "/media/sd")), (0, 0));
    assert!(wanted(card.root()));
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    assert_eq!(place(&card, "/media/sd"), 1);
    assert!(!wanted(card.root()));
}

#[test]
fn a_card_comes_back_by_itself_when_the_command_is_killed_at_work() {
    let card = old_card();
    let killed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        own_with(card.root(), &mut |_| panic!("killed"), &mut |_| ())
    }));
    assert!(killed.is_err());
    assert_eq!((place(&card, PLACE), place(&card, "/media/sd")), (1, 0));
    assert!(wanted(card.root()));
    card.clear();
    assert_eq!(reconcile(card.root()).unwrap().state.unwrap(), "Ready");
    // The kernel mounts it read-only only once nobody has it writable.
    assert!(card.called(&["umount", PLACE]));
    assert!(card.index("umount") < card.index("mount"));
    assert_eq!((place(&card, PLACE), place(&card, "/media/sd")), (0, 1));
}

#[test]
fn a_place_that_stays_busy_brings_no_second_mount() {
    let card = old_card();
    let mountinfo = card.path("/proc/self/mountinfo");
    let line = format!("51 1 179:9 / {PLACE} rw - ext4 /dev/mmcblk1p1 rw\n");
    card.special(move |argv, _| match argv {
        ["umount", at] if *at == PLACE => Some(command_failed(None)),
        ["umount", _] => {
            fs::write(&mountinfo, "").unwrap();
            Some(done(""))
        }
        ["mount", ..] => {
            fs::write(&mountinfo, &line).unwrap();
            Some(done(""))
        }
        _ => None,
    });
    assert_eq!(own_card(&card)["state"], "Failed");
    let mounts = card.names().iter().filter(|name| *name == "mount").count();
    assert_eq!((mounts, place(&card, PLACE)), (1, 1));
    assert!(wanted(card.root()), "the service tries again");
}

#[test]
fn a_fat_card_needs_nothing_and_stays_as_it_is() {
    for filesystem in ["vfat", "exfat"] {
        let card = Card::new(filesystem);
        card.fake().changes = true;
        reconcile(card.root()).unwrap();
        card.clear();
        let result = own_card(&card);
        assert_eq!(
            pair(&result, "state", "reason"),
            json!(["Ready", "filesystem_has_no_owners"])
        );
        assert_eq!(result["owner"], Value::Null);
        assert_eq!(card.names(), ["blkid"], "only looked at");
        assert_eq!(place(&card, "/media/sd"), 1);
    }
}

#[test]
fn a_card_in_use_is_left_where_it_is() {
    let card = old_card();
    card.special(|argv, _| (argv[0] == "umount").then(|| command_failed(None)));
    let result = own_card(&card);
    assert_eq!(result["state"], "Failed");
    assert_eq!(result["owner"], Value::Null);
    assert!(!card.names().iter().any(|name| name == "mount"));
    assert_eq!(place(&card, "/media/sd"), 1);
    assert!(!wanted(card.root()));
}

#[test]
fn a_damaged_card_is_repaired_first() {
    let card = old_card();
    card.special(|argv, _| (argv[0] == "e2fsck").then(|| command_failed(None)));
    card.fake().changes = true;
    let result = own_card(&card);
    assert_eq!(
        pair(&result, "state", "reason"),
        json!(["Failed", "filesystem_check_failed"])
    );
    assert_eq!(result["owner"], Value::Null);
    assert!(!card.names().iter().any(|name| name == "mount"));
}

#[test]
fn without_a_card_and_on_the_computer_nothing_happens() {
    let card = old_card();
    lend::begin(card.root(), "/dev/mmcblk1p1".into()).unwrap();
    assert_eq!(own_card(&card)["reason"], "sd_on_computer");
    assert!(card.calls().is_empty());
    let card = Card::new("ext4");
    fs::remove_file(card.path("/sys/class/block/mmcblk1p1")).unwrap();
    assert_eq!(own_card(&card)["state"], "Unavailable");
    assert!(card.calls().is_empty());
}

#[test]
fn a_formatted_card_is_the_players_from_the_start() {
    let card = Card::change();
    card.change_card("format", Some(CID));
    let mkfs = card.argvs().into_iter().find(|a| a[0] == "mkfs.ext4");
    let mut mkfs = mkfs.unwrap();
    // The same command on a real image: its top is the player's, lost+found stays root's.
    let image = card.path("/image");
    File::create(&image).unwrap().set_len(16 << 20).unwrap();
    *mkfs.last_mut().unwrap() = image.to_str().unwrap().to_owned();
    let run = |argv: &[String]| {
        let output = std::process::Command::new(&argv[0])
            .args(&argv[1..])
            .output();
        output.map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
    };
    assert!(
        mkfs.iter().any(|a| a.contains("root_owner=991:991")),
        "{mkfs:?}"
    );
    if run(&mkfs).is_err() {
        eprintln!("no mkfs.ext4 here: no real image");
        return;
    }
    for (name, owner) in [("/", "991"), ("/lost+found", "0")] {
        let argv = [
            "debugfs",
            "-R",
            &format!("stat {name}"),
            image.to_str().unwrap(),
        ];
        let told = run(&argv.map(str::to_owned)).unwrap();
        let words: Vec<_> = told.split_whitespace().collect();
        let value = |key: &str| words[words.iter().position(|w| *w == key).unwrap() + 1];
        assert_eq!((value("User:"), value("Group:")), (owner, owner), "{name}");
    }
}
