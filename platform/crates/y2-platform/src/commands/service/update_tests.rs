//! tests/test_platform_update.py, the platform's part: `update.py` decisions (check, download,
//! cancel, space, health, battery, channel, automatic check) on a fixture root. The native core
//! (tools/update/core.c, its own Python tests) answers as a command of the fixture's root; `Fake`
//! stands in for the clock's readiness, the wall clock, the staging token, the free space and the
//! release server.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::{ok, Fixture};
use std::os::unix::fs::MetadataExt;
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
use y2p_core::command::Outcome;

const TOKEN: &str = "0123456789abcdef0123456789abcdef";
const CORE: &str = "/usr/sbin/y2-update-core";
const URL: &str = "https://github.com/o/r/releases/latest/download/manifest.json";

use super::test_serial as serial;

/// The answer for one release URL (`base` + file name).
type Remote = Box<dyn FnMut(&str) -> Result<Stream>>;

/// The test's clocks, release server and volume: the fixed token, no waits for Wi-Fi, and what a
/// test sets (the player's own for the rest).
#[derive(Default)]
struct Fake {
    time: Option<crate::commands::time::Status>,
    now: Cell<Option<f64>>,
    /// The bytes available (writable, no inode limit).
    space: Option<Box<dyn Fn() -> i128>>,
    remote: RefCell<Option<Remote>>,
    /// How long a check on an Online network waits for the clock (none by default).
    clock_wait: f64,
    /// The looks at the clock still to pass before it reads TLS-ready (the first NTP answer).
    ready_after: Cell<Option<u32>>,
}

impl Fake {
    /// `patch('y2_platform.timekeeping.status', return_value=…)`.
    fn clock(&mut self, tls: bool, entropy: bool) {
        self.time = Some(crate::commands::time::Status::ready(tls, entropy));
    }

    fn available(&mut self, available: impl Fn() -> i128 + 'static) {
        self.space = Some(Box::new(available));
    }

    fn remote(&mut self, answer: impl FnMut(&str) -> Result<Stream> + 'static) {
        *self.remote.get_mut() = Some(Box::new(answer));
    }
}

impl Io for Fake {
    fn time_status(&self, root: &Root) -> crate::commands::time::Status {
        if let Some(left) = self.ready_after.get() {
            self.ready_after.set(Some(left.saturating_sub(1)));
            return crate::commands::time::Status::ready(left == 0, true);
        }
        self.time
            .clone()
            .unwrap_or_else(|| Player.time_status(root))
    }

    fn now(&self) -> f64 {
        self.now.get().unwrap_or_else(|| Player.now())
    }

    fn fetch(&self, url: &str, hosts: &[String], cancellable: bool) -> Result<Stream> {
        match self.remote.borrow_mut().as_mut() {
            Some(answer) => answer(url),
            None => Player.fetch(url, hosts, cancellable),
        }
    }

    fn space(&self, file: &File) -> Result<Space> {
        match &self.space {
            Some(available) => Ok(Space {
                readonly: false,
                available: available(),
                files: 0,
                favail: 0,
            }),
            None => Player.space(file),
        }
    }

    fn token(&self, _: &Root) -> Result<String> {
        Ok(format!(".incoming-{TOKEN}"))
    }

    fn network_wait(&self) -> f64 {
        0.0
    }

    fn clock_wait(&self) -> f64 {
        self.clock_wait
    }

    fn retry_pause(&self) -> Duration {
        Duration::ZERO
    }
}

/// `f` on the fixture's root with these command answers: its result and the requests it made.
fn answering<T>(
    fixture: &Fixture,
    answers: Vec<(Vec<String>, Outcome)>,
    f: impl FnOnce(&Root) -> T,
) -> (T, Vec<(Vec<String>, f64)>) {
    let root = fixture.root.clone().with_answers(answers);
    let value = f(&root);
    (value, root.calls())
}

/// PlatformPolicyTests.setUp: the update directories, this boot and the shipped channel.
fn policy() -> Fixture {
    let fixture = Fixture::new();
    for name in ["/etc/y2linux", "/run/y2"] {
        fixture.mkdir(name);
    }
    fixture.mkdir("/data/updates");
    fs::set_permissions(
        fixture.path("/data/updates"),
        std::os::unix::fs::PermissionsExt::from_mode(0o700),
    )
    .unwrap();
    fixture.put("/proc/sys/kernel/random/boot_id", "boot-a\n");
    fixture.put("/data/.y2data-schema", "1");
    fixture.put_json(DAILY_CHECK, &json!({"on": true, "agreed": true}));
    fixture.put_json(
        CHANNEL,
        &json!({"schema": 1, "name": "stable", "manifest_url": URL,
                "allowed_redirect_hosts": ["github.com", "release-assets.githubusercontent.com"]}),
    );
    fixture
}

/// A verified Y2DATA mount (`transfer.storage` patched Ready in Python): the device link resolves below
/// the internal controller, blkid names the Y2DATA filesystem (`BLKID`).
fn volume(fixture: &Fixture) {
    fixture.put(
        "/proc/self/mountinfo",
        "22 1 179:2 / / ro - ext4 /dev/mmcblk0p2 ro\n\
         30 22 ../../devices/platform/11230000.mmc/mmcblk0p9 / /data rw,noatime - ext4 /dev/mmcblk0p9 rw\n",
    );
    fixture.put("/sys/dev/block/.present", "");
    fixture.put(
        "/sys/devices/platform/11230000.mmc/mmcblk0p9/dev",
        "179:9\n",
    );
}

fn blkid() -> (Vec<String>, Outcome) {
    ok(
        &["blkid", "-p", "-s", "UUID", "-o", "value", "/dev/mmcblk0p9"],
        "79324c69-6e75-4801-8000-000000000102",
    )
}

fn incoming() -> String {
    format!("/data/updates/.incoming-{TOKEN}")
}

/// The core's answer to one action (its JSON on stdout, or its refusal).
fn core_answer(
    action: &str,
    directory: Option<&str>,
    ok: bool,
    output: &str,
) -> (Vec<String>, Outcome) {
    let mut argv = vec![CORE.to_string(), action.to_string()];
    argv.extend(directory.map(str::to_owned));
    let outcome = Outcome {
        ok,
        reason: (!ok).then(|| "command_failed".into()),
        output: Some(output.into()),
    };
    (argv, outcome)
}

/// A local package (as `build` writes one; the signature is the core's to check) and the manifest
/// the core's `check-manifest` reads from it, in the core's payload order.
struct Package {
    directory: PathBuf,
    manifest: String,
}

fn package(fixture: &Fixture, release: &str, raw_bytes: i64) -> Package {
    let directory = fixture.base().join("package");
    fs::create_dir_all(&directory).unwrap();
    let mut payloads = Vec::new();
    for (key, name, size) in [
        ("rootfs", "rootfs.ext4.gz", 3000usize),
        ("bootimg", "bootimg.img.gz", 1500),
        ("recovery", "recovery.img.gz", 1200),
    ] {
        let data: Vec<u8> = (0..size).map(|i| (i * 7 + key.len()) as u8).collect();
        fs::write(directory.join(name), &data).unwrap();
        let extra = if key == "rootfs" {
            format!(", \"raw_bytes\": {raw_bytes}")
        } else {
            String::new()
        };
        payloads.push(format!(
            "\"{key}\": {{\"bytes\": {}, \"sha256\": \"{}\"{extra}}}",
            data.len(),
            y2p_core::digest::sha256_hex(&data)
        ));
    }
    let manifest = format!(
        "{{\"release_version\": \"{release}\", \"sequence\": 1, \"notes\": \"\", \"payloads\": {{{}}}}}",
        payloads.join(", ")
    );
    fs::write(directory.join("manifest.json"), &manifest).unwrap();
    fs::write(directory.join("manifest.sig"), [b'x'; 64]).unwrap();
    Package {
        directory,
        manifest,
    }
}

impl Package {
    fn path(&self) -> String {
        self.directory.to_string_lossy().into_owned()
    }

    fn check(&self) -> (Vec<String>, Outcome) {
        core_answer("check-manifest", Some(&incoming()), true, &self.manifest)
    }

    fn bytes(&self) -> i64 {
        let manifest: Value = serde_json::from_str(&self.manifest).unwrap();
        manifest["payloads"]
            .as_object()
            .unwrap()
            .values()
            .map(|p| p["bytes"].as_i64().unwrap())
            .sum()
    }
}

/// `shutil.copy` of a package file to a device path.
fn copy(fixture: &Fixture, from: &Path, name: &str) {
    let to = fixture.path(name);
    fs::create_dir_all(to.parent().unwrap()).unwrap();
    fs::copy(from, to).unwrap();
}

fn queued() -> (Vec<String>, Outcome) {
    core_answer(
        "queue",
        None,
        true,
        r#"{"state": "Queued", "release_version": "test-v1"}"#,
    )
}

fn argvs(calls: &[(Vec<String>, f64)]) -> Vec<Vec<String>> {
    calls.iter().map(|(argv, _)| argv.clone()).collect()
}

