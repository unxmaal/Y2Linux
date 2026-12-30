//! The product sleep's gates: what must hold before a product sleep is acknowledged (`sleep
//! request`), again under the inherited lock (the helper) and before each kernel entry. This file
//! reads the facts and acts; `rules` decides; the journal keeps both. The low-battery thresholds are
//! the power daemon's own (`power::policy::load_policy`).
// SPDX-License-Identifier: GPL-2.0-only
use super::{
    guard, journal, pattern,
    rules::{self, Admission, Battery, Facts, GuardStep, Lease, Leases, Operation, Thresholds},
    E,
};
use crate::commands::power::published::PowerState;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::{path::Path, sync::OnceLock};
use y2p_core::{
    lenient::{self, BootId},
    root::read,
    suspend_text::{field, fields, split, splitlines, Regex},
    Root,
};

// A kernel refusal before any task froze leaves nothing unproven; the next request waits this long
// instead of the image being quarantined.
pub const RETRY: &str = "/run/y2/product-sleep-retry.json";
const PREPARE_RETRY_SECONDS: u64 = 120;
// Stage marks of a kernel attempt that ended before freezing tasks: only the PM_SUSPEND_PREPARE
// notifiers and the filesystem sync ran, no device callback.
const PRE_FREEZE_MARKS: [&str; 5] = [
    "HELPER_REQUEST",
    "SUSPEND_REQUEST",
    "BACKSTOP_STARTED",
    "FILESYSTEM_SYNCED",
    "EXIT",
];
pub fn spm_state(root: &Root) -> Map<String, Value> {
    let paths = root.glob("/sys/bus/platform/devices/10006000*/state");
    if paths.len() != 1 {
        return Map::new();
    }
    fields(read(&paths[0], y2p_core::root::READ_LIMIT).as_deref())
}

/// product-sleep-retry.json as read back.
#[derive(Deserialize, Default)]
#[serde(default)]
struct RetryRead {
    boot_id: BootId,
    #[serde(deserialize_with = "lenient::count")]
    not_before_ns: Option<u64>,
}

/// A record's `state` alone (shutdown.json).
#[derive(Deserialize, Default)]
#[serde(default)]
struct StateRead {
    #[serde(deserialize_with = "lenient::text")]
    state: Option<String>,
}

/// What a gate looks at, in this order; each is read only once the ones before it admit.
#[derive(Clone, Copy)]
pub enum Section {
    Admission,
    Battery,
    /// With the kernel's workload leases or without.
    Operation {
        leases: bool,
    },
}

/// `sleep request`, before it is acknowledged.
pub fn request(root: &Root) -> Result<(), E> {
    gate(root, "request", &[Section::Admission, Section::Battery])
}

/// The helper, before it prepares.
pub fn helper(root: &Root) -> Result<(), E> {
    let sections = [
        Section::Admission,
        Section::Battery,
        Section::Operation { leases: false },
    ];
    gate(root, "helper", &sections)
}

/// The helper, before each kernel entry.
pub fn entry(root: &Root) -> Result<(), E> {
    let sections = [Section::Battery, Section::Operation { leases: true }];
    gate(root, "entry", &sections)
}

/// Read, decide, act on the guard and keep the decision in the journal.
pub fn gate(root: &Root, name: &str, sections: &[Section]) -> Result<(), E> {
    let mut facts = Facts::default();
    let mut decision = rules::Decision::default();
    let mut acted = Ok(());
    for section in sections {
        match *section {
            Section::Admission => facts.admission = Some(admission_facts(root)),
            Section::Battery => facts.battery = Some(battery_facts(root)),
            Section::Operation { leases } => facts.operation = Some(operation_facts(root, leases)),
        }
        decision = rules::decide(&facts);
        if matches!(section, Section::Admission) {
            acted = match decision.guard {
                GuardStep::Keep => Ok(()),
                GuardStep::Clear => guard::clear(root),
                // Without the record the refusal stands and the wait starts at a later request.
                GuardStep::StartWait => guard::start_wait(root).or(Ok(())),
            };
        }
        if decision.refused.is_some() || acted.is_err() {
            break;
        }
    }
    journal::decision(root, name, &facts, &decision);
    acted?;
    decision
        .refused
        .map_or(Ok(()), |reason| Err(E::refused(reason)))
}

