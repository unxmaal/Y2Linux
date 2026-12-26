//! /data/reborn belongs to the player's user: a link, a second name, a pipe or a huge file there
//! brings nothing of root's into a report, an export, a check or a reset, and holds none up.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::{ok, Fixture};
use serde_json::json;
use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    os::unix::fs::{symlink, MetadataExt},
    path::Path,
    sync::mpsc,
    time::Duration,
};
use test_player as player;
use y2p_core::{command::Outcome as Answer, reports_sqlite::Database};

/// Text only root can read.
const CANARY: &str = "rootonlycanary";
const SESSION: &str = "/data/reborn/state/session.json";
const LASTFM: &str = "/data/reborn/state/lastfm.json";
const LIBRARY: &str = "/data/reborn/library.db";
const PANIC: &str = "/data/reborn/logs/panic-last.json";
const LOG: &str = "/data/reborn/logs/reborn-current.jsonl";
const BUNDLE: &str = "/data/reborn/diagnostics/reborn-diagnostic-1-2.tar.gz";
type Members = BTreeMap<String, Vec<u8>>;

fn fixture() -> Fixture {
    let fixture = Fixture::new();
    player::player(fixture.base());
    fixture
}

/// A root's file for each of the player's, with the canary where a report would show it.
fn root_files(fixture: &Fixture) {
    let secret = |name: &str| name.replace("/data/reborn", "/secret");
    let session = json!({"schema": 2, "model": {"settings": {"note": CANARY}, "queue": []}});
    fixture.put_json(&secret(SESSION), &session);
    fixture.put_json(
        &secret(LASTFM),
        &json!({ "user": format!("{CANARY}-account") }),
    );
    fixture.put_json(&secret(PANIC), &json!({ "version": CANARY }));
    fixture.put(&secret(LOG), &format!("{{\"note\":\"{CANARY}\"}}\n"));
    let bundle = player::archive(&[("diagnostic.json", CANARY.as_bytes())], true);
    player::write(fixture.base(), &secret(BUNDLE), bundle);
    let path = fixture.path(&secret(LIBRARY));
    let database = Database::open(&path.to_string_lossy(), 500).unwrap();
    let create = format!("create table {CANARY} (id integer)");
    database.query(&create).unwrap();
}

fn secret_of(fixture: &Fixture, name: &str) -> std::path::PathBuf {
    fixture.path(&name.replace("/data/reborn", "/secret"))
}

/// `make(root's file, the player's name)` in place of the player's file.
fn replace(fixture: &Fixture, name: &str, make: impl Fn(&Path, &Path)) {
    fs::remove_file(fixture.path(name)).unwrap();
    make(&secret_of(fixture, name), &fixture.path(name));
}

fn link(target: &Path, name: &Path) {
    symlink(target, name).unwrap();
}

fn second_name(target: &Path, name: &Path) {
    fs::hard_link(target, name).unwrap();
}

fn pipe(_: &Path, name: &Path) {
    let made = std::process::Command::new("mkfifo").arg(name).status();
    assert!(made.unwrap().success());
}

/// What `work` answers; a reader that waits for a pipe's writer fails here.
fn in_time<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || sender.send(work()));
    let answer = receiver.recv_timeout(Duration::from_secs(20));
    answer.expect("held up by a pipe")
}

fn report(root: &Root) -> Members {
    let root = root.clone();
    let packed = in_time(move || {
        let now = clock::Instant::now(&root);
        let quiet = build::Progress::quiet();
        build::build(&root, &["manual".into()], "", None, None, now, &quiet).map(|r| r.0)
    });
    player::members(&packed.unwrap())
}

fn names(members: &Members) -> BTreeSet<&str> {
    members.keys().map(String::as_str).collect()
}

fn member<'a>(members: &'a Members, name: &str) -> &'a str {
    std::str::from_utf8(&members[name]).unwrap()
}

fn assert_clean(members: &Members, case: &str) {
    for (name, body) in members {
        let text = String::from_utf8_lossy(body);
        assert!(!text.contains(CANARY), "{case}: the text is in {name}");
        assert!(!name.contains(CANARY), "{case}: the text is a name: {name}");
    }
}

/// The report with `name` replaced: without root's text, and with every other member.
fn replaced_in_a_report(name: &str, make: fn(&Path, &Path)) {
    let fixture = fixture();
    root_files(&fixture);
    let before = report(&fixture.root);
    replace(&fixture, name, make);
    let after = report(&fixture.root);
    assert_clean(&after, name);
    let own = format!("files{}", name.trim_end_matches(".gz"));
    let kept = |n: &&str| !n.starts_with(&own);
    let expected: BTreeSet<&str> = names(&before).into_iter().filter(kept).collect();
    assert_eq!(names(&after), expected, "{name}");
    match name {
        SESSION => assert_eq!(member(&after, "reborn/session.json"), "null"),
        LIBRARY => assert_eq!(
            loads_text(member(&after, "reborn/library.json")).unwrap(),
            json!({"error": "OperationalError"})
        ),
        _ => {}
    }
}

