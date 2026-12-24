//! The scrubber's rules (tests/test_error_reports.py: Report, Scrubbing): patterns, values by key and
//! JSON lines scrubbed as text.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::commands::reports::test_player::plain;
use crate::commands::reports::{loads_text, Value};
use serde_json::json;

fn scrubber(known: &[(&'static str, &[&str])]) -> Scrubber {
    let known: Known = known
        .iter()
        .map(|(n, v)| (*n, v.iter().map(|s| s.to_string()).collect()))
        .collect();
    Scrubber::new(&known, *b"fedcba9876543210").unwrap()
}

/// `plain(json.dumps(value))` of a scrubbed value and of the expected one.
fn same(scrubbed: &Value, expected: &str) {
    assert_eq!(
        plain(&serde_json::to_string(scrubbed).unwrap_or_default()),
        plain(&serde_json::to_string(&loads_text(expected).unwrap()).unwrap_or_default())
    );
}

fn value(text: &str) -> Value {
    loads_text(text).unwrap()
}

#[test]
fn patterns() {
    let mut s = scrubber(&[("ssid", &["Home"])]);
    let mut check = |text: &str, expected: &str| assert_eq!(plain(&s.text(text)), plain(expected));
    check("Home wifi, Homepage", "<ssid#> wifi, Homepage");
    check("fe80::1c2d:3eff:fe4f:5a6b up", "<ip6:link#> up");
    check("std::fmt and a::b", "std::fmt and a::b");
    check(
        "at 20:39:14 v6.18.56 build 2026.08",
        "at 20:39:14 v6.18.56 build 2026.08",
    );
    check(
        "00:00:00:00:00:00 ff:ff:ff:ff:ff:ff",
        "00:00:00:00:00:00 ff:ff:ff:ff:ff:ff",
    );
    check(
        "/media/sd/Some Folder/x y.mp3, then",
        "/media/sd/<path>.mp3, then",
    );
    check(
        "dir /media/internal/A Folder Name",
        "dir /media/internal/<path>",
    );
    check("serial=ABCDEF0123456789", "serial=<serial#>");
    check(
        "/dev/mmcblk1p1: UUID=\"6ACE-5706\" TYPE=\"vfat\"",
        "/dev/mmcblk1p1: UUID=\"<serial#>\" TYPE=\"vfat\"",
    );
    same(
        &s.value(&value(r#"{"title": "x", "n": ["Home"]}"#), None),
        r#"{"title": "<title>", "n": ["<ssid#>"]}"#,
    );
    same(
        &s.value(
            &value(r#"{"path": "/media/sd/a", "uuid": "6ACE-5706"}"#),
            None,
        ),
        r#"{"path": "/media/sd/<path>", "uuid": "<uuid>"}"#,
    );
}

#[test]
fn json_lines_scrubbed_as_text_keep_the_rules_of_values() {
    let mut s = scrubber(&[
        ("ssid", &["Caf\u{e9} W\u{f6}rth"]),
        ("music", &["Canary Song Title"]),
    ]);
    let lines = [
        r#"{"event": "joined", "message": "joined Café Wörth"}"#, // \u escapes
        "{\"event\": \"joined\", \"message\": \"joined Caf\u{e9} W\u{f6}rth\"}",
        r#"{"event": "play", "Title": "Anything At All", "n": 1}"#, // the key rule
        r#"{"peer": {"address": "11:22:33:44:55:66", "name": "Neighbour Buds"}}"#,
        r#"{"note": "from /media/sd/A Folder/x.flac to 192.168.1.20"}"#,
        r#"{"volume": {"uuid": "C4A2-77E1", "label": ""}, "artist": ["Canary \"Band\"", "B"]}"#,
        r#"{"volume": {"UUID": "Say \\\"hi\\\"", "n": 2}}"#,
    ];
    let out = blob(
        &mut s,
        "/data/reborn/logs/reborn-current.jsonl",
        lines.join("\n").as_bytes(),
    );
    let out = String::from_utf8(out).unwrap();
    for secret in [
        "Caf",
        "Anything At All",
        "Neighbour",
        "A Folder",
        "192.168.1.20",
        "44:55:66",
        "C4A2",
        "Canary",
        "hi",
    ] {
        assert!(!out.contains(secret), "{secret} in {out}");
    }
    let rows: Vec<serde_json::Value> = out
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(rows[0]["message"], rows[1]["message"]); // one token for both forms
    assert_eq!(
        plain(rows[0]["message"].as_str().unwrap()),
        "joined <ssid#>"
    );
    assert_eq!(rows[2]["Title"], "<title>");
    assert_eq!(rows[3]["peer"]["name"], "<bt_name>");
    assert_eq!(
        plain(rows[4]["note"].as_str().unwrap()),
        "from /media/sd/<path>.flac to <ip:private#>"
    );
    assert_eq!(
        rows[5],
        json!({"volume": {"uuid": "<uuid>", "label": ""}, "artist": ["<artist>", "<artist>"]})
    );
    assert_eq!(rows[6], json!({"volume": {"UUID": "<uuid>", "n": 2}}));
}

#[test]
fn unpaired_bluetooth_names_next_to_an_address_are_private() {
    let mut s = scrubber(&[]);
    same(
        &s.value(
            &value(r#"{"devices": [{"name": "Neighbour Headphones", "address": "11:22:33:44:55:66"}]}"#),
            None,
        ),
        r#"{"devices": [{"name": "<bt_name>", "address": "11:22:33:<mac#>"}]}"#,
    );
    same(
        &s.value(&value(r#"{"name": "BAT0", "type": "Battery"}"#), None),
        r#"{"name": "BAT0", "type": "Battery"}"#,
    );
}

// ---- attacks: each names what the owner is entitled to -------------------------------------------

/// None of `secrets` is in `out`.
fn hidden(out: &str, secrets: &[&str]) {
    for secret in secrets {
        assert!(!out.contains(secret), "{secret:?} left in {out:?}");
    }
}

#[test]
fn a_song_path_with_an_apostrophe_is_hidden_whole() {
    let path = "/media/sd/Music/Guns N' Roses/Sweet Child O' Mine.flac";
    let mut s = scrubber(&[]);
    hidden(
        &s.text(&format!("failed to open {path}: Input/output error")),
        &["Roses", "Mine"],
    );
}

#[test]
fn a_song_path_with_an_apostrophe_is_hidden_in_a_reborn_log_line() {
    let path = "/media/sd/Music/Guns N' Roses/Sweet Child O' Mine.flac";
    let line = json!({"subsystem": "scanner", "message": format!("failed to open {path}: EIO")});
    let out = blob(
        &mut scrubber(&[]),
        "/data/reborn/logs/reborn-current.jsonl",
        line.to_string().as_bytes(),
    );
    hidden(&String::from_utf8(out).unwrap(), &["Roses", "Mine"]);
}

#[test]
fn a_song_path_with_a_double_quote_is_hidden_in_a_reborn_log_line() {
    let line =
        json!({"message": "failed to open /media/internal/music/The \"Secret\" Tape/One.mp3"});
    let out = blob(
        &mut scrubber(&[]),
        "/data/reborn/logs/reborn-current.jsonl",
        line.to_string().as_bytes(),
    );
    hidden(&String::from_utf8(out).unwrap(), &["Secret", "Tape"]);
}

#[test]
fn a_song_path_whose_folder_ends_like_a_file_is_hidden_whole() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text("failed to open /media/sd/My.mp3 collection/Secret Song.mp3: EIO"),
        &["Secret Song"],
    );
}

#[test]
fn a_log_line_cut_by_a_power_loss_still_hides_its_private_fields() {
    // The battery died while a line with a Bluetooth address was written.
    let whole =
        json!({"title": "Secret Song", "address": "11:22:33:44:55:66", "ssid": "Neighbour Net",
        "event": "x"})
        .to_string();
    let torn = &whole[..whole.len() - 3];
    let out = blob(
        &mut scrubber(&[]),
        "/data/reborn/logs/reborn-current.jsonl",
        torn.as_bytes(),
    );
    hidden(
        &String::from_utf8(out).unwrap(),
        &["Secret Song", "Neighbour Net", "44:55:66"],
    );
}

#[test]
fn a_damaged_json_record_still_hides_its_private_fields() {
    let whole = json!({"artist": "Secret Band", "ssid": "Neighbour Net", "volume": 3}).to_string();
    let torn = &whole[..whole.len() - 2];
    let out = blob(&mut scrubber(&[]), "/run/y2/network.json", torn.as_bytes());
    hidden(
        &String::from_utf8(out).unwrap(),
        &["Secret Band", "Neighbour Net"],
    );
}

#[test]
fn an_ipv6_address_before_a_colon_is_hidden() {
    let mut s = scrubber(&[]);
    // As curl, ping and ntpd write "ADDRESS: message".
    for address in ["2a02:8109:9c40:1::5", "2a02:8109:9c40:1:2:3:4:5"] {
        hidden(
            &s.text(&format!("connect to {address}: Network is unreachable")),
            &["8109:9c40"],
        );
        hidden(&s.text(&format!("server:{address} up")), &["8109:9c40"]);
    }
}

#[test]
fn an_ipv6_address_in_brackets_or_with_a_zone_is_hidden() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text(
            "to [2a02:8109:9c40:1::5]:443, FE80::1C2D:3EFF:FE4F:5A6B%wlan0 and 2A02:8109:9C40::/48",
        ),
        &["8109", "1C2D"],
    );
}

#[test]
fn a_known_name_is_hidden_when_a_longer_known_name_nearly_matches() {
    let mut s = scrubber(&[("ssid", &["Miller", "Miller 5"])]);
    hidden(&s.text("joined Miller 50 m away"), &["Miller"]);
}

#[test]
fn a_known_name_is_hidden_next_to_punctuation_and_underscores() {
    let mut s = scrubber(&[
        ("ssid", &["CanaryNet"]),
        ("wifi_secret", &["p$ss.w(rd*1"]),
        ("bt_name", &["Zo\u{eb}'s Buds"]),
    ]);
    hidden(
        &s.text("SSID='CanaryNet', [CanaryNet] _CanaryNet_ psk=p$ss.w(rd*1; Zo\u{eb}'s Buds."),
        &["CanaryNet", "p$ss", "Buds"],
    );
}

#[test]
fn a_password_in_a_stream_address_is_hidden() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text("opened http://bob:hunter2@192.168.1.5/music.mp3"),
        &["bob", "hunter2"],
    );
    hidden(
        &s.text("opened https://bob:hunt!er2@radio.example.net/live"),
        &["bob", "hunt"],
    );
}

#[test]
fn bluetooth_addresses_are_hidden_in_every_spelling_the_player_writes() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text(
            "aa:bb:cc:12:34:56 AA_BB_CC_12_34_56 hci0:AA:BB:CC:12:34:56 dev_AA_BB_CC_12_34_56/fd0 \
             \"AA-BB-CC-12-34-56\"",
        ),
        &["12:34:56", "12_34_56", "12-34-56"],
    );
}