fn admission_facts(root: &Root) -> Admission {
    let own = |map: &Map<String, Value>, name: &str| field(map, name).map(str::to_owned);
    let spm = spm_state(root);
    let backstop = fields(root.read("/sys/firmware/y2_pm/backstop_s").as_deref());
    let retry: RetryRead = lenient::read(root.json_object(RETRY));
    let this_boot = retry.boot_id.is(root.boot_id().as_deref());
    Admission {
        now_ns: root.clock().boottime_ns(),
        battery_status: root.read("/sys/class/power_supply/BAT0/status"),
        sleep_abi: own(&spm, "system_sleep_abi"),
        broken: own(&spm, "broken"),
        taint: root.integer("/proc/sys/kernel/tainted"),
        mem: split(&root.read("/sys/power/state").unwrap_or_default()).contains(&"mem"),
        pm_test_none: root
            .read("/sys/power/pm_test")
            .is_some_and(|modes| modes.contains("[none]")),
        backstop_provider: own(&backstop, "provider"),
        backstop_armed_s: own(&backstop, "armed_s"),
        backstop_running: own(&backstop, "running"),
        retry_not_before_ns: retry.not_before_ns.filter(|_| this_boot),
        unproven: guard::facts(root),
    }
}

/// True while any host has configured the gadget (SSH/MTP in use).
pub(crate) fn usb_host_configured(root: &Root) -> bool {
    root.glob("/sys/class/udc/*/state")
        .iter()
        .any(|p| read(p, y2p_core::root::READ_LIMIT).as_deref() == Some("configured"))
}

fn battery_facts(root: &Root) -> Battery {
    // The power daemon's own qualified thresholds (power::policy), never a copy of them.
    let (policy, _) = crate::commands::power::policy::load_policy(root);
    let voltage_uv = root.integer("/sys/class/power_supply/BAT0/voltage_now");
    let state = PowerState::read(root);
    let sample_age_ns = state.monotonic_ns.map(|sampled| {
        let age = i128::from(root.clock().monotonic_ns()) - sampled;
        i64::try_from(age).unwrap_or(-1)
    });
    let reading = state.battery.reading();
    let shutdown: StateRead = lenient::read(root.json_object("/run/y2/shutdown.json"));
    Battery {
        status: root.read("/sys/class/power_supply/BAT0/status"),
        cable: root.read("/sys/class/power_supply/y2-usb-presence/online"),
        usb_host: usb_host_configured(root),
        policy: policy.map(|policy| Thresholds {
            schema2: policy.schema2,
            critical_uv: policy.critical_uv,
            shutdown_soc: policy.shutdown_soc,
        }),
        voltage_uv,
        filtered_uv: reading.filtered_voltage_uv,
        percent: reading.percent,
        confidence: reading.confidence.clone(),
        safety_this_boot: state.is_this_boot(root),
        sample_age_ns,
        safety_state: state.state.clone(),
        shutdown: shutdown.state,
    }
}

fn operation_facts(root: &Root, leases: bool) -> Operation {
    Operation {
        update_done: crate::commands::service::update::journal_state(root).terminal(),
        maintenance_pending: root
            .path("/data/system/platform/maintenance-pending")
            .exists(),
        leases: leases.then(|| workload_leases(root)),
    }
}

fn workload_leases(root: &Root) -> Leases {
    static LEASE: OnceLock<Option<Regex>> = OnceLock::new();
    let mut leases = Leases::default();
    let (Some(text), Some(pattern)) = (
        root.read("/sys/module/workload/parameters/leases"),
        pattern(&LEASE, r"^(\w+) remaining_ms=(\d+) min_khz=-?\d+$"),
    ) else {
        return leases;
    };
    for line in splitlines(&text) {
        let Some(found) = pattern.captures(line) else {
            return leases;
        };
        leases.held.push(Lease {
            class: found[1].to_owned(),
            remaining_ms: found[2].parse().unwrap_or(u64::MAX),
        });
    }
    leases.readable = true;
    leases
}

