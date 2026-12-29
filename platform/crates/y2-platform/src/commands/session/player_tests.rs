//! The player as a user of its own: prepared before the start, and the words when it does not run.
use super::*;
use crate::commands::session::{
    catalog,
    player::{explain, runs, startup_log, Why},
};
use std::os::unix::{
    fs::{symlink, PermissionsExt},
    process::ExitStatusExt,
};

const SCREEN: &str = "/run/y2/recovery-screen";
const LOG: &str = "/data/logs/player/startup-last.jsonl";
const LIGHT: &str = "/sys/class/backlight/y2-backlight/bl_power";
const CARD: &str = "/sys/block/mmcblk1";

/// A player whose home has a user of its own. `start` is what `player-start` does after its line in
/// the log, `ready` what the preparation does.
pub(super) fn own(start: &str, ready: &str) -> (Player, OwnedFd) {
    let (mut player, stop) = Player::new();
    player.scale = 0.02;
    fs::copy(
        "/bin/sleep",
        player.fixture.mkdir("/usr/bin").path("/usr/bin/player"),
    )
    .unwrap();
    let manifest = json!({"schema": 1, "id": "player", "name": "Player", "version": "1", "api": 1,
        "role": "home", "exec": "/usr/bin/player", "default": true, "power": "program",
        "control": "/run/player.sock", "splash_handoff": true, "user": "player",
        "logs": "/data/logs/player"});
    player
        .fixture
        .put_json("/usr/share/y2linux/programs/player.json", &manifest)
        .mkdir("/data/logs");
    let log = player.log_path();
    let program = player.fixture.path("/usr/bin/player");
    player.script(
        "/usr/sbin/y2-platform",
        &format!(
            "echo \"$*\" >> {log}\n{}",
            start.replace("PLAYER", &program.to_string_lossy())
        ),
    );
    prepared(&player, ready);
    text_screen(
        &player,
        "trap 'echo text-end >> LOG; exit 0' TERM\nwhile :; do sleep 0.02; done",
    );
    (player, stop)
}

pub(super) const PLAYS: &str = "exec PLAYER 60";

pub(super) fn prepared(player: &Player, ready: &str) {
    let log = player.log_path();
    let ready = ready.replace("LOG", &log);
    player.script(
        "/usr/libexec/y2/player-ready",
        &format!("echo \"ready $1\" >> {log}\n[ \"$1\" = files ] || exit 0\n{ready}"),
    );
}

fn text_screen(player: &Player, body: &str) {
    let log = player.log_path();
    player.script(
        "/usr/libexec/y2-recovery-ui",
        &format!("echo text >> {log}\n{}", body.replace("LOG", &log)),
    );
}

/// `report save` works onto `storage` only; every command is written down.
fn storages(player: &mut Player, storage: &'static str) -> Arc<Mutex<Vec<String>>> {
    let calls = Arc::new(Mutex::new(Vec::new()));
    let seen = calls.clone();
    let runner = Scripted::responding(move |argv, _| {
        seen.lock().unwrap().push(argv.join(" "));
        Ran {
            ok: true,
            reason: None,
            output: Some(format!("{{\"saved\": {}}}", argv.contains(&storage))),
        }
    });
    player.fixture.root = player.fixture.root.clone().with_runner(Arc::new(runner));
    calls
}

pub(super) fn shows(player: &Player, words: &str) {
    player.wait(words, |p| {
        p.fixture.exists(SCREEN) && p.fixture.read(SCREEN).contains(words)
    });
}

fn mode(player: &Player, path: &str) -> u32 {
    fs::metadata(player.fixture.path(path))
        .unwrap()
        .permissions()
        .mode()
        & 0o7777
}

#[test]
fn the_player_starts_after_its_files_were_put_right_and_as_itself() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    player.start(stop);
    // The record comes a moment after the start.
    player.wait("the player", |p| {
        p.count("player-start") == 1 && p.front().is_some()
    });
    assert_eq!(
        player.log(),
        ["ready files", "ready copies", "player-start"]
    );
    let front = y2p_core::front::record(&player.fixture.root).unwrap();
    assert_eq!(front.exec, "/usr/bin/player");
    player.wait("it turns into the player", |p| {
        runs(&p.fixture.root, front.program.pid, "/usr/bin/player")
    });
    assert_eq!(front.program, front.client);
    assert_eq!(
        (mode(&player, LOG), mode(&player, "/data/logs/player")),
        (0o600, 0o700)
    );
    player.stop().unwrap();
    assert!(!sys::alive(front.program.pid));
}