fn asked(calls: &[(Vec<String>, f64)], action: &str) -> bool {
    calls
        .iter()
        .any(|(argv, _)| argv.len() > 1 && argv[0] == CORE && argv[1] == action)
}

fn sigterm_handler() -> libc::sighandler_t {
    // SAFETY: reading the current action into a zeroed struct.
    let mut action: libc::sigaction = unsafe { std::mem::zeroed() };
    unsafe { libc::sigaction(libc::SIGTERM, std::ptr::null(), &mut action) };
    action.sa_sigaction
}

#[test]
fn download_stage_authenticates_before_payload_and_never_queues_partial() {
    let _serial = serial();
    let io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let source = package.path();
    let answers = || vec![blkid(), package.check(), queued()];
    // A check reads only the signed manifest: the core's verdict, no journal, no payload.
    let (checked, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, true, None)
    });
    let checked = checked.unwrap();
    assert_eq!(checked["sequence"], json!(1));
    assert!(!fixture.exists("/data/updates/state.json"));
    assert!(!fixture.exists(&incoming()));
    assert!(!asked(&calls, "queue"));
    assert_eq!(
        fixture.json("/data/updates/download.json")["state"],
        json!("Checked")
    );
    // The manifest the core refuses (its signature) stops before any payload is read.
    let refused = core_answer(
        "check-manifest",
        Some(&incoming()),
        false,
        r#"{"failure": "signature"}"#,
    );
    let (result, calls) = answering(&fixture, vec![blkid(), refused], |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert_eq!(result.err().unwrap().text(), "signature");
    assert!(!asked(&calls, "queue"));
    assert!(!fixture.exists(&format!("{}/rootfs.ext4.gz", incoming())));
    assert!(!fixture.exists("/data/updates/pending"));
    // A payload cut short is never queued.
    for name in ["rootfs.ext4.gz", "bootimg.img.gz"] {
        let payload = package.directory.join(name);
        let original = fs::read(&payload).unwrap();
        fs::write(&payload, &original[..original.len() - 10]).unwrap();
        let (result, calls) = answering(&fixture, answers(), |root| {
            stage(root, &io, Some(&source), None, false, None)
        });
        assert_eq!(result.err().unwrap().text(), "incomplete_download");
        assert_eq!(fixture.json(PROGRESS)["phase"], json!("failed"));
        assert!(!fixture.exists("/data/updates/state.json"));
        assert!(!fixture.exists("/data/updates/pending"));
        assert!(!asked(&calls, "queue"));
        fs::write(&payload, original).unwrap();
    }
    // A stale check percentage is not left for Reborn (the queue writes its own, core.c).
    fixture.put(CHECK_PROGRESS, "40 check\n");
    let (result, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert_eq!(result.unwrap()["state"], json!("Queued"));
    assert_eq!(
        argvs(&calls).last().unwrap(),
        &vec![CORE.to_string(), "queue".to_string()]
    );
    assert!(!fixture.exists(CHECK_PROGRESS));
    assert!(fixture.exists("/data/updates/pending/rootfs.ext4.gz"));
    assert_eq!(
        fixture.json("/data/updates/download.json")["state"],
        json!("Verified")
    );
    // OTA-48: live progress for Reborn in RAM.
    let live = fixture.json(PROGRESS);
    assert_eq!(live["phase"], json!("done"));
    assert_eq!(live["bytes_done"], live["bytes_total"]);
    assert_eq!(live["bytes_total"], json!(package.bytes()));
    assert!(live["bytes_total"].as_i64().unwrap() > 0);
    // The platform reads the core's own journal (schema 2) as the queued update.
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "Queued"}),
    );
    assert_eq!(json!(status(&fixture.root))["state"], json!("Queued"));
    // The installed release offered again: a check says up to date, not a failure.
    fixture.put_json(
        "/etc/y2linux/versions.json",
        &json!({"release_version": "test-v1"}),
    );
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "Acknowledged"}),
    );
    let replay = core_answer(
        "check-manifest",
        Some(&incoming()),
        false,
        r#"{"failure": "downgrade/replay refused"}"#,
    );
    let (result, _) = answering(&fixture, vec![blkid(), replay], |root| {
        stage(root, &io, Some(&source), None, true, None)
    });
    assert_eq!(result.unwrap()["state"], json!("UpToDate"));
    let checked = fixture.json("/data/updates/download.json");
    assert_eq!(checked["up_to_date"], json!(true));
    assert_eq!(checked["release_version"], json!("test-v1"));
}

#[test]
fn download_stage_takes_only_an_https_manifest_url() {
    // The end of test_download_stage_authenticates_before_payload_and_never_queues_partial.
    for url in [
        "http://example.com/manifest.json",
        "https://u:p@example.com/manifest.json",
        "https://example.com/manifest.json?redirect=other",
        "https://example.com/other",
    ] {
        assert!(download::base_url(url).is_err(), "{url}");
    }
    assert_eq!(
        download::base_url("https://example.com/release/manifest.json").unwrap(),
        "https://example.com/release/"
    );
}

#[test]
fn cancel_stops_a_running_download_and_offers_the_release_again() {
    // Beta 7.1: Reborn's Cancel sends SIGTERM to `update stage`. The download stops, its partial files
    // go and the page shows the release as available, exactly as after the check.
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let source = package.path();
    let before = sigterm_handler();
    let partial = fixture.path(&format!("{}/rootfs.ext4.gz", incoming()));
    let sent = Rc::new(Cell::new(false));
    let once = sent.clone();
    // Cancel pressed mid-download (the manifest is read before): while the payload is written.
    io.available(move || {
        if !once.get() && partial.exists() && sigterm_handler() == cancel as *const () as usize {
            once.set(true);
            // SAFETY: SIGTERM to this thread while stage's handler (an atomic store) is installed.
            unsafe { libc::raise(libc::SIGTERM) };
        }
        1 << 40
    });
    let answers = || vec![blkid(), package.check(), queued()];
    let (result, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert!(sent.get());
    let error = result.err().unwrap();
    assert!(error.cancelled());
    assert_eq!(error.text(), "download_cancelled");
    assert!(!asked(&calls, "queue"));
    assert_eq!(sigterm_handler(), before);
    assert!(fixture.root.glob("/data/updates/.incoming-*").is_empty());
    assert!(!fixture.exists("/data/updates/pending"));
    assert!(!fixture.exists("/data/updates/state.json"));
    let offered = fixture.json("/data/updates/download.json");
    assert_eq!(
        (&offered["state"], &offered["sequence"]),
        (&json!("Checked"), &json!(1))
    );
    // Nothing was changed: the same download works afterwards.
    let (result, _) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert_eq!(result.unwrap()["state"], json!("Queued"));
}

#[test]
fn a_download_of_another_release_than_the_approved_one_offers_it_instead() {
    // Y2Reborn #192: Update Now approves the release the page showed. When the channel has published
    // another one since that check, nothing is downloaded and the page offers the new release, to
    // be approved again; never a silent swap.
    let _serial = serial();
    let io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let source = package.path();
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "test-v0", "sequence": 0,
                "download_bytes": 123, "notes": "", "reborn_version": ""}),
    );
    let answers = || vec![blkid(), package.check(), queued()];
    let (result, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, Some(0))
    });
    let error = result.err().unwrap();
    assert_eq!(error.text(), RELEASE_CHANGED);
    assert!(!error.cancelled());
    assert!(!asked(&calls, "queue"));
    assert!(fixture.root.glob("/data/updates/.incoming-*").is_empty());
    assert!(!fixture.exists("/data/updates/pending"));
    assert!(!fixture.exists(PROGRESS), "no download started");
    let offered = fixture.json("/data/updates/download.json");
    assert_eq!(
        (
            &offered["state"],
            &offered["release_version"],
            &offered["sequence"],
            &offered["download_bytes"]
        ),
        (
            &json!("Checked"),
            &json!("test-v1"),
            &json!(1),
            &json!(package.bytes())
        )
    );
    // The release now on offer, approved, downloads and is queued.
    let (result, _) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, Some(1))
    });
    assert_eq!(result.unwrap()["state"], json!("Queued"));
}

