//! A daemon that was killed, and what the next one does with the player it left.
use super::player_tests::{own, prepared, shows, PLAYS};
use super::*;
use crate::commands::session::{
    front::{living, running},
    player::{drawn, dying, runs},
};
use std::process::{Child, Command};
use y2p_contract::programs::Front;

const DAEMON: &str = "commands::session::daemon::daemon_tests::adopt_tests::the_daemon";
const READY: &str = "/run/y2/application-ready.json";

/// The daemon as a process of its own, so that it can be killed.
#[test]
#[ignore = "a part of the tests below"]
fn the_daemon() {
    let Some(base) = std::env::var_os("Y2_TEST_ROOT") else {
        return;
    };
    let scale = std::env::var("Y2_TEST_SCALE").unwrap().parse().unwrap();
    let (stop, _notify) = sys::pipe(libc::O_NONBLOCK).unwrap();
    let root = Root::fixture(std::path::Path::new(&base));
    let _ = Session::new(&root, stop, scale).unwrap().run();
}

fn daemon(player: &Player) -> Child {
    Command::new(std::env::current_exe().unwrap())
        .args([DAEMON, "--exact", "--ignored"])
        .env("Y2_TEST_ROOT", player.fixture.path("/"))
        .env("Y2_TEST_SCALE", player.scale.to_string())
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap()
}

fn kill(mut child: Child) {
    child.kill().unwrap();
    child.wait().unwrap();
}

fn record(player: &Player) -> Front {
    y2p_core::front::record(&player.fixture.root).expect("the record is never missing")
}

fn is_player(player: &Player, pid: i64) -> bool {
    runs(&player.fixture.root, pid, "/usr/bin/player")
}

/// Started by a daemon that was killed while it plays.
fn left_playing(player: &Player) -> Front {
    let first = daemon(player);
    player.wait("the player", |p| {
        y2p_core::front::record(&p.fixture.root).is_some_and(|r| is_player(p, r.program.pid))
    });
    kill(first);
    record(player)
}

fn draws(player: &Player, who: ProcessIdentity) {
    let ready = json!({"schema": 1, "boot_id": null, "pid": who.pid,
        "start_ticks": who.start_ticks, "first_frame": true, "monotonic_s": 1.0});
    player.fixture.put_json(READY, &ready);
}

fn adopted(player: &Player, old: &Front) {
    player.wait("the new daemon has it", |p| {
        record(p).session != old.session
    });
    assert_eq!(record(player).program, old.program);
}

fn by_hand(player: &Player) -> Child {
    Command::new(player.fixture.path("/usr/bin/player"))
        .arg("60")
        .spawn()
        .unwrap()
}

#[test]
fn a_player_goes_on_when_the_daemon_is_killed() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    let old = left_playing(&player);
    draws(&player, old.program);
    let light = "/sys/class/backlight/y2-backlight/bl_power";
    player.fixture.put(light, "7\n");
    let mark = "/run/y2/hardware/mark";
    player.fixture.put(mark, "");
    // An update replaced its file meanwhile.
    let path = player.fixture.path("/usr/bin/player");
    fs::copy(&path, path.with_extension("new")).unwrap();
    fs::rename(path.with_extension("new"), &path).unwrap();
    player.start(stop);
    adopted(&player, &old);
    // Longer than the limit of a player that has not drawn.
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(
        player.log(),
        ["ready files", "ready copies", "player-start"]
    );
    assert_eq!(
        (record(&player).program, record(&player).client),
        (old.program, old.program)
    );
    assert_eq!(player.fixture.read(light), "7\n");
    assert!(player.fixture.exists(mark), "its links were made again");
    // It is this daemon's now: a stop ends it.
    player.stop().unwrap();
    assert!(!is_player(&player, old.program.pid));
}

#[test]
fn a_player_without_a_record_is_adopted_after_the_wait() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    let mut left = by_hand(&player);
    let who = living(left.id().into()).unwrap();
    draws(&player, who);
    player.start(stop);
    player.wait("the record", |p| p.fixture.exists("/run/y2/front.json"));
    assert_eq!((record(&player).program, player.log().len()), (who, 0));
    player.stop().unwrap();
    left.wait().unwrap();
}

#[test]
fn a_process_on_its_way_to_be_the_player_is_waited_for() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    player.scale = 0.1;
    let program = player.fixture.path("/usr/bin/player");
    // The shell stands for `y2-platform`, its script for the word after it.
    let shell = player.fixture.path("/usr/sbin/y2-platform");
    fs::remove_file(&shell).unwrap();
    fs::copy("/bin/sh", &shell).unwrap();
    let script = format!("sleep 0.4\nexec {} 60\n", program.display());
    player.fixture.put("/player-start", &script);
    let mut left = Command::new(&shell)
        .arg("player-start")
        .current_dir(player.fixture.path("/"))
        .spawn()
        .unwrap();
    let who = living(left.id().into()).unwrap();
    player.start(stop);
    player.wait("the record", |p| p.fixture.exists("/run/y2/front.json"));
    assert_eq!((record(&player).program, player.log().len()), (who, 0));
    player.stop().unwrap();
    left.wait().unwrap();
}