#[test]
fn only_the_first_start_repairs_and_wrong_rights_are_not_tried_again() {
    let (mut player, stop) = own("exit 3", "exit 0");
    storages(&mut player, "internal");
    player.start(stop);
    shows(&player, "exit 3");
    assert_eq!(player.count("player-start"), 5);
    assert_eq!(
        (player.count("ready files"), player.count("ready copies")),
        (1, 5)
    );
    player.stop().unwrap();

    let (mut player, stop) = own("exit 125", "exit 0");
    storages(&mut player, "internal");
    player.start(stop);
    shows(&player, "The app could not start.\n(exit 125)");
    assert_eq!(player.count("player-start"), 1);
    let record = player
        .fixture
        .read("/data/logs/session/supervisor-last.json");
    assert!(record.contains("restart_budget_exhausted"));
    assert!(
        record.replace(' ', "").contains("\"attempts\":1"),
        "{record}"
    );
}

#[test]
fn a_refused_start_says_so_and_a_card_change_repairs_first() {
    let (mut player, stop) = own(PLAYS, "exit 1");
    let calls = storages(&mut player, "internal");
    player.start(stop);
    shows(&player, "Report: Internal Storage");
    assert_eq!(
        player.fixture.read(SCREEN),
        "Couldn't Start (R1)\nSettings not ready.\nNothing was deleted.\n\
         Report: Internal Storage\nConnect to a computer.\n"
    );
    assert_eq!(player.count("player-start"), 0);
    assert!(calls
        .lock()
        .unwrap()
        .contains(&"killall reborn-splash".to_owned()));
    let record = "/data/logs/session/supervisor-last.json";
    assert!(player.fixture.read(record).contains("start_refused"));
    // Refused again, then not.
    player.fixture.mkdir(CARD);
    player.wait("the screen again", |p| p.count("text") == 2);
    prepared(&player, "exit 0");
    fs::remove_dir(player.fixture.path(CARD)).unwrap();
    player.wait("the player", |p| p.count("player-start") == 1);
    assert_eq!(
        (player.count("ready files"), player.count("text-end")),
        (3, 2)
    );
    assert!(!player.fixture.exists(SCREEN));
    assert_eq!(
        player.fixture.read(LIGHT),
        "4\n",
        "until the player lights it"
    );
}

#[test]
fn a_card_that_changes_during_the_repair_counts() {
    let (mut player, stop) = own(PLAYS, "");
    let card = player.fixture.path(CARD).to_string_lossy().into_owned();
    prepared(
        &player,
        &format!("mkdir {card} 2>/dev/null && exit 1\nexit 0"),
    );
    storages(&mut player, "internal");
    player.start(stop);
    player.wait("the player", |p| p.count("player-start") == 1);
    assert_eq!(player.count("ready files"), 2);
}

#[test]
fn a_stop_during_the_repair_ends_it_and_starts_nothing() {
    let (mut player, stop) = own(
        PLAYS,
        "trap 'echo cut >> LOG; exit 3' TERM\nwhile :; do sleep 0.02; done",
    );
    player.scale = 1.0;
    player.start(stop);
    player.wait("the repair", |p| p.count("ready files") == 1);
    std::thread::sleep(Duration::from_millis(50));
    let began = Instant::now();
    player.stop().unwrap();
    assert!(began.elapsed() < Duration::from_secs(1));
    assert_eq!(player.log(), ["ready files", "cut"]);
}

#[test]
fn a_repair_that_hangs_is_refused_and_one_put_off_is_done_again() {
    let (mut player, stop) = own(PLAYS, "trap '' TERM\nwhile :; do sleep 0.02; done");
    storages(&mut player, "internal");
    player.start(stop);
    shows(&player, "Settings not ready.");
    player.stop().unwrap();

    let (mut player, stop) = own(PLAYS, "[ ! -e LOG.once ] || exit 0\n: > LOG.once\nexit 3");
    player.start(stop);
    player.wait("the player", |p| p.count("player-start") == 1);
    assert_eq!(player.count("ready files"), 2);
}