/// True when the kernel returned an error before freezing any task.
///
/// A PM_SUSPEND_PREPARE notifier refusal (c43e8711 report: system-idle bringing a parked CPU back
/// after hotplug was disabled, -EPERM) returns from the write before a single device callback ran.
/// The current cycle's ring then holds only these marks, ending in a failed EXIT. Anything else,
/// including a wrapped or unreadable ring, keeps the quarantine.
pub fn failed_before_freeze(root: &Root) -> bool {
    let text = root
        .read_limited("/sys/firmware/y2_pm/devices", 16384)
        .unwrap_or_default();
    let lines = splitlines(&text);
    if lines.first().is_none_or(|l| !l.starts_with("ring=valid ")) {
        return false;
    }
    static MARK: OnceLock<Option<Regex>> = OnceLock::new();
    // Without the pattern nothing is proven: the quarantine stays.
    let Some(pattern) = pattern(
        &MARK,
        r"^\d+ phase=\d+ mark result=(-?\d+) ms=\d+ stage=(\w+)$",
    ) else {
        return false;
    };
    let mut marks: Vec<(String, i64)> = Vec::new();
    for line in &lines[1..] {
        let Some(found) = pattern.captures(line) else {
            return false;
        };
        let Ok(result) = found[1].parse::<i64>() else {
            return false;
        };
        marks.push((found[2].to_owned(), result));
    }
    let kernel = fields(root.read("/sys/firmware/y2_pm/state").as_deref());
    marks
        .last()
        .is_some_and(|(stage, result)| stage == "EXIT" && *result < 0)
        && marks.iter().any(|(s, r)| s == "SUSPEND_REQUEST" && *r == 0)
        && marks
            .iter()
            .all(|(s, _)| PRE_FREEZE_MARKS.contains(&s.as_str()))
        && field(&kernel, "failed_stage") == Some("EXIT")
}

/// The kernel's account of failed attempts (`/sys/power/suspend_stats`); a file that does not read
/// as its number or name is absent.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SuspendStats {
    /// Failed attempts since boot.
    pub fail: Option<u64>,
    /// The step of the last failure (`suspend`, `suspend_noirq`, …).
    pub last_failed_step: Option<String>,
    /// The last failure's error, negative (-110 for ETIMEDOUT).
    pub last_failed_errno: Option<i32>,
}

impl SuspendStats {
    pub fn read(root: &Root) -> SuspendStats {
        let text = |name: &str| {
            root.read(&format!("/sys/power/suspend_stats/{name}"))
                .map(|text| text.trim().to_owned())
                .filter(|text| !text.is_empty())
        };
        SuspendStats {
            fail: text("fail").and_then(|t| t.parse().ok()),
            last_failed_step: text("last_failed_step"),
            last_failed_errno: text("last_failed_errno").and_then(|t| t.parse().ok()),
        }
    }

    /// True when the attempt between `self` (read before the write) and now failed because a device
    /// refused its suspend callback, and the kernel undid it itself.
    ///
    /// 39778b8a (9.1, install 49d6c732): an SD card never acknowledged its power-off notification,
    /// `mmc_bus_suspend` returned -ETIMEDOUT, and the guard then refused every later sleep on the
    /// image (16 times on that boot). The `suspend` step comes before suspend_late, noirq and the
    /// platform entry: on its failure `dpm_resume_end` resumes every device it suspended and the
    /// tasks thaw before the write returns. The counters must describe this attempt: exactly one
    /// failure more, with the write's own error.
    pub fn device_refused_since(&self, root: &Root, errno: i32) -> bool {
        let now = SuspendStats::read(root);
        self.fail.is_some_and(|before| now.fail == Some(before + 1))
            && now.last_failed_step.as_deref() == Some("suspend")
            && now.last_failed_errno == Some(-errno)
    }
}

/// The platform entry's own counters (the SPM driver's state): what an attempt changed in them.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct SpmEntries {
    entries: Option<u64>,
    resumes: Option<u64>,
    aborts: Option<u64>,
    restore_failures: Option<u64>,
}

impl SpmEntries {
    pub fn read(root: &Root) -> SpmEntries {
        SpmEntries::of(&spm_state(root))
    }

    fn of(spm: &Map<String, Value>) -> SpmEntries {
        let count = |name: &str| field(spm, name).and_then(|value| value.parse().ok());
        SpmEntries {
            entries: count("entries"),
            resumes: count("resumes"),
            aborts: count("aborts"),
            restore_failures: count("suspend_restore_failures"),
        }
    }

    /// True when the attempt between `self` (read before the write) and now ended in the platform
    /// entry with the write's own error: the player never slept and the driver put everything back.
    ///
    /// F87 (Y2Linux #197, Y2Reborn #326): the entry answered -ERANGE before the PCM started, and the
    /// guard then refused every sleep until the next update (27.5 h awake). Exactly one entry and
    /// one abort more, no resume, no failed restore and a driver that still trusts itself
    /// (`broken`: -EIO, -ETIMEDOUT and every unproven return set it).
    pub fn refused_since(&self, root: &Root, errno: i32) -> bool {
        let spm = spm_state(root);
        let now = SpmEntries::of(&spm);
        let one_more = |before: Option<u64>, now: Option<u64>| {
            before.is_some_and(|before| now == Some(before + 1))
        };
        one_more(self.entries, now.entries)
            && one_more(self.aborts, now.aborts)
            && self.resumes.is_some()
            && self.resumes == now.resumes
            && self.restore_failures.is_some()
            && self.restore_failures == now.restore_failures
            && field(&spm, "broken") == Some("0")
            && field(&spm, "result").and_then(|value| value.parse().ok()) == Some(-errno)
    }
}

