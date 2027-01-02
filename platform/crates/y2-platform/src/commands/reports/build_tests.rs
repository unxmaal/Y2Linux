//! Error reports (ERROR-REPORTS-PLAN R2, tests/test_error_reports.py; the progress record of
//! test_report_upload.py): no planted secret survives, the evidence does, and the report keeps its
//! budget. The live commands of a report run on their own thread and stay unanswered here
//! (tests/reports.rs answers them).
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::commands::reports::test_player::{self as player, SSID};
use crate::commands::reports::Value;
use crate::testing::Fixture;
use y2p_contract::reports::ReportPhase;

fn built(root: &Root, trigger: &str, detail: &str, topic: Option<&str>) -> (Vec<u8>, Value) {
    let (data, index) = build(
        root,
        &[trigger.to_owned()],
        detail,
        topic,
        Some("install-1".into()),
        clock::Instant::now(root),
        &Progress::quiet(),
    )
    .unwrap();
    (data, serde_json::json!(index))
}

#[test]
fn no_planted_secret_reaches_the_report() {
    let fixture = Fixture::new();
    player::player(fixture.base());
    let (data, index) = built(
        &fixture.root,
        "manual",
        &format!("from {SSID}"),
        Some("sound"),
    );
    let everything = player::members(&data);
    player::assert_no_canary(&everything);
    let scrubbed = index.get("scrubbed").unwrap();
    // The detail, system.log and Reborn's log (dmesg, answered in tests/reports.rs, adds a fourth).
    assert!(
        scrubbed.get("ssid").and_then(Value::as_i64).unwrap_or(0) >= 3,
        "{scrubbed:?}"
    );
    for name in [
        "mac",
        "ip",
        "music",
        "serial",
        "media_path",
        "private_key",
        "bt_name",
        "email",
    ] {
        assert!(scrubbed.get(name).is_some(), "{name} in {scrubbed:?}");
    }
}

/// The player's copies of what it reads from closed folders.
#[test]
fn the_players_copies_add_nothing_to_the_report() {
    let fixture = Fixture::new();
    player::player(fixture.base());
    // Made up, in the form of real ones.
    let (key, secret) = (
        "0f1e2d3c4b5a69788796a5b4c3d2e1f0",
        "13579bdf02468ace13579bdf02468ace",
    );
    let before = built(&fixture.root, "manual", "", None).0;
    fixture
        .put_json(
            "/run/y2/lastfm-api.json",
            &serde_json::json!({"api_key": key, "shared_secret": secret}),
        )
        .put("/run/y2/bluetooth-enabled", "1\n")
        .put("/run/y2/history/boot.json", "{}")
        .put("/run/y2/history/energy.json", "{}")
        .put("/run/y2/history/energy.previous.json", "{}")
        .put("/run/y2/harmless.json", "{\"state\":\"harmless\"}");
    let everything = player::members(&built(&fixture.root, "manual", "", None).0);
    for (name, body) in &everything {
        for value in [key, secret] {
            let found = body.windows(value.len()).any(|w| w == value.as_bytes());
            assert!(!found, "a Last.fm value is in {name}");
        }
    }
    let before = player::members(&before);
    let new: Vec<_> = everything
        .keys()
        .filter(|name| !before.contains_key(*name))
        .collect();
    assert_eq!(new, ["files/run/y2/harmless.json"]);
    let harmless: Value = serde_json::from_slice(&everything[new[0]]).unwrap();
    assert_eq!(harmless["state"], "harmless");
}