#[test]
fn space_cleanup_stale_package_and_cancel_free_the_data_volume() {
    // OTA-46: disposable data goes before the download is refused; music, settings, live logs and the
    // rollback copies stay.
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let raw = 8 * 1024 * 1024;
    let package = package(&fixture, "test-v1", raw);
    let source = package.path();
    let kept = [
        "/data/logs/system.log",
        "/data/logs/recovery-last.log",
        "/data/system/platform/power-journal.jsonl",
        "/data/settings.json",
    ];
    for name in kept {
        fixture.put(name, "keep");
    }
    let backup = "/data/updates/previous.ext4.gz";
    fixture.put(backup, &"b".repeat(5000));
    let disposable = || {
        fixture.put("/data/logs/deepsleep-old/rows", &"x".repeat(1000));
        fixture.put("/data/logs/system.log.0", "rotated");
        fixture.put(
            "/data/system/platform/power-journal.previous.jsonl",
            "rotated",
        );
        fixture.mkdir("/data/system/platform/fix02-abc");
    };
    disposable();
    // A package left by an earlier cancelled/failed update is replaced first.
    for entry in fs::read_dir(&package.directory).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        copy(
            &fixture,
            &entry.path(),
            &format!("/data/updates/pending/{name}"),
        );
    }
    let old = fixture.path("/data/logs/deepsleep-old");
    io.available(move || if old.exists() { 0 } else { 1 << 40 });
    let (result, _) = answering(&fixture, vec![blkid(), package.check(), queued()], |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert_eq!(result.unwrap()["state"], json!("Queued"));
    // Only as much as needed: the first entry was enough.
    assert!(!fixture.exists("/data/logs/deepsleep-old"));
    assert!(fixture.exists("/data/logs/system.log.0"));
    assert!(
        fixture.json("/data/updates/download.json")["cleaned_bytes"]
            .as_i64()
            .unwrap()
            >= 1000
    );
    // Cancel frees the package at once.
    let (result, _) = answering(
        &fixture,
        vec![core_answer("cancel", None, true, r#"{"state": "Failed"}"#)],
        cancel_update,
    );
    assert_eq!(result.unwrap()["state"], json!("Failed"));
    assert!(!fixture.exists("/data/updates/pending"));
    // Still too little space: everything disposable goes, then a clear refusal that names the total
    // the update needs (the rollback copy counts as free).
    disposable();
    // The kept package of the running release (OTA-50) goes only as the last step.
    for name in ["manifest.json", "manifest.sig", "rootfs.ext4.gz"] {
        copy(
            &fixture,
            &package.directory.join(name),
            &format!("/data/updates/current/{name}"),
        );
    }
    let need = package.bytes() as i128 + raw as i128 / 4 + RESERVE - 5000;
    // Room for the manifest, not for the payloads.
    io.available(|| RESERVE + (1 << 20));
    let (result, _) = answering(&fixture, vec![blkid(), package.check(), queued()], |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert!(matches!(result, Err(Raise::NoSpace(n)) if n == need));
    let failed = fixture.json("/data/updates/download.json");
    assert_eq!(
        (&failed["failure"], &failed["needed_bytes"]),
        (&json!("update_data_space_reserve"), &json!(need as i64))
    );
    for name in [
        "/data/logs/deepsleep-old",
        "/data/logs/system.log.0",
        "/data/system/platform/power-journal.previous.jsonl",
        "/data/system/platform/fix02-abc",
        "/data/updates/current",
    ] {
        assert!(!fixture.exists(name), "{name}");
    }
    for name in kept.iter().chain([&backup]) {
        assert!(fixture.exists(name), "{name}");
    }
    assert!(fixture.root.glob("/data/updates/.incoming-*").is_empty());
}

#[test]
fn health_uses_reborns_verdict_and_ignores_unreadable_songs() {
    // B3: one song that cannot be read must never roll an update back.
    let incomplete = json!({"healthy": true, "graphics": {"available": true}, "uptime_seconds": 40,
        "library": {"error": "scan incomplete; retained existing entries (1 traversal failures)"}});
    assert!(application_healthy(&incomplete));
    let with = |changes: Value| {
        let mut value = incomplete.clone();
        for (k, v) in changes.as_object().unwrap() {
            value[k] = v.clone();
        }
        value
    };
    assert!(!application_healthy(&with(
        json!({"healthy": false, "health_reasons": ["database failed"]})
    )));
    assert!(!application_healthy(&with(json!({"healthy": "yes"}))));
    let older =
        json!({"graphics": {"available": true}, "uptime_seconds": 40, "library": {"error": "x"}});
    assert!(application_healthy(&older));
    let mut early = older.clone();
    early["uptime_seconds"] = json!(3);
    assert!(!application_healthy(&early));
    assert!(!application_healthy(&json!({})));
    assert!(!application_healthy(&Value::Null));
}

#[test]
fn a_download_whose_process_is_gone_shows_as_interrupted() {
    // A user's 8.17 player said "Downloading Update… Keep Wi-Fi on." for a day: the record stayed
    // Staging after the download died, and that page had no way out.
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Staging", "id": ".incoming-x"}),
    );
    fixture.put("/data/updates/.stage.lock", "");
    assert_eq!(
        json!(status(&fixture.root))["download"],
        json!({"schema": 1, "state": "Failed", "failure": "download_interrupted"})
    );
    // A live download (its flock in /proc/locks) is still shown as running.
    let meta = fs::metadata(fixture.path("/data/updates/.stage.lock")).unwrap();
    fixture.put(
        "/proc/locks",
        &format!(
            "1: FLOCK  ADVISORY  WRITE 4242 {:02x}:{:02x}:{} 0 EOF\n",
            libc::major(meta.dev()),
            libc::minor(meta.dev()),
            meta.ino()
        ),
    );
    assert_eq!(
        json!(status(&fixture.root))["download"]["state"],
        json!("Staging")
    );
    // A failed background check never writes the leftover back.
    fixture.put("/proc/locks", "");
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    io.clock(true, true);
    io.now.set(Some(1e9));
    // The check fails (here: no verified Y2DATA; Python patched stage to fail).
    let (result, _) = answering(&fixture, vec![], |root| automatic_check(root, &io));
    assert_eq!(result.unwrap()["result"], json!("failed"));
    assert_ne!(
        fixture.json("/data/updates/download.json")["state"],
        json!("Staging")
    );
}

#[test]
fn confirmed_health_restores_the_health_boot_kernel_settings() {
    // F23: init raises the console level and turns a CPU stall into a panic until health is confirmed.
    let fixture = policy();
    for (name, value) in [
        ("printk", "7"),
        ("panic", "10"),
        ("panic_on_rcu_stall", "1"),
    ] {
        fixture.put(&format!("/proc/sys/kernel/{name}"), &format!("{value}\n"));
    }
    // As init wrote it on the first test build: a raw tab inside the JSON string.
    fixture.put(
        "/run/y2/health-debug.json",
        "{\"printk\":\"3\t4\t1\t7\",\"panic\":\"0\",\"panic_on_rcu_stall\":\"0; reboot\"}\n",
    );
    restore_health_debug(&fixture.root);
    assert_eq!(fixture.read("/proc/sys/kernel/printk"), "3\t4\t1\t7\n");
    // Owner decision 2026-10-28: the running system keeps panic=10, not the command line's 0.
    assert_eq!(fixture.read("/proc/sys/kernel/panic"), "10\n");
    // Not a number list: untouched.
    assert_eq!(fixture.read("/proc/sys/kernel/panic_on_rcu_stall"), "1\n");
    assert!(!fixture.exists("/run/y2/health-debug.json"));
    restore_health_debug(&fixture.root); // nothing saved: nothing to do
}

#[test]
fn battery_gate_needs_charger_or_half_battery() {
    let fixture = policy();
    let power = |battery: Value| {
        fixture.put_json(
            "/run/y2/power.json",
            &json!({"boot_id": "boot-a", "battery": battery}),
        );
    };
    for (battery, allowed) in [
        (json!({"percent": 50, "charging": false}), true),
        (json!({"percent": 49}), false),
        (json!({"percent": 10, "charging": true}), true),
        (json!({"status": "Full"}), true),
        (json!({}), false),
        (json!({"percent": "80"}), false),
    ] {
        power(battery.clone());
        match battery_gate(&fixture.root) {
            Ok(()) => assert!(allowed, "{battery}"),
            Err(error) => {
                assert!(!allowed, "{battery}");
                assert!(error.text().contains("charger_or_half_battery"));
            }
        }
    }
    // A record from an earlier boot is not evidence for this one.
    fixture.put_json(
        "/run/y2/power.json",
        &json!({"boot_id": "old", "battery": {"percent": 90}}),
    );
    assert!(matches!(battery_gate(&fixture.root), Err(Raise::Value(_))));
}

#[test]
fn install_restarts_unless_the_owner_chose_power_off() {
    let fixture = policy();
    assert_eq!(restart_mode(&fixture.root), "reboot");
    fixture.put_json("/data/updates/restart.json", &json!({"mode": "poweroff"}));
    assert_eq!(restart_mode(&fixture.root), "poweroff");
    fixture.put_json("/data/updates/restart.json", &json!({"mode": "anything"}));
    assert_eq!(restart_mode(&fixture.root), "reboot");
}

#[test]
fn channel_override_and_redirect_allowlist() {
    let fixture = policy();
    assert_eq!(channel(&fixture.root).name.as_deref(), Some("stable"));
    fixture.put_json(
        "/data/updates/channel.json",
        &json!({"manifest_url": "https://example.org/x/manifest.json",
                "allowed_redirect_hosts": ["evil.example"]}),
    );
    let value = channel(&fixture.root);
    assert!(
        matches!(value.manifest_url, ManifestUrl::Text(url) if url == "https://example.org/x/manifest.json")
    );
    // Only the shipped list.
    let hosts = value.allowed_redirect_hosts;
    assert_eq!(
        hosts,
        ["github.com", "release-assets.githubusercontent.com"]
    );
    for url in [
        "http://release-assets.githubusercontent.com/a",
        "https://evil.example/a",
        "https://u:p@github.com/a",
        "https://github.com.evil.example/a",
    ] {
        assert!(
            !download::redirect_allowed(&download::join(URL, url), &hosts),
            "{url}"
        );
    }
    let followed = download::join(URL, "https://release-assets.githubusercontent.com/a?sig=1");
    assert_eq!(
        followed,
        "https://release-assets.githubusercontent.com/a?sig=1"
    );
    assert!(download::redirect_allowed(&followed, &hosts));
}

#[test]
fn journal_schemas_and_unpublished_channel() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "PendingHealth"}),
    );
    assert_eq!(
        json!(status(&fixture.root))["state"],
        json!("PendingHealth")
    );
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 3, "state": "Idle"}),
    );
    assert_eq!(
        json!(status(&fixture.root))["failure"],
        json!("journal_unreadable")
    );
    fixture.remove("/data/updates/state.json");
    fixture.put_json(
        "/etc/y2linux/versions.json",
        &json!({"release_version": "v35"}),
    );
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    volume(&fixture);
    io.clock(true, true);
    // Nothing published on the channel yet: the manifest answers 404.
    io.remote(|url| {
        assert_eq!(url, URL);
        Err(Raise::Net(Net::Http {
            code: 404,
            text: "HTTP Error 404: Not Found".into(),
        }))
    });
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert_eq!(result.unwrap()["state"], json!("UpToDate"));
    let checked = fixture.json("/data/updates/download.json");
    assert_eq!(
        (
            &checked["state"],
            &checked["release_version"],
            &checked["published"]
        ),
        (&json!("Checked"), &json!("v35"), &json!(false))
    );
    // A download never treats 404 as success.
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(URL), false, None)
    });
    assert!(matches!(
        result,
        Err(Raise::Net(Net::Http { code: 404, .. }))
    ));
}