#[test]
fn a_link_in_place_of_a_file_is_not_in_a_report() {
    for name in [SESSION, LIBRARY, PANIC, LOG, BUNDLE] {
        replaced_in_a_report(name, link);
    }
}

#[test]
fn a_second_name_of_a_root_file_is_not_in_a_report() {
    for name in [SESSION, LIBRARY, PANIC, LOG, BUNDLE] {
        replaced_in_a_report(name, second_name);
    }
}

#[test]
fn a_pipe_does_not_hold_up_a_report() {
    for name in [SESSION, LASTFM, LIBRARY, PANIC, LOG, BUNDLE] {
        replaced_in_a_report(name, pipe);
    }
}

#[test]
fn a_link_in_place_of_a_folder_is_not_in_a_report() {
    for folder in ["/state", "/logs", "/diagnostics", ""] {
        let fixture = fixture();
        root_files(&fixture);
        let name = format!("/data/reborn{folder}");
        fs::remove_dir_all(fixture.path(&name)).unwrap();
        symlink(secret_of(&fixture, &name), fixture.path(&name)).unwrap();
        let members = report(&fixture.root);
        assert_clean(&members, &name);
        assert!(members.contains_key("files/data/logs/system.log"));
    }
}

/// Guard: a report takes the newest end of a huge file, and no huge session.
#[test]
fn a_huge_file_does_not_hold_up_a_report() {
    let fixture = fixture();
    for name in [SESSION, LOG] {
        let file = fs::File::create(fixture.path(name)).unwrap();
        file.set_len(3 << 30).unwrap();
    }
    let members = report(&fixture.root);
    assert_eq!(member(&members, "reborn/session.json"), "null");
    let log = &members[&format!("files{LOG}")];
    assert!(log.len() < 8 * scrub::SECTION_MAX); // escaped
}

#[test]
fn an_account_behind_a_link_is_not_read() {
    for make in [link, second_name] {
        let fixture = fixture();
        root_files(&fixture);
        replace(&fixture, LASTFM, make);
        let known = secrets::secrets(&fixture.root).unwrap();
        let account = known.iter().find(|(class, _)| *class == "account");
        let account = format!("{:?}", account.unwrap().1);
        assert!(!account.contains(CANARY), "the text is found: {account}");
    }
}

#[test]
fn a_panic_behind_a_link_or_pipe_is_no_crash() {
    let fired = |fixture: &Fixture| {
        let root = fixture.root.clone();
        let fired = in_time(move || checks::check(&root)).unwrap();
        fired.iter().any(|(trigger, _)| trigger == "reborn_crash")
    };
    assert!(fired(&fixture()));
    for make in [link, second_name, pipe] {
        let fixture = fixture();
        root_files(&fixture);
        replace(&fixture, PANIC, make);
        assert!(!fired(&fixture));
    }
}

const MOUNTS: &str = "22 1 179:2 / / ro - ext4 /dev/mmcblk0p2 ro\n\
    30 22 ../../devices/platform/11230000.mmc/mmcblk0p9 / /data rw,noatime \
    - ext4 /dev/mmcblk0p9 rw\n";

/// The player with a verified /data; `during` runs when Reborn is asked for its defaults.
fn owned(during: impl Fn() + Send + 'static) -> Fixture {
    let blkid = ["blkid", "-p", "-s", "UUID", "-o", "value", "/dev/mmcblk0p9"];
    let fixture = fixture().responding(move |argv, _| match argv {
        ["/usr/bin/reborn", ..] => {
            during();
            let defaults = json!({"session_schema": 2, "settings": {"volume": 35}});
            ok(argv, &defaults.to_string()).1
        }
        _ if argv == blkid => ok(argv, "79324c69-6e75-4801-8000-000000000102").1,
        _ => Answer {
            ok: false,
            reason: Some("fixture".into()),
            output: None,
        },
    });
    fixture.put("/data/.y2data-schema", "1");
    fixture.mkdir("/data/updates");
    fixture.put("/proc/self/mountinfo", MOUNTS);
    fixture.mkdir("/sys/dev/block");
    let device = "/sys/devices/platform/11230000.mmc/mmcblk0p9/dev";
    fixture.put(device, "179:9\n");
    root_files(&fixture);
    fixture
}

fn answer(outcome: Outcome) -> Value {
    let Ok(reply) = outcome else {
        panic!("no answer");
    };
    loads_text(&reply.stdout).unwrap()
}

fn export(fixture: &Fixture) -> Value {
    let root = fixture.root.clone();
    answer(in_time(move || {
        maintenance::export_state(&root, true, false)
    }))
}

fn exported(fixture: &Fixture, answer: &Value) -> Members {
    let path = answer["path"]
        .as_str()
        .unwrap_or_else(|| panic!("{answer}"));
    player::members(&fs::read(fixture.path(path)).unwrap())
}

#[test]
fn an_export_holds_no_root_database() {
    let ordinary = owned(|| {});
    let members = exported(&ordinary, &export(&ordinary));
    assert!(members.contains_key("library.db"));
    for make in [link, second_name] {
        let fixture = owned(|| {});
        replace(&fixture, LIBRARY, make);
        let answer = export(&fixture);
        if answer["state"] == "Complete" {
            assert_clean(&exported(&fixture, &answer), "export");
        }
        assert_eq!(answer["state"], "Failed");
        assert_eq!(
            fs::read_dir(fixture.path("/data/exports")).unwrap().count(),
            0
        );
    }
}