#[test]
fn parallel_scrubbing_matches_one_process_and_tokens_hold_across_files() {
    let fixture = Fixture::new();
    player::player(fixture.base());
    let root = &fixture.root;
    let log: String = (0..30000)
        .map(|n| {
            format!(
                "line {n}: wlan0 joined {SSID} from {}\n",
                player::PRIVATE_IP
            )
        })
        .collect();
    fixture.put("/data/logs/system.log.0", &log);
    let known = secrets::secrets(root).unwrap();
    let items: Vec<(String, Vec<u8>)> = [
        "/data/logs/system.log.0",
        "/data/logs/system.log",
        "/data/reborn/logs/reborn-current.jsonl",
    ]
    .iter()
    .map(|path| (path.to_string(), std::fs::read(root.path(path)).unwrap()))
    .collect();
    assert!(parts(&items[0].0, &items[0].1).len() > 2);
    let key = random_key().unwrap();
    let mut one = Scrubber::new(&known, key).unwrap();
    // whole files, one thread
    let alone: Vec<Vec<u8>> = items
        .iter()
        .map(|(path, data)| scrub::blob(&mut one, path, data))
        .collect();
    let mut together = Scrubber::new(&known, key).unwrap();
    let parallel = scrub_files(&mut together, &items, &GivesWay::default(), |_| {}).unwrap();
    assert!(parallel == alone);
    assert_eq!(together.counts, one.counts);
    let token = one.text(SSID);
    let contains = |data: &[u8], text: &str| data.windows(text.len()).any(|w| w == text.as_bytes());
    assert!(contains(&parallel[0], &token)); // every piece of the big log
    assert!(contains(&parallel[2], &token)); // and Reborn's log
    let all = parallel.concat();
    assert!(!contains(&all, SSID));
    let key_hex: String = key.iter().map(|b| format!("{b:02x}")).collect();
    assert!(!contains(&all, &key_hex));
    // a new report, new tokens
    assert_ne!(
        Scrubber::new(&known, random_key().unwrap())
            .unwrap()
            .text(SSID),
        token
    );
}

#[test]
fn a_huge_log_is_cut_to_the_budget() {
    let fixture = Fixture::new();
    player::player(fixture.base());
    // 20 MiB of random hex (half of it entropy: it does not compress below the budget).
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut log = Vec::with_capacity(20 << 20);
    while log.len() < 20 << 20 {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        log.extend_from_slice(format!("{state:016x}").as_bytes());
    }
    std::fs::write(fixture.path("/data/logs/system.log.0"), &log).unwrap();
    let (data, index) = build(
        &fixture.root,
        &["manual".to_owned()],
        "",
        None,
        Some("i".into()),
        clock::Instant::now(&fixture.root),
        &Progress::quiet(),
    )
    .unwrap();
    assert!(data.len() <= BUDGET);
    let section = index
        .sections
        .0
        .iter()
        .find(|(name, _)| name == "files/data/logs/system.log.0")
        .unwrap();
    assert!(section.1.cut);
}

#[test]
fn files_without_a_size_are_read_through() {
    // seq_file refuses SEEK_END: /proc and debugfs were left out of every report.
    if !std::path::Path::new("/proc/version").is_file() {
        return; // needs procfs
    }
    let (data, cut) = read_bytes(File::open("/proc/version").unwrap()).unwrap();
    assert!(data.starts_with(b"Linux version"));
    assert!(!cut);
    assert!(FILES.contains(&"/sys/kernel/debug/regmap/*-0030/registers"));
}

#[test]
fn progress_writes_at_most_five_times_a_second() {
    let clock = std::sync::Arc::new(y2p_core::clock::Manual::at(10_000_000_000, 10_000_000_000));
    let fixture = Fixture::new().with_clock(clock.clone());
    let progress = Progress::new(&fixture.root, Some("sd"));
    clock.advance(1_000_000_000);
    progress.update(ReportPhase::Scrub, 0.5, false, Bytes::NONE);
    let first = fixture.read(PROGRESS);
    clock.advance(199_000_000);
    progress.update(ReportPhase::Scrub, 0.6, false, Bytes::NONE); // within 0.2 s: skipped
    assert_eq!(fixture.read(PROGRESS), first);
    clock.advance(2_000_000);
    progress.update(ReportPhase::Scrub, 0.6, false, Bytes::NONE); // 0.2 s on
    assert_eq!(fixture.json(PROGRESS)["percent"], 50.4);
    progress.update(ReportPhase::Scrub, 0.7, true, Bytes::NONE);
    let value = fixture.json(PROGRESS);
    assert_eq!(
        (&value["phase"], &value["destination"], &value["schema"]),
        (&"scrub".into(), &"sd".into(), &1.into())
    );
    assert_eq!(value["percent"], 56.8);
    // 1.2 s for 56.8 %: about a second left.
    assert_eq!(value["seconds_left"], 1);
    progress.close();
    progress.close(); // twice is fine
    assert!(!fixture.exists(PROGRESS));
}

/// Bytes gzip cannot shrink.
fn noise(size: usize) -> Vec<u8> {
    let mut state: u64 = 0x9e37_79b9_7f4a_7c15;
    let mut noise = Vec::with_capacity(size + 8);
    while noise.len() < size {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        noise.extend_from_slice(&state.to_le_bytes());
    }
    noise
}