#[test]
fn daily_check_is_rate_limited_and_never_shows_a_failed_update() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "old"}),
    );
    io.clock(true, true);
    let package = package(&fixture, "new", 4096);
    // `stage` patched in Python; here the release channel answers (or fails) and the core checks.
    let staged = Rc::new(Cell::new(0));
    let fail = Rc::new(Cell::new(true));
    let (count, failing, directory) = (staged.clone(), fail.clone(), package.directory.clone());
    io.remote(move |url| {
        let name = url.rsplit('/').next().unwrap();
        if name == "manifest.json" {
            count.set(count.get() + 1);
        }
        if failing.get() {
            return Err(Raise::value("HTTP_status"));
        }
        Ok(Stream::File(File::open(directory.join(name)).unwrap()))
    });
    let check = |release: &str| {
        let manifest = package
            .manifest
            .replace("\"new\"", &format!("\"{release}\""));
        vec![
            blkid(),
            core_answer("check-manifest", Some(&incoming()), true, &manifest),
        ]
    };
    let at = |now: f64, release: &str| {
        io.now.set(Some(now));
        answering(&fixture, check(release), |root| automatic_check(root, &io))
            .0
            .unwrap()
    };
    let result = at(1000.0, "new");
    assert_eq!(result["result"], json!("failed"));
    assert_eq!(
        fixture.json("/data/updates/download.json")["release_version"],
        json!("old")
    );
    // A failed check is tried again (the service paces attempts hourly); it used to wait a whole day.
    fail.set(false);
    assert_eq!(at(1000.0 + 3600.0, "new")["release_version"], json!("new"));
    assert_eq!(staged.get(), 2);
    // Within a day of a real check: nothing due, and it says so.
    assert_eq!(at(1000.0 + 7200.0, "new")["reason"], json!("not_due"));
    assert_eq!(
        at(1000.0 + 3600.0 + 86401.0, "new")["release_version"],
        json!("new")
    );
    // A failed record written by ≤ 8.14 kept `time` (ef22a23d): it no longer holds off a day.
    fixture.put_json(
        "/data/updates/last-check.json",
        &json!({"schema": 1, "attempt": 5000, "time": 5000, "result": "failed",
                "failure": "[Errno 11]"}),
    );
    staged.set(0);
    assert_eq!(
        at(5000.0 + 3601.0, "newer")["release_version"],
        json!("newer")
    );
    assert_eq!(staged.get(), 1);
    // Offline: no network call, but the attempt is remembered.
    fixture.put_json("/run/y2/network.json", &json!({"state": "Associating"}));
    staged.set(0);
    assert_eq!(
        at(1000.0 + 3.0 * 86400.0, "new")["reason"],
        json!("offline")
    );
    assert_eq!(staged.get(), 0);
    assert_eq!(
        fixture.json("/data/updates/last-check.json")["attempt"],
        json!(1000.0 + 3.0 * 86400.0)
    );
}

#[test]
fn a_check_waits_for_the_first_ntp_answer_only_while_the_network_is_online() {
    // Beta 9.3.35 player: Wi-Fi joined at 18:34:47, ntpd's first answer came at 18:35:17, and a check
    // at 18:35:13 failed at once with `clock_or_entropy_not_ready_for_TLS` (shown as "Couldn't reach
    // the update server") although the network was Online.
    use y2p_core::clock::{Clock as _, Manual};
    const SECOND: u64 = 1_000_000_000;
    let _serial = serial();
    let waited = |network: &str, ready_after: Option<u32>, wait: f64| {
        let manual = std::sync::Arc::new(Manual::at(100 * SECOND, 100 * SECOND));
        let fixture = policy().with_clock(manual.clone());
        fixture.put_json("/run/y2/network.json", &json!({ "state": network }));
        let mut io = Fake::default();
        io.clock(false, true);
        io.clock_wait = wait;
        io.ready_after.set(ready_after);
        let ready = wait_for_clock(&fixture.root, &io);
        (ready, manual.monotonic() - 100.0)
    };
    // Online, the answer comes after three looks: the check goes on, three seconds later.
    assert_eq!(waited("Online", Some(3), 45.0), (true, 3.0));
    // Online, no answer in time: the old failure, after the wait and not before.
    assert_eq!(waited("Online", None, 10.0), (false, 10.0));
    // No network, no answer can come: at once, as before.
    assert_eq!(waited("Associating", None, 45.0), (false, 0.0));
    // A clock that is ready needs no wait.
    assert_eq!(waited("Online", Some(0), 45.0), (true, 0.0));
}

#[test]
fn a_check_waits_for_wifi_retries_and_keeps_the_offered_release() {
    // A Check for Updates right after a wake (Wi-Fi still reconnecting) failed at once and replaced
    // 'Update Available' with 'Connect to Wi-Fi' (reports 61caa81e/297f1032).
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    fixture.put_json(
        "/etc/y2linux/versions.json",
        &json!({"release_version": "v35"}),
    );
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "v36", "bytes": 1}),
    );
    fixture.put_json("/run/y2/network.json", &json!({"state": "Associating"}));
    io.clock(true, true);
    let opened = Rc::new(Cell::new(0u32));
    let count = opened.clone();
    io.remote(move |_| {
        count.set(count.get() + 1);
        Err(Raise::Net(Net::Url(
            "[Errno -3] Temporary failure in name resolution".into(),
        )))
    });
    let kept = || {
        let value = fixture.json("/data/updates/download.json");
        (value["state"].clone(), value["release_version"].clone())
    };
    // Never online: no request at all, the offered release stays.
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert_eq!(result.err().unwrap().text(), "network_not_online");
    assert_eq!(opened.get(), 0);
    assert_eq!(kept(), (json!("Checked"), json!("v36")));
    // Online, but every lookup fails: three tries, then the error; still offered.
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert!(matches!(result, Err(Raise::Net(Net::Url(_)))));
    assert_eq!(opened.get(), MANIFEST_ATTEMPTS);
    assert_eq!(kept(), (json!("Checked"), json!("v36")));
    assert!(
        fixture.json("/data/updates/download.json")["last_check_failure"]
            .as_str()
            .unwrap()
            .contains("name resolution")
    );
    // A download that fails is still reported as failed.
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(URL), false, None)
    });
    assert!(matches!(result, Err(Raise::Net(Net::Url(_)))));
    assert_eq!(
        fixture.json("/data/updates/download.json")["state"],
        json!("Failed")
    );
}