#[test]
fn an_archive_member_with_a_private_or_climbing_name_stays_harmless() {
    use crate::commands::reports::test_player::archive;
    let data = archive(
        &[
            (
                "peer/14:14:7D:AB:CD:EF/CanaryNet.txt",
                b"on CanaryNet".as_slice(),
            ),
            ("n\u{e9}/x.txt", b"mail bob@example.org"),
        ],
        true,
    );
    let mut s = scrubber(&[("ssid", &["CanaryNet"])]);
    let out = blob(&mut s, "/data/reborn/diagnostics/a.tar.gz", &data);
    let members = tarball::members(&out, false, 64, |_| true).unwrap();
    assert_eq!(members.len(), 2);
    for (member, body) in &members {
        let body = String::from_utf8_lossy(body.as_deref().unwrap()).into_owned();
        hidden(&member.name, &["CanaryNet", "AB:CD:EF"]);
        hidden(&body, &["CanaryNet", "bob@"]);
    }
}

#[test]
fn a_damaged_archive_never_passes_through_as_it_is() {
    let mut s = scrubber(&[]);
    for name in ["/x/a.tar", "/x/a.tar.gz"] {
        assert!(blob(&mut s, name, b"bob@example.org is no archive").is_empty());
    }
}

/// One Reborn log line scrubbed.
fn log_line(line: &serde_json::Value) -> serde_json::Value {
    let out = blob(
        &mut scrubber(&[]),
        "/data/reborn/logs/reborn-current.jsonl",
        line.to_string().as_bytes(),
    );
    serde_json::from_slice(&out).unwrap()
}