#[test]
fn an_old_player_that_ends_is_waited_for() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    player.scale = 1.0;
    let mut old = std::process::Command::new(player.fixture.path("/usr/bin/player"))
        .arg("60")
        .spawn()
        .unwrap();
    player.start(stop);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(player.log(), Vec::<String>::new());
    old.kill().unwrap();
    old.wait().unwrap();
    player.wait("the player", |p| p.count("player-start") == 1);
}

#[test]
fn a_program_is_known_after_an_update_and_not_by_its_name_alone() {
    let (player, _stop) = own(PLAYS, "exit 0");
    let root = &player.fixture.root;
    let path = player.fixture.path("/usr/bin/player");
    let named = player.fixture.path("/usr/bin/player (deleted)");
    fs::copy(&path, &named).unwrap();
    let run = |path: &std::path::Path| std::process::Command::new(path).arg("60").spawn().unwrap();
    let mut own = run(&path);
    let mut foreign = run(&named);
    let known = |child: &std::process::Child| runs(root, child.id().into(), "/usr/bin/player");
    player.wait("both run", |_| known(&own));
    assert!(!known(&foreign));
    let new = player.fixture.path("/usr/bin/player.new");
    fs::copy(&path, &new).unwrap();
    fs::rename(&new, &path).unwrap();
    assert!(known(&own), "its file was replaced");
    assert!(!known(&foreign));
    assert!(!runs(root, std::process::id().into(), "/usr/bin/player"));
    for child in [&mut own, &mut foreign] {
        child.kill().unwrap();
        child.wait().unwrap();
    }
}

#[test]
fn the_log_goes_through_no_link_and_into_memory_without_data() {
    let (player, _stop) = own(PLAYS, "exit 0");
    let (fixture, root) = (&player.fixture, &player.fixture.root);
    let memory = "/run/y2/player/startup-last.jsonl";
    fixture.put("/elsewhere/startup-last.jsonl", "kept");
    fixture.mkdir("/data/logs/player").put(memory, "old");
    symlink(
        fixture.path("/elsewhere/startup-last.jsonl"),
        fixture.path(LOG),
    )
    .unwrap();
    assert_eq!(
        startup_log(root, "/data/logs/player").1,
        Some(fixture.path(LOG))
    );
    assert!(!fixture.exists(memory), "an old log in memory stays");
    fs::remove_dir_all(fixture.path("/data/logs/player")).unwrap();
    symlink(
        fixture.path("/elsewhere"),
        fixture.path("/data/logs/player"),
    )
    .unwrap();
    assert_eq!(
        startup_log(root, "/data/logs/player").1,
        Some(fixture.path(memory))
    );
    fs::remove_dir_all(fixture.path("/data/logs")).unwrap();
    symlink(fixture.path("/elsewhere"), fixture.path("/data/logs")).unwrap();
    assert_eq!(
        startup_log(root, "/data/logs/player").1,
        Some(fixture.path(memory))
    );
    fs::remove_dir_all(fixture.path("/run/y2/player")).unwrap();
    fixture.put("/run/y2/player", "in the way");
    assert_eq!(startup_log(root, "/data/logs/player").1, None);
    assert_eq!(fixture.read("/elsewhere/startup-last.jsonl"), "kept");
}