#[test]
fn files_beside_the_database_are_the_players_own() {
    for suffix in ["-wal", "-shm", "-journal"] {
        for make in [link, second_name, pipe] {
            let fixture = owned(|| {});
            fixture.put("/secret/beside", CANARY);
            let beside = fixture.path(&format!("{LIBRARY}{suffix}"));
            make(&fixture.path("/secret/beside"), &beside);
            let answer = export(&fixture);
            assert_eq!(answer["state"], "Failed", "{suffix}");
            assert_eq!(fixture.read("/secret/beside"), CANARY);
        }
    }
}

/// Guard: `regular_bytes` and `inspect` refuse these already.
#[test]
fn an_export_follows_no_link_to_a_folder_or_session() {
    let fixture = owned(|| {});
    replace(&fixture, SESSION, link);
    assert_eq!(export(&fixture)["state"], "Failed");
    fs::remove_dir_all(fixture.path("/data/reborn")).unwrap();
    symlink(fixture.path("/secret"), fixture.path("/data/reborn")).unwrap();
    assert_eq!(export(&fixture)["state"], "Failed");
}

fn planned(fixture: &Fixture) -> String {
    let plan = maintenance::reset(&fixture.root, "plan", Some("settings"), None, None, false);
    let plan = answer(plan);
    let confirmation = plan["confirmation"].as_str();
    confirmation.unwrap_or_else(|| panic!("{plan}")).to_owned()
}

fn execute(fixture: &Fixture, confirmation: &str) -> Value {
    let given = Some(confirmation);
    answer(maintenance::reset(
        &fixture.root,
        "execute",
        None,
        given,
        None,
        false,
    ))
}

/// `state` moved away and a link to root's folder in its place.
fn swap_state(base: &Path) {
    let state = base.join("data/reborn/state");
    fs::rename(&state, base.join("data/reborn/moved")).unwrap();
    symlink(base.join("secret/state"), &state).unwrap();
}

fn quarantined(fixture: &Fixture) -> Vec<String> {
    let mut found = Vec::new();
    let quarantine = fixture.path("/data/reset-quarantine");
    for reset in fs::read_dir(quarantine).into_iter().flatten().flatten() {
        for entry in fs::read_dir(reset.path()).unwrap().flatten() {
            found.push(entry.file_name().into_string().unwrap());
        }
    }
    found
}

#[test]
fn a_reset_does_not_write_through_a_folder_swapped_for_a_link() {
    let base = std::sync::Arc::new(std::sync::OnceLock::<std::path::PathBuf>::new());
    let seen = base.clone();
    let fixture = owned(move || swap_state(seen.get().unwrap()));
    base.set(fixture.base().to_owned()).unwrap();
    let before = fixture.read("/secret/state/session.json");
    let own = fixture.read(SESSION);
    let confirmation = planned(&fixture);
    let result = execute(&fixture, &confirmation);
    assert_eq!(fixture.read("/secret/state/session.json"), before);
    assert_eq!(result["state"], "Failed");
    assert_eq!(fixture.read("/data/reborn/moved/session.json"), own);
    assert_eq!(quarantined(&fixture), ["record.json"]);
}

/// Guard: `inspect` refuses it already.
#[test]
fn a_reset_refuses_a_link_in_place_of_the_folder() {
    let fixture = owned(|| {});
    let before = fixture.read("/secret/state/session.json");
    let confirmation = planned(&fixture);
    swap_state(fixture.base());
    assert_eq!(execute(&fixture, &confirmation)["state"], "Failed");
    assert_eq!(fixture.read("/secret/state/session.json"), before);
    assert!(quarantined(&fixture).is_empty());
    assert!(!fixture.exists("/data/system/platform/maintenance-pending"));
}

/// Another group than the process's own shows the owner is set; a host without one shows less.
#[test]
fn a_reset_session_has_the_owner_of_its_folder() {
    let fixture = owned(|| {});
    let state = fixture.path("/data/reborn/state");
    let ids = std::process::Command::new("id").arg("-G").output().unwrap();
    for group in String::from_utf8(ids.stdout).unwrap().split_whitespace() {
        let _ = std::os::unix::fs::chown(&state, None, group.parse().ok());
    }
    let confirmation = planned(&fixture);
    assert_eq!(execute(&fixture, &confirmation)["state"], "Complete");
    let folder = fs::metadata(&state).unwrap();
    let session = fs::metadata(fixture.path(SESSION)).unwrap();
    assert_eq!((session.uid(), session.gid()), (folder.uid(), folder.gid()));
    assert_eq!(session.mode() & 0o7777, 0o600);
    assert_eq!(
        fixture.json(SESSION)["model"]["settings"],
        json!({"volume": 35})
    );
    let left = fs::read_dir(&state).unwrap().flatten();
    let left = left.filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"));
    assert_eq!(left.count(), 0);
}