#[test]
fn the_error_after_a_hidden_path_survives_in_a_reborn_log_line() {
    let line = json!({"event": "file_failed", "path": "/media/sd/Guns N' Roses/The \"Tape\".flac",
        "message": "open /media/sd/Guns N' Roses/The \"Tape\".flac: Input/output error", "errno": 5,
        "quoted": "open \"/media/sd/Rock 'n' Roll/Folder\": EIO"});
    let clean = log_line(&line);
    assert_eq!(clean["path"], "/media/sd/<path>.flac");
    assert_eq!(
        clean["message"],
        "open /media/sd/<path>.flac: Input/output error"
    );
    assert_eq!(clean["errno"], 5);
    assert_eq!(clean["quoted"], "open \"/media/sd/<path>\": EIO");
}

#[test]
fn a_path_without_an_extension_hides_its_string_and_nothing_after() {
    let line = json!({"path": "/media/sd/The \"Secret\" Tape/Dr.Dre", "z": "kept"});
    assert_eq!(
        log_line(&line),
        json!({"path": "/media/sd/<path>", "z": "kept"})
    );
    let line = json!({"path": "/media/sd/My.mp3 collection/Secret", "z": "kept"});
    assert_eq!(
        log_line(&line),
        json!({"path": "/media/sd/<path>", "z": "kept"})
    );
}