#[test]
fn records_that_cannot_be_read_are_refused() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    fixture.put_json("/data/updates/channel.json", &json!({"manifest_url": 5}));
    // `update check`: a refusal record before anything is written.
    let reply = run(&fixture.root, "check", None, None, None, None).unwrap();
    assert_eq!(
        (reply.code, reply.stdout.as_str()),
        (
            1,
            r#"{"state":"Failed","failure":"update_channel_unreadable"}"#
        )
    );
    assert!(!fixture.exists("/data/updates/download.json"));
    // The daily check records it as a failed check.
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    io.clock(true, true);
    let record = automatic_check(&fixture.root, &io).ok().unwrap();
    assert_eq!(
        (&record["result"], &record["failure"]),
        (&json!("failed"), &json!("update_channel_unreadable"))
    );
    // A health record whose deadline is no number.
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "PendingHealth"}),
    );
    fixture.put_json(
        "/run/y2/update-health.json",
        &json!({"boot_id": "boot-a", "deadline_monotonic_s": "soon"}),
    );
    let reply = run(&fixture.root, "health-ack", None, None, None, None).unwrap();
    assert_eq!(
        (reply.code, reply.stdout.as_str()),
        (
            1,
            r#"{"state":"Failed","failure":"update_health_record_unreadable"}"#
        )
    );
}

const INDEX_URL: &str = "https://github.com/o/r/releases/latest/download/releases.json";
const RELEASE_URL: &str = "https://github.com/o/r/releases/download/{tag}/manifest.json";

/// The shipped channel with a signed release index (`tools/update/channel.json`).
fn indexed(fixture: &Fixture) {
    fixture.put_json(
        CHANNEL,
        &json!({"schema": 1, "name": "stable", "manifest_url": URL, "index_url": INDEX_URL,
                "release_url": RELEASE_URL,
                "allowed_redirect_hosts": ["github.com", "release-assets.githubusercontent.com"]}),
    );
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
}

/// The core's verdict on a signed index offering `tag` (sequence, manifest hash), with `withdrawn`.
fn index_answer(tag: &str, sequence: i64, sha: &str, withdrawn: &[i64]) -> (Vec<String>, Outcome) {
    let withdrawn: Vec<Value> = withdrawn.iter().map(|s| json!({"sequence": s})).collect();
    core_answer(
        "check-index",
        Some(&incoming()),
        true,
        &json!({"schema": "org.y2linux.release-index/v1", "serial": 7,
                "latest": {"tag": tag, "sequence": sequence, "release_version": "x",
                           "manifest_sha256": sha},
                "withdrawn": withdrawn})
        .to_string(),
    )
}

/// The core's check of the package's manifest, as release `sequence` whose manifest hashes to `sha`.
fn check_as(package: &Package, sequence: i64, sha: &str) -> (Vec<String>, Outcome) {
    let manifest = package
        .manifest
        .replacen('{', &format!("{{\"_manifest_sha256\": \"{sha}\", "), 1)
        .replace("\"sequence\": 1", &format!("\"sequence\": {sequence}"));
    core_answer("check-manifest", Some(&incoming()), true, &manifest)
}

/// A release server with the package's files under every tag and an index file; the URLs asked.
fn serving(io: &mut Fake, package: &Package, index: bool) -> Rc<RefCell<Vec<String>>> {
    let fetched = Rc::new(RefCell::new(Vec::new()));
    let (log, directory) = (fetched.clone(), package.directory.clone());
    io.remote(move |url| {
        log.borrow_mut().push(url.to_owned());
        let name = url.rsplit('/').next().unwrap();
        if name.starts_with("releases.") {
            if !index {
                return Err(Raise::Net(Net::Http {
                    code: 404,
                    text: "HTTP Error 404: Not Found".into(),
                }));
            }
            // The core checks the signature; the platform only carries the bytes.
            return Ok(Stream::File(
                File::open(directory.join("manifest.sig")).unwrap(),
            ));
        }
        Ok(Stream::File(File::open(directory.join(name)).unwrap()))
    });
    fetched
}

const SHA_1: &str = "1111111111111111111111111111111111111111111111111111111111111111";
const SHA_2: &str = "2222222222222222222222222222222222222222222222222222222222222222";

#[test]
fn a_check_takes_the_release_the_signed_index_names_from_its_tag() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let urls = serving(&mut io, &package, true);
    let answers = vec![
        blkid(),
        index_answer("baseline-2", 2, SHA_2, &[]),
        check_as(&package, 2, SHA_2),
    ];
    let (result, calls) = answering(&fixture, answers, |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert_eq!(result.unwrap()["sequence"], json!(2));
    assert!(asked(&calls, "check-index"));
    assert_eq!(
        *urls.borrow(),
        [
            "https://github.com/o/r/releases/latest/download/releases.json",
            "https://github.com/o/r/releases/latest/download/releases.sig",
            "https://github.com/o/r/releases/download/baseline-2/manifest.json",
            "https://github.com/o/r/releases/download/baseline-2/manifest.sig",
        ]
    );
    let offered = fixture.json("/data/updates/download.json");
    assert_eq!(
        (
            &offered["tag"],
            &offered["manifest_sha256"],
            &offered["sequence"]
        ),
        (&json!("baseline-2"), &json!(SHA_2), &json!(2))
    );
    assert!(
        !fixture.exists(&incoming()),
        "the index went with the check"
    );
}

#[test]
fn update_now_installs_the_release_it_showed_even_when_a_newer_one_is_out() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let urls = serving(&mut io, &package, true);
    // The page showed sequence 1 from baseline-1; since then baseline-2 came out.
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "test-v1", "sequence": 1,
                "tag": "baseline-1", "manifest_sha256": SHA_1, "download_bytes": 1}),
    );
    let answers = vec![
        blkid(),
        index_answer("baseline-2", 2, SHA_2, &[]),
        check_as(&package, 1, SHA_1),
        queued(),
    ];
    let (result, calls) = answering(&fixture, answers, |root| {
        stage(root, &io, None, Some(URL), false, Some(1))
    });
    assert_eq!(result.unwrap()["state"], json!("Queued"));
    assert!(asked(&calls, "queue"));
    let release: Vec<String> = urls
        .borrow()
        .iter()
        .filter(|u| !u.contains("/latest/"))
        .cloned()
        .collect();
    assert!(!release.is_empty());
    assert!(
        release.iter().all(|u| u.contains("/download/baseline-1/")),
        "every file from the tag shown: {release:?}"
    );
}

#[test]
fn a_withdrawn_release_is_never_downloaded_and_the_page_offers_the_current_one() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    serving(&mut io, &package, true);
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "test-v2", "sequence": 2,
                "tag": "baseline-2", "manifest_sha256": SHA_2, "download_bytes": 1}),
    );
    // baseline-2 was withdrawn; the index offers baseline-1 again.
    let answers = vec![
        blkid(),
        index_answer("baseline-1", 1, SHA_1, &[2]),
        check_as(&package, 1, SHA_1),
        queued(),
    ];
    let (result, calls) = answering(&fixture, answers, |root| {
        stage(root, &io, None, Some(URL), false, Some(2))
    });
    assert_eq!(result.err().unwrap().text(), RELEASE_WITHDRAWN);
    assert!(!asked(&calls, "queue"));
    assert!(!fixture.exists(PROGRESS), "no download started");
    let offered = fixture.json("/data/updates/download.json");
    assert_eq!(
        (&offered["state"], &offered["tag"], &offered["sequence"]),
        (&json!("Checked"), &json!("baseline-1"), &json!(1))
    );
}

#[test]
fn a_tag_serving_another_manifest_than_the_index_pins_is_refused() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    serving(&mut io, &package, true);
    let answers = vec![
        blkid(),
        index_answer("baseline-2", 2, SHA_2, &[]),
        check_as(&package, 2, SHA_1),
    ];
    let (result, _) = answering(&fixture, answers, |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert_eq!(result.err().unwrap().text(), INDEX_MISMATCH);
    assert!(fixture.root.glob("/data/updates/.incoming-*").is_empty());
}

#[test]
fn a_channel_without_an_index_yet_reads_its_manifest_as_before() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let urls = serving(&mut io, &package, false);
    let (result, calls) = answering(&fixture, vec![blkid(), package.check()], |root| {
        stage(root, &io, None, Some(URL), true, None)
    });
    assert_eq!(result.unwrap()["sequence"], json!(1));
    assert!(!asked(&calls, "check-index"));
    assert_eq!(
        urls.borrow().last().map(String::as_str),
        Some("https://github.com/o/r/releases/latest/download/manifest.sig")
    );
    let offered = fixture.json("/data/updates/download.json");
    assert!(offered.get("tag").is_none());
}

// ---- attacks: each names what the owner is entitled to -------------------------------------------

/// A body that never ends, a byte at a time (a throttled or hostile network).
fn trickle() -> Stream {
    let child = std::process::Command::new("/bin/sh")
        .args(["-c", "while printf x; do sleep 0.05; done"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    Stream::Http(Response::of(child))
}

#[test]
fn a_trickling_server_never_holds_a_download_past_its_deadline() {
    let fixture = policy();
    let destination = fixture.path("/data/updates/manifest.json");
    let (done, ended) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let result = copy_stream(
            &Player,
            &mut trickle(),
            &destination,
            16384,
            None,
            Limit::Whole(0.5),
            false,
            |_| {},
        );
        let _ = done.send(result.err().map(|e| e.text()));
    });
    let answer = ended.recv_timeout(Duration::from_secs(10));
    assert_eq!(
        answer
            .expect("a 0.5 s deadline still runs after 10 s")
            .as_deref(),
        Some("download_deadline")
    );
}