/// `product-sleep-retry.json`: no product sleep on this boot before `not_before_ns` (CLOCK_BOOTTIME).
#[derive(Serialize)]
struct Retry {
    boot_id: Option<String>,
    not_before_ns: u64,
}

pub fn retry_later(root: &Root) -> Result<(), E> {
    let path = root.path(RETRY);
    E::private_directory(path.parent().unwrap_or(Path::new("/")))?;
    let retry = Retry {
        boot_id: root.boot_id(),
        not_before_ns: root.clock().boottime_ns() + PREPARE_RETRY_SECONDS * 1_000_000_000,
    };
    E::atomic_json(&path, &retry, false)
}

/// True only while this boot's journal says the UI has not reached `application_ready` yet; unknown
/// or another boot is not "starting".
pub fn application_starting(root: &Root) -> bool {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Journal {
        boot_id: BootId,
        #[serde(deserialize_with = "lenient::text")]
        last_stage: Option<String>,
    }
    let journal: Journal = lenient::read(root.json_object("/data/system/platform/boot.json"));
    journal.boot_id.is(root.boot_id().as_deref())
        && matches!(
            journal.last_stage.as_deref(),
            Some("platform_start" | "services_started")
        )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::commands::suspend::tests::Dir;
    use std::fs;

    fn put(dir: &Dir, name: &str, text: &str) {
        let path = dir.path().join(name.trim_start_matches('/'));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }

    /// The power group's verdict on the policy files, as sleep admission takes it.
    fn load_policy(root: &Root) -> Result<(), &'static str> {
        match crate::commands::power::policy::load_policy(root) {
            (Some(_), _) => Ok(()),
            (None, reason) => Err(reason.unwrap_or("no reason")),
        }
    }

    #[test]
    fn policies_validate_as_power_py() {
        let dir = Dir::new();
        let root = Root::new(dir.path());
        assert_eq!(load_policy(&root), Err("thresholds_disabled_PHYSICAL_GATE"));
        let good = r#"{"schema": 2, "enabled": true, "critical_uv": 3400000, "low_uv": 3500000,
            "recover_uv": 3600000, "critical_samples": 3, "grace_seconds": 10, "source": "owner",
            "warning_soc": 20, "critical_soc": 10, "shutdown_soc": 5}"#;
        put(&dir, "/etc/y2linux/power-policy.json", good);
        assert!(load_policy(&root).is_ok());
        put(&dir, "/data/system/platform/power-policy.json", "[1]");
        assert!(
            load_policy(&root).is_ok(),
            "a non-dict override falls back to the shipped policy"
        );
        put(
            &dir,
            "/data/system/platform/power-policy.json",
            &good.replace("\"source\": \"owner\"", "\"source\": \"\""),
        );
        assert_eq!(load_policy(&root), Err("invalid_policy"));
        put(
            &dir,
            "/data/system/platform/power-policy.json",
            &good.replace("\"shutdown_soc\": 5", "\"shutdown_soc\": 10"),
        );
        assert_eq!(load_policy(&root), Err("invalid_policy"));
    }

    #[test]
    fn a_kernel_refusal_before_freeze_is_recognised() {
        let dir = Dir::new();
        let root = Root::new(dir.path());
        put(&dir, "/sys/firmware/y2_pm/devices", "ring=valid cycle=3\n1 phase=0 mark result=0 ms=1 stage=HELPER_REQUEST\n\
             2 phase=0 mark result=0 ms=2 stage=SUSPEND_REQUEST\n3 phase=0 mark result=-1 ms=3 stage=EXIT\n");
        put(
            &dir,
            "/sys/firmware/y2_pm/state",
            "valid=1 failed_stage=EXIT error=-1\n",
        );
        assert!(failed_before_freeze(&root));
        put(
            &dir,
            "/sys/firmware/y2_pm/state",
            "valid=1 failed_stage=DPM_PREPARED error=-16\n",
        );
        assert!(!failed_before_freeze(&root));
    }
}