#[test]
fn both_paths_of_a_move_are_hidden() {
    let mut s = scrubber(&[]);
    assert_eq!(
        s.text("move '/media/sd/It's A.mp3' to '/media/sd/It's B.mp3': EXDEV"),
        "move '/media/sd/<path>.mp3' to '/media/sd/<path>.mp3': EXDEV"
    );
}

#[test]
fn a_value_cut_in_the_middle_is_hidden() {
    let torn = r#"{"event": "x", "title": "Secret So"#;
    let out = blob(&mut scrubber(&[]), "/x/a.jsonl", torn.as_bytes());
    hidden(&String::from_utf8(out).unwrap(), &["Secret"]);
    let torn = r#"{"address": "11:22:33:44:55:66", "name": "Neighbour Bu"#;
    let out = blob(&mut scrubber(&[]), "/x/a.jsonl", torn.as_bytes());
    hidden(&String::from_utf8(out).unwrap(), &["Neighbour", "44:55"]);
    let torn = r#"{"volume": 3, "artist": ["Secret Band", {"n": "Secret Sin"#;
    let out = String::from_utf8(blob(&mut scrubber(&[]), "/x/a.json", torn.as_bytes())).unwrap();
    hidden(&out, &["Secret"]);
    assert!(out.contains("\"volume\": 3"), "{out}");
}

#[test]
fn a_command_answering_json_lines_or_cut_json_hides_its_private_fields() {
    let mut s = scrubber(&[]);
    let out = output(
        &mut s,
        "{\"title\": \"Secret A\", \"n\": 1}\n{\"title\": \"Secret B\", \"n\": 2}\n",
    );
    assert_eq!(
        out,
        "{\"title\": \"<title>\", \"n\": 1}\n{\"title\": \"<title>\", \"n\": 2}\n"
    );
    let out = output(&mut s, "[{\"title\": \"Secret A\"}, {\"title\": \"Secr");
    hidden(&out, &["Secr"]);
    let kernel = "[    0.000000] Booting Linux\n[    1.000000] mmc0: \"x\"\n";
    assert_eq!(output(&mut s, kernel), kernel);
}