#[test]
fn a_report_that_cannot_shrink_further_still_ends() {
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let fixture = Fixture::new();
        let mut members = vec![
            ("commands/dmesg.txt".to_owned(), noise(64 << 10)),
            ("files/data/logs/system.log".to_owned(), b"line\n".to_vec()),
        ];
        let mut packed = |budget| {
            pack(
                &fixture.root,
                &mut ReportIndex::default(),
                &mut members,
                budget,
                &GivesWay::default(),
            )
            .unwrap()
            .len()
        };
        let _ = done.send((packed(16 << 10), packed(1)));
    });
    let (within, impossible) = ended
        .recv_timeout(std::time::Duration::from_secs(10))
        .expect("still packing");
    assert!(within <= 16 << 10, "the receiver takes no more: {within}");
    assert!(impossible > 1);
}

#[test]
fn a_report_cuts_its_files_before_any_command_output() {
    let fixture = Fixture::new();
    let mut members = vec![
        ("commands/dmesg.txt".to_owned(), noise(8 << 10)),
        ("files/data/logs/system.log".to_owned(), noise(32 << 10)),
    ];
    pack(
        &fixture.root,
        &mut ReportIndex::default(),
        &mut members,
        16 << 10,
        &GivesWay::default(),
    )
    .unwrap();
    assert_eq!(members[0].1.len(), 8 << 10);
    assert!(members[1].1.len() < 32 << 10 && !members[1].1.is_empty());
}

#[test]
fn the_startup_log_keeps_its_name_in_the_archive() {
    let new = "/data/logs/player/startup-last.jsonl";
    let old = "/data/reborn/logs/startup-last.jsonl";
    // An older image's log counts only while the new one is missing; never both.
    for (written, text) in [
        (&[new][..], "new\n"),
        (&[old][..], "old\n"),
        (&[old, new][..], "new\n"),
    ] {
        let fixture = Fixture::new();
        for path in written {
            fixture.put(path, if *path == new { "new\n" } else { "old\n" });
        }
        let (data, index) = built(&fixture.root, "manual", "", None);
        let members = player::members(&data);
        let held: Vec<_> = members
            .iter()
            .filter(|(name, _)| name.ends_with("startup-last.jsonl"))
            .map(|(name, data)| (name.as_str(), &data[..]))
            .collect();
        let name = "files/data/reborn/logs/startup-last.jsonl";
        assert_eq!(held, [(name, text.as_bytes())], "{written:?}");
        let source = written.last().unwrap();
        assert_eq!(index["sections"][name]["source"], *source);
    }
}

#[test]
fn the_startup_log_in_memory_is_the_last_starts_and_is_there_once() {
    let memory = "/run/y2/player/startup-last.jsonl";
    let name = "files/data/reborn/logs/startup-last.jsonl";
    // The supervisor takes it away when a later start has its log on /data.
    for others in [
        &[][..],
        &["/data/logs/player/startup-last.jsonl"][..],
        &["/data/reborn/logs/startup-last.jsonl"][..],
    ] {
        let fixture = Fixture::new();
        fixture.put(memory, "memory\n");
        for path in others {
            fixture.put(path, "earlier\n");
        }
        let (data, index) = built(&fixture.root, "manual", "", None);
        let held: Vec<_> = player::members(&data)
            .into_iter()
            .filter(|(name, _)| name.ends_with("startup-last.jsonl"))
            .collect();
        assert_eq!(
            held,
            [(name.to_owned(), b"memory\n".to_vec())],
            "{others:?}"
        );
        assert_eq!(index["sections"][name]["source"], memory);
    }
}

#[test]
fn only_the_startup_log_is_renamed_in_the_archive() {
    let fixture = Fixture::new();
    player::player(fixture.base());
    let new = "/data/logs/player/startup-last.jsonl";
    fixture.put(new, "new\n");
    let (_, index) = built(&fixture.root, "manual", "", None);
    let mut renamed = Vec::new();
    let mut files = 0;
    for (name, section) in index["sections"].as_object().unwrap() {
        let source = section["source"].as_str().unwrap();
        if !name.starts_with("files/") {
            continue;
        }
        files += 1;
        // A scrubbed archive is packed again without gzip.
        let plain = source.strip_suffix(".gz").unwrap_or(source);
        if *name != format!("files{plain}") {
            renamed.push((name.as_str(), source));
        }
    }
    assert!(files > 5, "{files}");
    let name = "files/data/reborn/logs/startup-last.jsonl";
    assert_eq!(renamed, [(name, new)]);
}