/// What `copy_stream` makes of an endless byte every 50 ms, up to `size` bytes.
fn trickled(limit: Limit, size: i64) -> Result<(i64, String)> {
    let fixture = policy();
    copy_stream(
        &Player,
        &mut trickle(),
        &fixture.path("/data/updates/rootfs.ext4.gz"),
        size,
        None,
        limit,
        true,
        |_| {},
    )
}

#[test]
fn a_slow_download_that_moves_goes_on_and_one_that_hardly_moves_ends() {
    let _serial = serial();
    let started = std::time::Instant::now();
    // Four bytes in 0.6 s: 20 bytes take longer than one limit, so only progress can renew it.
    let slow = trickled(Limit::Progress(0.6, 4), 20);
    assert_eq!(slow.err().unwrap().text(), "download_size_limit");
    assert!(started.elapsed() > Duration::from_millis(600));
    let stalled = trickled(Limit::Progress(0.3, 1000), 5000);
    assert_eq!(stalled.err().unwrap().text(), "download_deadline");
}

#[test]
fn the_owner_can_stop_a_slow_download() {
    let _serial = serial();
    CANCELLED.store(false, Ordering::SeqCst);
    let stop = std::thread::spawn(|| {
        std::thread::sleep(Duration::from_millis(200));
        CANCELLED.store(true, Ordering::SeqCst);
    });
    let stopped = trickled(Limit::Progress(5.0, 4), 5000);
    stop.join().unwrap();
    CANCELLED.store(false, Ordering::SeqCst);
    assert!(stopped.err().unwrap().cancelled());
}

#[test]
fn a_check_on_a_full_player_keeps_the_offered_release() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked", "release_version": "v36", "sequence": 36}),
    );
    let source = package(&fixture, "v36", 4096).path();
    io.available(|| 0);
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, Some(&source), None, true, None)
    });
    assert_eq!(result.err().unwrap().text(), "update_data_space_reserve");
    let shown = fixture.json("/data/updates/download.json");
    assert_eq!(shown["release_version"], json!("v36"), "{shown}");
}

#[test]
fn a_check_while_an_update_is_queued_keeps_its_verified_record() {
    let _serial = serial();
    let io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let source = package(&fixture, "v36", 4096).path();
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "Queued"}),
    );
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Verified", "release_version": "v36", "bytes": 5700}),
    );
    fixture.put("/data/updates/pending/manifest.json", "{}");
    for check in [true, false] {
        let (result, _) = answering(&fixture, vec![blkid()], |root| {
            stage(root, &io, Some(&source), None, check, None)
        });
        assert_eq!(result.err().unwrap().text(), "update_already_pending");
        assert!(fixture.exists("/data/updates/pending/manifest.json"));
        let shown = fixture.json("/data/updates/download.json");
        assert_eq!(shown["state"], json!("Verified"), "{shown}");
    }
}

#[test]
fn a_power_cut_at_any_step_of_a_download_leaves_the_next_one_working() {
    let _serial = serial();
    let io = Fake::default();
    let staging = json!({"schema": 1, "state": "Staging", "id": incoming()});
    let steps: [(&str, Vec<String>); 5] = [
        ("directory made", vec![]),
        (
            "manifest half read",
            vec![format!("{}/manifest.json", incoming())],
        ),
        (
            "payload half read",
            vec![
                format!("{}/manifest.json", incoming()),
                format!("{}/manifest.sig", incoming()),
                format!("{}/rootfs.ext4.gz", incoming()),
            ],
        ),
        ("index read", vec![format!("{}/releases.json", incoming())]),
        (
            "renamed, not queued",
            vec!["/data/updates/pending/rootfs.ext4.gz".into()],
        ),
    ];
    for (step, files) in steps {
        let fixture = policy();
        volume(&fixture);
        let package = package(&fixture, "test-v1", 4096);
        let source = package.path();
        fixture.mkdir(&incoming());
        for file in &files {
            fixture.put(file, "half");
        }
        fixture.put_json("/data/updates/download.json", &staging);
        fixture.put("/data/updates/.stage.lock", "");
        assert_eq!(
            json!(status(&fixture.root))["download"]["failure"],
            json!("download_interrupted"),
            "{step}"
        );
        let answers = vec![blkid(), package.check(), queued()];
        let (result, _) = answering(&fixture, answers, |root| {
            stage(root, &io, Some(&source), None, false, None)
        });
        assert_eq!(result.unwrap()["state"], json!("Queued"), "{step}");
        assert_eq!(
            fs::metadata(fixture.path("/data/updates/pending/rootfs.ext4.gz"))
                .unwrap()
                .len(),
            3000,
            "{step}"
        );
        assert!(fixture.root.glob("/data/updates/.incoming-*").is_empty());
    }
}

#[test]
fn a_package_changed_between_check_and_copy_is_never_queued() {
    // Longer, shorter, another file of the same size, a captive portal's page, an empty file.
    let _serial = serial();
    let io = Fake::default();
    for (body, failure) in [
        (vec![0u8; 3001], "download_size_limit"),
        (vec![0u8; 2999], "incomplete_download"),
        (vec![0u8; 3000], "download_hash_mismatch"),
        (b"<html>Welcome</html>".to_vec(), "incomplete_download"),
        (Vec::new(), "incomplete_download"),
    ] {
        let fixture = policy();
        volume(&fixture);
        let package = package(&fixture, "test-v1", 4096);
        fs::write(package.directory.join("rootfs.ext4.gz"), body).unwrap();
        let source = package.path();
        let answers = vec![blkid(), package.check(), queued()];
        let (result, calls) = answering(&fixture, answers, |root| {
            stage(root, &io, Some(&source), None, false, None)
        });
        assert_eq!(result.err().unwrap().text(), failure);
        assert!(!asked(&calls, "queue"));
        assert!(!fixture.exists("/data/updates/pending"));
    }
}

#[test]
fn a_local_package_of_links_or_folders_is_refused() {
    let _serial = serial();
    let io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let package = package(&fixture, "test-v1", 4096);
    let source = package.path();
    let rootfs = package.directory.join("rootfs.ext4.gz");
    fs::rename(&rootfs, package.directory.join("other")).unwrap();
    std::os::unix::fs::symlink("other", &rootfs).unwrap();
    let answers = || vec![blkid(), package.check(), queued()];
    let (result, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert!(result.is_err() && !asked(&calls, "queue"));
    fs::remove_file(&rootfs).unwrap();
    fs::create_dir(&rootfs).unwrap();
    let (result, calls) = answering(&fixture, answers(), |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert_eq!(
        result.err().unwrap().text(),
        "local_package_regular_files_required"
    );
    assert!(!asked(&calls, "queue"));
}

#[test]
fn a_clock_set_back_by_years_never_stops_the_daily_check() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    fixture.put_json(
        "/data/updates/last-check.json",
        &json!({"schema": 1, "attempt": 9e9, "time": 9e9, "result": "checked"}),
    );
    io.clock(true, true);
    io.now.set(Some(1.8e9));
    let package = package(&fixture, "new", 4096);
    serving(&mut io, &package, false);
    let answers = vec![blkid(), package.check()];
    let (result, _) = answering(&fixture, answers, |root| automatic_check(root, &io));
    assert_eq!(result.unwrap()["result"], json!("checked"));
}

/// The channel this fork ships names no release server: the daily check never leaves the player.
#[test]
fn the_shipped_channel_asks_nobody() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let asked = Rc::new(Cell::new(false));
    let seen = asked.clone();
    io.remote(move |_| {
        seen.set(true);
        Err(Raise::value("asked"))
    });
    let fixture = policy();
    volume(&fixture);
    fixture.put(
        CHANNEL,
        include_str!("../../../../../../tools/update/channel.json"),
    );
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    let answer = automatic_check(&fixture.root, &io).ok().unwrap();
    assert_eq!(answer["reason"], json!("no_channel"), "{answer}");
    assert!(!asked.get() && !fixture.exists("/data/updates/download.json"));
}

#[test]
fn an_update_short_of_space_keeps_the_players_log_folder() {
    let _serial = serial();
    let mut io = Fake::default();
    let fixture = policy();
    volume(&fixture);
    let package = package(&fixture, "test-v1", 8 * 1024 * 1024);
    let source = package.path();
    let kept = "/data/logs/player/startup-last.jsonl";
    fixture.put(kept, "why");
    fixture.put("/data/logs/players", "x");
    fixture.put("/data/logs/other/player", "x");
    io.available(|| RESERVE + (1 << 20));
    let (result, _) = answering(&fixture, vec![blkid(), package.check(), queued()], |root| {
        stage(root, &io, Some(&source), None, false, None)
    });
    assert!(matches!(result, Err(Raise::NoSpace(_))));
    assert!(!fixture.exists("/data/logs/players"));
    assert!(!fixture.exists("/data/logs/other"));
    assert_eq!(fixture.read(kept), "why");
}