#[test]
fn json_quoted_in_a_text_log_hides_its_private_fields() {
    let mut s = scrubber(&[]);
    let log = "reborn: {\"artist\": [\"Secret Band\"], \"ssid\": \"Neighbour\"} done\nnext line\n";
    let out = String::from_utf8(blob(&mut s, "/data/logs/system.log", log.as_bytes())).unwrap();
    hidden(&out, &["Secret", "Neighbour"]);
    assert!(out.ends_with(" done\nnext line\n"), "{out}");
}

#[test]
fn a_neighbours_network_in_a_radio_log_is_hidden() {
    let mut s = scrubber(&[]);
    assert_eq!(
        s.text("Trying to associate with SSID 'Bob's Net' freq=2412"),
        "Trying to associate with SSID '<ssid>' freq=2412"
    );
    assert_eq!(
        s.text("TEMP-DISABLED id=0 ssid=\"Bob Net\" auth_failures=1"),
        "TEMP-DISABLED id=0 ssid=\"<ssid>\" auth_failures=1"
    );
    assert_eq!(s.text("psk=hunter22 ok"), "psk=<psk> ok");
    assert_eq!(s.text("no ssid found"), "no ssid found");
    assert_eq!(
        log_line(&json!({"m": "ssid=\"Bob Net\" id=1"})),
        json!({"m": "ssid=\"<ssid>\" id=1"})
    );
}

#[test]
fn everything_below_a_private_key_is_hidden() {
    let mut s = scrubber(&[]);
    same(
        &s.value(
            &value(r#"{"station": {"name": "Secret FM", "id": 4, "tags": ["Secret"]}}"#),
            None,
        ),
        r#"{"station": {"name": "<station>", "id": 4, "tags": ["<station>"]}}"#,
    );
}

#[test]
fn an_ipv6_address_with_a_port_or_an_ipv4_tail_is_hidden() {
    let mut s = scrubber(&[]);
    for text in [
        "2a02:8109:9c40:1:2:3:4:5:443 refused",
        "at 2a02:8109::192.168.7.20 up",
        "from ::ffff:203.0.113.77: reset",
        "2a02:8109:: is down",
        "facade:2a02:8109::5",
    ] {
        hidden(&s.text(text), &["8109", "168.7", "113.77"]);
    }
    for text in [
        "std::fmt::Error: dead::beef: a::b: 12:30:45: e2::name server::x",
        "lib.rs:12:5: at 20:39:14.123: done",
    ] {
        assert_eq!(s.text(text), text);
    }
}

#[test]
fn a_password_with_a_slash_and_any_scheme_is_hidden() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text("smb://bob:hunter2@nas/x HTTP://bob:hun/ter2@h/x icy://bob:hu#nt'er@h:8000/live"),
        &["bob", "hunter2", "hun", "ter2"],
    );
    assert_eq!(s.text("http://host:8080/"), "http://host:8080/");
}

#[test]
fn the_players_serial_on_the_kernel_command_line_is_hidden() {
    let mut s = scrubber(&[]);
    hidden(
        &s.text("androidboot.serialno=0123456789ABCDEF quiet"),
        &["0123456789"],
    );
}

#[test]
fn sleep_decisions_name_nobody_and_leave_a_report_unchanged() {
    // What the journal keeps of a sleep decision replays from a report as recorded on the player.
    let recorded = include_str!("../suspend/fixtures/sleep-decisions.jsonl");
    let mut s = scrubber(&[("ssid", &["Home"]), ("music", &["Canary Song Title"])]);
    let path = "/data/system/platform/power-journal.jsonl";
    let out = blob(&mut s, path, recorded.as_bytes());
    assert_eq!(String::from_utf8(out).unwrap(), recorded);
    assert!(s.counts.is_empty(), "{:?}", s.counts);
}