#[test]
fn the_screen_names_the_reason() {
    let (player, _stop) = own(PLAYS, "exit 0");
    let said = |raw: i32, log: &str| {
        player.fixture.put("/said", log);
        explain(&Why {
            refused: false,
            attempts: 5,
            status: Some(ExitStatus::from_raw(raw)),
            log: Some(player.fixture.path("/said")),
        })
    };
    let five = "The app stopped 5 times.";
    let fatal = |reason: &str, message: &str| {
        let line = json!({"event": "fatal", "reason": reason, "message": message});
        format!("{{\"event\":\"x\"}}\n{line}\n")
    };
    assert_eq!(said(101 << 8, ""), (five, "(exit 101)".into()));
    assert_eq!(said(9, "no record\n"), (five, "(signal 9)".into()));
    assert_eq!(
        said(1 << 8, &fatal("screen", "no \"display\"")),
        ("No picture after 5 tries.", "(no \"display\")".into())
    );
    assert_eq!(
        said(125 << 8, &fatal("other", "The app has the wrong rights.")),
        (
            "The app could not start.",
            "(The app has the wrong\nrights.)".into()
        )
    );
    let long = "one two three four five six seven eight nine ten eleven twelve thirteen";
    let (_, text) = said(1 << 8, &fatal("other", long));
    assert_eq!(text, "(one two three four five\nsix seven eight nine ten)");
    let unknown = explain(&Why {
        refused: false,
        attempts: 5,
        status: None,
        log: None,
    });
    assert_eq!(unknown, (five, "(how is not known)".into()));
}

#[test]
fn a_text_screen_without_the_display_gives_way_and_one_that_hangs_is_killed() {
    let (mut player, stop) = own("exit 1", "exit 0");
    storages(&mut player, "internal");
    text_screen(&player, "exit 1");
    player.start(stop);
    player.wait("the old screen", |p| p.count("screen --failed") == 1);
    player.stop().unwrap();
    assert_eq!(player.count("screen-end"), 1);

    let (mut player, stop) = own("exit 1", "exit 0");
    storages(&mut player, "internal");
    text_screen(&player, "trap '' TERM\nwhile :; do sleep 0.02; done");
    player.start(stop);
    shows(&player, "exit 1");
    let began = Instant::now();
    player.stop().unwrap();
    assert!(began.elapsed() < Duration::from_secs(4));
    assert!(!player.fixture.exists(SCREEN));
}

#[test]
fn a_report_nothing_took_is_tried_again_with_another_card() {
    let (mut player, stop) = own("exit 1", "exit 0");
    let calls = storages(&mut player, "nowhere");
    player.start(stop);
    shows(&player, "No report could be saved.");
    let saves = || {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.contains(" save "))
            .count()
    };
    assert_eq!(saves(), 2);
    player.fixture.mkdir(CARD);
    player.wait("again", |_| saves() == 4);
}

#[test]
fn ten_minutes_on_battery_count_from_when_the_cable_goes() {
    let (mut player, stop) = own("exit 1", "exit 0");
    player.scale = 0.002;
    let calls = storages(&mut player, "internal");
    let battery = "/sys/class/power_supply/BAT0/status";
    player.fixture.put(battery, "Charging\n");
    player.start(stop);
    let off = || {
        calls
            .lock()
            .unwrap()
            .iter()
            .filter(|c| c.contains("poweroff"))
            .count()
    };
    player.wait("the light goes out", |p| p.count("text-end") == 1);
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((off(), player.fixture.read(LIGHT).as_str()), (0, "4\n"));
    player.fixture.put(battery, "Discharging\n");
    player.wait("the power-off, and again when it failed", |_| off() == 2);
    player.stop().unwrap();
}

#[test]
fn a_second_daemon_start_leaves_the_folder_open_to_the_players_group() {
    let (mut player, stop) = own(PLAYS, "exit 0");
    player.start(stop);
    player.wait("the player", |p| p.count("player-start") == 1);
    player.stop().unwrap();
    for _ in 0..2 {
        let (stop, _notify) = sys::pipe(libc::O_NONBLOCK).unwrap();
        drop(Session::new(&player.fixture.root, stop, 1.0).unwrap());
        assert_eq!(mode(&player, "/run/y2"), 0o710);
        assert_eq!(mode(&player, "/run/y2/hardware"), 0o755);
    }
}

#[test]
fn only_a_program_of_the_image_can_have_the_players_user() {
    let (player, _stop) = own(PLAYS, "exit 0");
    let manifest = json!({"schema": 1, "id": "x", "name": "x", "version": "1", "api": 1,
        "role": "app", "exec": "x", "user": "player"});
    player.fixture.put_json("/x/manifest.json", &manifest);
    let read = catalog::read_manifest(
        &player.fixture.root,
        "/x/manifest.json",
        y2p_contract::programs::Place::Sd,
    );
    assert_eq!(read.unwrap_err(), "manifest_image_only_field");
}