/// A source whose index is gone is not read without it: withdrawals and the pinned hash would not
/// count. Only one that never had an index is, which is upstream before its first.
#[test]
fn a_source_that_has_an_index_is_not_read_without_it() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let upstream = "release-index-upstream-key.json";
    for (source, record, gone, goes_on) in [
        ("own", None, "releases.json", false),
        ("own", None, "releases.sig", false),
        ("upstream", None, "releases.json", true),
        ("upstream", None, "releases.sig", false),
        ("upstream", Some(upstream), "releases.json", false),
        // Another key's record says nothing about this source.
        (
            "upstream",
            Some("release-index.json"),
            "releases.json",
            true,
        ),
        // One channel without a key is upstream's.
        ("one", None, "releases.json", true),
        ("one", Some("release-index.json"), "releases.json", false),
    ] {
        for check in [true, false] {
            let fixture = policy();
            let mut url =
                format!("https://github.com/{source}/r/releases/latest/download/manifest.json");
            if source == "one" {
                indexed(&fixture);
                url = URL.into();
            } else {
                two_sources(&fixture);
                fixture.put_json("/data/updates/source.json", &json!({"id": source}));
            }
            fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
            volume(&fixture);
            if let Some(name) = record {
                fixture.put_json(
                    &format!("/data/updates/{name}"),
                    &json!({"schema": 1, "serial": 5}),
                );
            }
            fixture.put_json(
                "/data/updates/download.json",
                &json!({"schema": 1, "state": "Checked", "sequence": 1, "tag": "baseline-1",
                        "release_version": "test-v1", "manifest_sha256": SHA_1}),
            );
            let package = package(&fixture, "test-v1", 4096);
            let directory = package.directory.clone();
            let key = format!("{{\"key_id\": \"{source}-key\", ");
            let named = package.manifest.replacen('{', &key, 1);
            fs::write(directory.join("manifest.json"), named).unwrap();
            fs::write(directory.join("releases.json"), format!("{key}\"a\": 1}}")).unwrap();
            let asked_for = Rc::new(RefCell::new(Vec::new()));
            let log = asked_for.clone();
            io.remote(move |url| {
                let name = url.rsplit('/').next().unwrap();
                log.borrow_mut().push(name.to_owned());
                if name == gone {
                    return Err(Raise::Net(Net::Http {
                        code: 404,
                        text: "HTTP Error 404: Not Found".into(),
                    }));
                }
                Ok(Stream::File(File::open(directory.join(name)).unwrap()))
            });
            let answers = vec![blkid(), package.check(), queued()];
            let (result, calls) = answering(&fixture, answers, |root| {
                stage(root, &io, None, Some(&url), check, (!check).then_some(1))
            });
            let case = format!("{source} {record:?} {gone} {check}");
            let why = result.err().map(|e| e.text());
            assert_eq!(
                why.as_deref(),
                (!goes_on).then_some(INDEX_MISSING),
                "{case}"
            );
            let fetched = asked_for.borrow().iter().any(|n| n == "manifest.json");
            assert_eq!(fetched, goes_on, "{case}");
            assert_eq!(asked(&calls, "queue"), goes_on && !check, "{case}");
            if !goes_on {
                // The offer of before may be the withdrawn one: it does not stand any longer.
                let record = fixture.json("/data/updates/download.json");
                assert_eq!(
                    record,
                    json!({"schema": 1, "state": "Failed", "failure": INDEX_MISSING}),
                    "{case}"
                );
            }
        }
    }
}

/// A list that says the source always has an index but not where is no way around it.
#[test]
fn a_source_that_needs_an_index_and_names_none_is_refused() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    io.remote(|url| panic!("{url}"));
    let fixture = policy();
    two_sources(&fixture);
    let list = fixture.read(CHANNEL).replace("index_url", "no_url");
    fixture.put(CHANNEL, &list);
    fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
    volume(&fixture);
    let url = "https://github.com/own/r/releases/latest/download/manifest.json";
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage(root, &io, None, Some(url), true, None)
    });
    assert_eq!(result.unwrap_err().text(), INDEX_MISSING);
}

/// Over the network a yes to a loss belongs to one release; the computer's own package is one.
#[test]
fn a_yes_to_a_loss_without_a_release_is_refused_over_the_network() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    io.remote(|url| panic!("{url}"));
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    let approval = Approval {
        sequence: None,
        accept_loss: true,
    };
    let (result, _) = answering(&fixture, vec![blkid()], |root| {
        stage_with(root, &io, None, Some(URL), false, approval)
    });
    assert_eq!(result.unwrap_err().text(), "update_loss_without_sequence");
}

/// An image that names two sources, as the fork's: its own first, upstream as the choice.
fn two_sources(fixture: &Fixture) {
    let place = |id: &str, one_way: bool| {
        json!({"id": id, "title": id.to_uppercase(), "one_way": one_way, "needs_index": !one_way,
               "key_id": format!("{id}-key"),
               "manifest_url": format!("https://github.com/{id}/r/releases/latest/download/manifest.json"),
               "index_url": format!("https://github.com/{id}/r/releases/latest/download/releases.json"),
               "release_url": format!("https://github.com/{id}/r/releases/download/{{tag}}/manifest.json")})
    };
    fixture.put_json(
        CHANNEL,
        &json!({"schema": 1, "sources": [place("own", false), place("upstream", true)],
                "allowed_redirect_hosts": ["github.com"]}),
    );
}

fn chosen(root: &Root) -> (String, String, String) {
    let channel = channel(root);
    let ManifestUrl::Text(manifest) = channel.manifest_url else {
        panic!("no manifest")
    };
    let index = channel.index.expect("an index");
    assert_eq!(channel.allowed_redirect_hosts, ["github.com"]);
    (channel.name.unwrap(), manifest, index.base().unwrap())
}

#[test]
fn updates_come_from_the_first_source_until_another_is_chosen() {
    let _serial = serial();
    let fixture = policy();
    two_sources(&fixture);
    let root = &fixture.root;
    let at = |id: &str| {
        let base = format!("https://github.com/{id}/r/releases/latest/download/");
        (id.to_owned(), format!("{base}manifest.json"), base)
    };
    assert_eq!(chosen(root), at("own"));
    for (id, code) in [("upstream", 0), ("own", 0), ("upstream", 0), ("nobody", 1)] {
        fixture.put_json(
            "/data/updates/download.json",
            &json!({"schema": 1, "state": "Checked"}),
        );
        fixture.put_json(
            "/data/updates/last-check.json",
            &json!({"schema": 1, "result": "checked"}),
        );
        let reply = run(root, "source", None, None, None, Some(id)).unwrap();
        assert_eq!(reply.code, code, "{id}: {}", reply.stdout);
        // What the other source offered is not offered as this one's.
        assert_eq!(
            fixture.path("/data/updates/download.json").exists(),
            code == 1
        );
        assert_eq!(
            fixture.path("/data/updates/last-check.json").exists(),
            code == 1
        );
    }
    assert_eq!(chosen(root), at("upstream"));
    let shown = serde_json::to_value(status(root)).unwrap();
    assert_eq!(
        shown["sources"],
        json!([{"id": "own", "title": "OWN", "chosen": false, "one_way": false},
               {"id": "upstream", "title": "UPSTREAM", "chosen": true, "one_way": true}])
    );
    // The same one again forgets nothing.
    fixture.put_json(
        "/data/updates/download.json",
        &json!({"schema": 1, "state": "Checked"}),
    );
    run(root, "source", None, None, None, Some("upstream")).unwrap();
    assert!(fixture.path("/data/updates/download.json").exists());
    // A choice this image does not name (or cannot read) is the first source.
    for choice in [r#"{"id": "gone"}"#, r#"{"id": 5}"#, "{"] {
        fixture.put("/data/updates/source.json", choice);
        assert_eq!(chosen(root), at("own"), "{choice}");
    }
    assert_eq!(channel(root).key_id.as_deref(), Some("own-key"));
    // The owner's own manifest still wins, without an index and signed by any key the image trusts.
    fixture.put_json("/data/updates/channel.json", &json!({"manifest_url": URL}));
    assert!(channel(root).index.is_none() && channel(root).key_id.is_none());
}

#[test]
fn a_source_without_a_key_is_no_channel() {
    let fixture = policy();
    two_sources(&fixture);
    let shipped = fixture.read(CHANNEL).replace("upstream-key", "");
    let without = shipped.replace("\"key_id\":\"\"", "\"key\":\"\"");
    assert_ne!(shipped, without);
    fixture.put(CHANNEL, &without);
    assert!(!channel(&fixture.root).manifest_url.set());
}