#[test]
fn a_daemon_killed_during_the_repair_is_followed_by_one_player() {
    let (mut player, stop) = own(PLAYS, "while [ ! -e LOG.go ]; do sleep 0.02; done; exit 3");
    let first = daemon(&player);
    player.wait("the repair", |p| p.count("ready files") == 1);
    kill(first);
    prepared(&player, "exit 0");
    player.start(stop);
    player.wait("the player", |p| p.count("player-start") == 1);
    player.fixture.put("/log.go", "");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        (player.count("ready files"), player.count("player-start")),
        (2, 1)
    );
}

#[test]
fn a_stale_record_gets_no_other_process_signalled() {
    let mut foreign = Command::new("/bin/sleep").arg("60").spawn().unwrap();
    let who = living(foreign.id().into()).unwrap();
    // The pid in use again, and a process with another program.
    for ticks in [who.start_ticks - 1, who.start_ticks] {
        let (mut player, stop) = own(PLAYS, "exit 0");
        let old = json!({"pid": who.pid, "start_ticks": ticks});
        let record_of_old = json!({"schema": 1, "id": "player", "role": "home",
            "exec": "/usr/bin/player", "program": old, "client": old,
            "session": {"pid": 1, "start_ticks": 1}, "control": "/run/player.sock"});
        player
            .fixture
            .put_json("/run/y2/front.json", &record_of_old);
        assert_eq!(running(&player.fixture.root), ticks == who.start_ticks);
        player.start(stop);
        player.wait("a new player", |p| p.count("player-start") == 1);
        player.wait("its record", |p| {
            y2p_core::front::record(&p.fixture.root).is_some_and(|r| r.program.pid != who.pid)
        });
        player.stop().unwrap();
        assert!(foreign.try_wait().unwrap().is_none(), "it was signalled");
    }
    foreign.kill().unwrap();
    foreign.wait().unwrap();
}

#[test]
fn the_end_of_an_adopted_player_counts_as_one_of_five() {
    let (mut player, stop) = own("[ ! -e LOG.die ] || exit 3\nexec PLAYER 60", "exit 0");
    let log = player.log_path();
    let text = player
        .fixture
        .read("/usr/sbin/y2-platform")
        .replace("LOG", &log);
    player
        .fixture
        .put_mode("/usr/sbin/y2-platform", &text, 0o755);
    let old = left_playing(&player);
    player.fixture.put("/log.die", "");
    draws(&player, old.program);
    player.start(stop);
    adopted(&player, &old);
    sys::kill(old.program.pid as libc::pid_t, libc::SIGKILL).unwrap();
    shows(&player, "exit 3");
    // One start by the dead daemon and four by this one, without another repair.
    assert_eq!(
        (player.count("player-start"), player.count("ready files")),
        (5, 1)
    );
}

#[test]
fn an_adopted_player_that_never_draws_is_started_again() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    let old = left_playing(&player);
    // The record of the one before it.
    let before = ProcessIdentity {
        pid: old.program.pid,
        start_ticks: old.program.start_ticks - 1,
    };
    draws(&player, before);
    assert!(!drawn(&player.fixture.root, old.program));
    let began = Instant::now();
    player.start(stop);
    player.wait("a new start", |p| p.count("player-start") == 2);
    assert!(began.elapsed() < Duration::from_secs(3));
    assert!(!is_player(&player, old.program.pid));
    // The new one is this daemon's own: it may take its time.
    player.wait("the new record", |p| record(p).program != old.program);
    let new = record(&player).program;
    std::thread::sleep(Duration::from_millis(900));
    assert_eq!(
        (record(&player).program, player.count("player-start")),
        (new, 2)
    );
}

#[test]
fn a_player_that_draws_within_its_limit_stays() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    // The limit is then 3 s: time for the lines up to `draws`.
    player.scale = 0.1;
    let old = left_playing(&player);
    player.start(stop);
    adopted(&player, &old);
    draws(&player, old.program);
    std::thread::sleep(Duration::from_millis(3300));
    assert_eq!(
        (record(&player).program, player.count("player-start")),
        (old.program, 1)
    );
}

#[test]
fn a_second_daemon_refuses_and_leaves_the_first_alone() {
    let (player, _stop) = own(PLAYS, "exit 0");
    let _first = y2p_core::lock::try_exclusive(&player.fixture.path("/run/y2/session.lock"))
        .unwrap()
        .unwrap();
    player.fixture.put("/run/y2/front.json", "the first one's");
    let refused = serve(&player.fixture.root).err().unwrap();
    assert_eq!(refused.message(), Failure::busy().message());
    assert_eq!(player.fixture.read("/run/y2/front.json"), "the first one's");
    assert_eq!(player.log(), Vec::<String>::new());
}

#[test]
fn a_process_with_a_kill_ahead_is_dying() {
    let status = |own: &str, all: &str| format!("Name:\tx\nSigPnd:\t{own}\nShdPnd:\t{all}\n");
    let (none, term, kill) = ("0000000000000000", "0000000000004000", "0000000000000100");
    assert!(!dying(&status(none, none)) && !dying(&status(term, term)) && !dying(""));
    assert!(dying(&status(kill, none)) && dying(&status(none, kill)));
}