/// Each source may only serve what its own key signed, although the image trusts both keys.
#[test]
fn what_another_sources_key_signed_is_refused() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    for (source, index_key, manifest_key, taken) in [
        ("own", Some("own-key"), "own-key", true),
        ("own", Some("own-key"), "upstream-key", false),
        ("own", Some("upstream-key"), "upstream-key", false),
        ("upstream", None, "own-key", false),
        ("upstream", None, "upstream-key", true),
    ] {
        let fixture = policy();
        two_sources(&fixture);
        fixture.put_json("/data/updates/source.json", &json!({"id": source}));
        fixture.put_json("/run/y2/network.json", &json!({"state": "Online"}));
        volume(&fixture);
        let package = package(&fixture, "test-v1", 4096);
        let directory = package.directory.clone();
        let index = index_key.map(|key| format!("{{\"key_id\": \"{key}\"}}"));
        fs::write(
            directory.join("releases.json"),
            index.clone().unwrap_or_default(),
        )
        .unwrap();
        let named =
            package
                .manifest
                .replacen('{', &format!("{{\"key_id\": \"{manifest_key}\", "), 1);
        fs::write(directory.join("manifest.json"), named).unwrap();
        io.remote(move |url| {
            let name = url.rsplit('/').next().unwrap();
            if name.starts_with("releases.") && index.is_none() {
                return Err(Raise::Net(Net::Http {
                    code: 404,
                    text: "HTTP Error 404: Not Found".into(),
                }));
            }
            let name = name.replace("releases.sig", "manifest.sig");
            Ok(Stream::File(File::open(directory.join(name)).unwrap()))
        });
        let answers = vec![
            blkid(),
            index_answer("baseline-2", 2, SHA_2, &[]),
            check_as(&package, 2, SHA_2),
        ];
        let url = format!("https://github.com/{source}/r/releases/latest/download/manifest.json");
        let (result, calls) = answering(&fixture, answers, |root| {
            stage(root, &io, None, Some(&url), true, None)
        });
        let why = result.err().map(|e| e.text());
        assert_eq!(why.as_deref(), (!taken).then_some(OTHER_KEY));
        // Refused before the core read it, so nothing of it is remembered either.
        assert_eq!(asked(&calls, "check-index"), index_key == Some("own-key"));
        assert_eq!(asked(&calls, "check-manifest"), taken);
    }
}

#[test]
fn the_source_stays_while_an_update_runs_or_waits() {
    let _serial = serial();
    let fixture = policy();
    two_sources(&fixture);
    let root = &fixture.root;
    let refused = |why: &str| {
        let reply = run(root, "source", None, None, None, Some("upstream")).unwrap();
        assert!(
            reply.code == 1 && reply.stdout.contains(why),
            "{}",
            reply.stdout
        );
        assert_eq!(chosen(root).0, "own");
    };
    let lock = stage_lock(&fixture.path("/data/updates")).unwrap();
    refused(IN_PROGRESS);
    drop(lock);
    fixture.put_json(
        "/data/updates/state.json",
        &json!({"schema": 2, "state": "Queued"}),
    );
    refused("update_pending");
}

#[test]
fn an_image_with_one_channel_shows_no_choice() {
    let fixture = policy();
    let shown = serde_json::to_value(status(&fixture.root)).unwrap();
    assert!(shown.get("sources").is_none());
    let reply = run(&fixture.root, "source", None, None, None, Some("stable")).unwrap();
    assert!(reply.stdout.contains("update_source_unknown"));
}

/// Nobody is asked for releases day by day until the owner said yes to it; by hand it always works.
#[test]
fn the_daily_check_is_off_until_the_owner_says_yes() {
    let _serial = serial();
    let mut io = Fake::default();
    io.clock(true, true);
    let fixture = policy();
    indexed(&fixture);
    volume(&fixture);
    fixture.remove(DAILY_CHECK);
    let package = package(&fixture, "test-v1", 4096);
    let urls = serving(&mut io, &package, false);
    let root = &fixture.root;
    let shown = || serde_json::to_value(status(root)).unwrap()["daily_check"].clone();
    let set = |action: &str| run(root, action, None, None, None, None).unwrap();
    let asks = |by_hand: bool| {
        fixture.remove("/data/updates/last-check.json");
        urls.borrow_mut().clear();
        let answers = vec![blkid(), package.check()];
        let (result, _) = answering(&fixture, answers, |root| {
            if by_hand {
                stage(root, &io, None, Some(URL), true, None)
            } else {
                automatic_check(root, &io)
            }
        });
        let off = result.unwrap()["reason"] == json!("off");
        assert_eq!(off, urls.borrow().is_empty());
        !off
    };
    // As shipped, and with a record that does not read or names no yes.
    for record in ["", "{", r#"{"on": true}"#, r#"{"on": 1, "agreed": true}"#] {
        fixture.put(DAILY_CHECK, record);
        assert!(!asks(false), "{record}");
        assert!(shown().is_null());
    }
    let refused = set("daily-on");
    assert!(refused.code == 1 && refused.stdout.contains("update_daily_needs_yes"));
    assert_eq!(set("daily-off").code, 0);
    assert!(shown().is_null() && !asks(false) && asks(true));
    assert_eq!(set("daily-yes").code, 0);
    assert_eq!(shown(), json!({"on": true, "agreed": true}));
    assert!(asks(false));
    // The yes is kept: off and on again asks nothing more.
    assert_eq!(set("daily-off").code, 0);
    assert_eq!(shown(), json!({"on": false, "agreed": true}));
    assert!(!asks(false) && asks(true));
    assert_eq!(set("daily-on").code, 0);
    assert!(asks(false));
}

/// What a release lacks of this image's private parts is lost only with the owner's word, and named;
/// what counts is the signed list, not the edition.
#[test]
fn private_parts_are_given_up_only_with_the_owners_word() {
    let _serial = serial();
    let io = Fake::default();
    let every = [
        ("launcher", "/usr/sbin/mogrix-appd"),
        ("aptx", "/usr/lib/libfreeaptx.so.0"),
        ("lastfm", "/usr/share/reborn/lastfm-api.json"),
        ("reports", "/usr/share/y2linux/report-upload.json"),
        ("sync", "/usr/bin/ponticello-pull"),
    ];
    let all = json!(["launcher", "aptx", "lastfm", "reports", "sync"]);
    let but_launcher = json!(["aptx", "lastfm", "reports", "sync"]);
    let but_sync = json!(["launcher", "aptx", "lastfm", "reports"]);
    let private = json!("private");
    for (has, edition, carries, loses) in [
        // Private without the launcher over one with it.
        (5, &private, &but_launcher, json!(["launcher"])),
        (5, &private, &but_sync, json!(["sync"])),
        (5, &private, &all, json!(null)),
        (3, &private, &but_launcher, json!(["launcher"])),
        // Without a list, or with one that is none: nothing is carried.
        (5, &private, &json!(null), all.clone()),
        (5, &json!(null), &json!("launcher"), all.clone()),
        (5, &json!("public"), &json!([]), all.clone()),
        (0, &json!("public"), &json!([]), json!(null)),
        (0, &json!(null), &json!(null), json!(null)),
    ] {
        for accept_loss in [false, true] {
            let fixture = policy();
            volume(&fixture);
            for (_, path) in &every[..has] {
                fixture.put(path, "x");
            }
            let mut package = package(&fixture, "test-v1", 4096);
            let mut manifest: Value = serde_json::from_str(&package.manifest).unwrap();
            manifest["edition"] = edition.clone();
            manifest["carries"] = carries.clone();
            package.manifest = manifest.to_string();
            let approval = Approval {
                sequence: None,
                accept_loss,
            };
            let directory = package.path();
            let answers = vec![blkid(), package.check(), queued()];
            let (result, calls) = answering(&fixture, answers, |root| {
                stage_with(root, &io, Some(&directory), None, false, approval)
            });
            let refused = !loses.is_null() && !accept_loss;
            let why = result.err().map(|e| e.text());
            assert_eq!(why.as_deref(), refused.then_some(LOSES_PARTS), "{carries}");
            assert_eq!(asked(&calls, "queue"), !refused);
            let record = fixture.json("/data/updates/download.json");
            if refused {
                assert_eq!(record["state"], json!("Checked"));
                assert_eq!(record["loses"], loses);
                assert!(!fixture.exists(&incoming()) && !fixture.exists("/data/updates/pending"));
            }
        }
    }
}

/// The kept previous system comes back whatever it lacks: the question belongs to `stage` alone.
#[test]
fn going_back_never_asks_about_private_parts() {
    let _serial = serial();
    let fixture = policy();
    for path in ["/usr/sbin/mogrix-appd", "/usr/lib/libfreeaptx.so.0"] {
        fixture.put(path, "x");
    }
    fixture.put_json(
        "/run/y2/power.json",
        &json!({"boot_id": "boot-a", "battery": {"percent": 90}}),
    );
    fixture.put_json(
        "/data/updates/current/manifest.json",
        &json!({"carries": []}),
    );
    let answers = vec![
        core_answer(
            "rollback",
            Some("owner"),
            true,
            r#"{"state": "RollbackPending"}"#,
        ),
        core_answer("prepare", None, true, "{}"),
    ];
    let (result, calls) = answering(&fixture, answers, |root| apply(root, true));
    assert!(asked(&calls, "rollback") && asked(&calls, "prepare"));
    // Only the restart is left, and no power daemon runs here.
    assert_ne!(result.unwrap_err().text(), LOSES_PARTS);
}
