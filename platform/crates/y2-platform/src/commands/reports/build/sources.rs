//! What a report reads: the live commands and the files, and what it never reads.
// SPDX-License-Identifier: GPL-2.0-only
use super::{pyre, rel, Root};
use crate::commands::reports::{open_folder, player_file, PLAYER};
use std::{fs::File, os::fd::AsFd, os::fd::OwnedFd};
use y2p_core::{root::fnmatch, sys::dir_names};

/// Live state from tools (name, argv, timeout, output limit); each bounded.
pub(super) const COMMANDS: [(&str, &[&str], f64, usize); 13] = [
    ("dmesg", &["dmesg"], 10.0, 2 << 20),
    ("platform_health", &["y2-platform", "health"], 10.0, 1 << 20),
    ("platform_status", &["y2-platform", "status"], 10.0, 1 << 20),
    (
        "update_status",
        &["y2-platform", "update", "status"],
        10.0,
        256 << 10,
    ),
    (
        "reborn_status",
        &["rebornctl", "status", "--json"],
        5.0,
        1 << 20,
    ),
    (
        "reborn_health",
        &["rebornctl", "health", "--json"],
        5.0,
        1 << 20,
    ),
    (
        "reborn_metrics",
        &["rebornctl", "metrics", "--json"],
        5.0,
        1 << 20,
    ),
    (
        "reborn_audio",
        &["rebornctl", "audio", "--json"],
        5.0,
        1 << 20,
    ),
    (
        "reborn_snapshot",
        &["rebornctl", "snapshot", "--json"],
        5.0,
        1 << 20,
    ),
    (
        "reborn_events",
        &["rebornctl", "events", "--last", "500", "--json"],
        5.0,
        2 << 20,
    ),
    (
        "processes",
        &["ps", "-o", "pid,ppid,stat,rss,vsz,time,args"],
        5.0,
        512 << 10,
    ),
    ("mounts_space", &["df", "-k"], 5.0, 64 << 10),
    (
        "amixer",
        &["amixer", "-c", "Y2Audio", "contents"],
        5.0,
        256 << 10,
    ),
];

/// The supervisor's record of Reborn's last start.
const STARTUP_LOG: &str = "/data/logs/player/startup-last.jsonl";

/// The same on the memory disk, there only when /data took none at the last start.
const STARTUP_MEMORY: &str = "/run/y2/player/startup-last.jsonl";

/// A file's path in the archive: its own, but the startup log keeps the one it had until it moved
/// (tools/reports/summary.py). An older image's log there is left out when the new one is taken.
pub(super) fn archived(path: &str) -> &str {
    if path == STARTUP_LOG || path == STARTUP_MEMORY {
        "/data/reborn/logs/startup-last.jsonl"
    } else {
        path
    }
}

/// Files copied whole (logs keep their newest end). Globs are bounded by `Root::glob`.
pub(super) const FILES: [&str; 79] = [
    "/sys/fs/pstore/*",
    "/data/logs/system.log",
    "/data/logs/system.log.0",
    "/data/logs/recovery-last.log",
    "/data/logs/recovery-display.txt",
    "/data/logs/recovery-previous-boot.txt",
    "/proc/version",
    "/proc/cmdline",
    "/proc/meminfo",
    "/proc/vmstat",
    "/proc/buddyinfo",
    "/proc/loadavg",
    "/proc/interrupts",
    "/proc/softirqs",
    "/proc/stat",
    "/proc/pressure/*",
    "/proc/mounts",
    "/proc/sys/kernel/tainted",
    "/sys/power/suspend_stats/*",
    "/sys/kernel/debug/wakeup_sources",
    "/sys/kernel/debug/suspend_stats",
    "/sys/kernel/debug/regulator/regulator_summary",
    "/sys/kernel/debug/clk/clk_summary",
    // The CS43131 at 0x30; its I2C bus number follows probe order (0 or 1).
    "/sys/kernel/debug/regmap/*-0030/registers",
    "/sys/bus/i2c/devices/*-0030/y2_hp/xtal",
    "/sys/devices/system/cpu/cpu*/cpuidle/state*/usage",
    "/sys/devices/system/cpu/cpu*/cpuidle/state*/time",
    "/sys/devices/system/cpu/cpu*/cpuidle/state*/name",
    "/sys/devices/system/cpu/cpufreq/policy0/stats/time_in_state",
    "/sys/devices/system/cpu/online",
    "/sys/class/thermal/thermal_zone*/temp",
    "/sys/class/thermal/thermal_zone*/type",
    "/sys/class/power_supply/*/uevent",
    "/sys/class/power_supply/BAT0/charging_state",
    "/sys/fs/ext4/*/errors_count",
    "/sys/fs/ext4/*/first_error_time",
    "/sys/devices/platform/11200000.usb/status",
    "/sys/devices/platform/11200000.usb/rxdiag",
    "/sys/devices/platform/11200000.usb/uart_switch",
    "/data/system/platform/boot.json",
    "/data/system/platform/previous-boot-evidence.json",
    // Not the older halves of these two: up to 10 MB, they doubled a report (receiver: 40 MiB a day).
    "/data/system/platform/power-journal.jsonl",
    "/data/system/platform/sleep-diagnostics.jsonl",
    "/data/system/platform/suspend-last.json",
    "/data/system/platform/product-sleep-guard.json",
    "/data/system/platform/rtc-policy.json",
    "/data/system/platform/time-last.json",
    "/data/system/platform/battery-ui.json",
    "/data/system/platform/panel.json",
    "/data/system/platform/sd-admissions.json",
    "/data/system/platform/sd-repair-last.json",
    // Power plan phase 2: time and charge per state, this boot and the previous one.
    "/data/system/platform/energy*.json",
    "/data/system/platform/power-profile.json",
    "/data/system/platform/wifi-journal*.jsonl",
    "/data/system/platform/bluetooth-journal*.jsonl",
    // How programs ended, failed USB copies.
    "/data/system/platform/program-exits*.jsonl",
    "/data/system/platform/program-last.json",
    "/data/system/platform/usb-journal*.jsonl",
    "/data/system/platform/retained/*.tar",
    "/data/updates/*.json",
    "/data/updates/current/manifest.json",
    "/data/updates/health/*.txt",
    "/run/y2/*.json",
    "/run/y2/*.jsonl",
    "/run/y2/*.log",
    "/data/bluetooth/codec-history.json",
    "/data/bluetooth/enabled",
    "/data/bluetooth/radiod.json",
    "/data/network/enabled",
    "/data/network/power-save.json",
    STARTUP_MEMORY,
    STARTUP_LOG,
    "/data/logs/session/*",
    // The launcher's output. An app's stays out: it may print anything, a song's name too; how it
    // ended is in program-exits.jsonl.
    "/data/logs/session/y2-home/startup-last.jsonl",
    "/data/reborn/logs/*.jsonl",
    "/data/reborn/logs/panic-last.json",
    y2p_contract::reports::INCIDENT,
    "/data/reborn/diagnostics/*.tar.gz",
    "/data/system/platform/update-journal*.jsonl",
];

/// Names looked at in one of the player's folders, and paths taken (as `Root::glob`).
const NAMES: usize = 65_536;
const PATHS: usize = 256;

/// What a pattern names. A folder of the player's stays open: what is listed is what is opened.
pub(super) struct Listing {
    pub paths: Vec<String>,
    folder: Option<OwnedFd>,
}

impl Listing {
    pub fn of(root: &Root, pattern: &str) -> Listing {
        if let Some((folder, file)) = pattern.rsplit_once('/') {
            if pattern.starts_with(PLAYER) {
                return Listing::players(root, folder, file);
            }
        }
        let paths = if pattern.contains('*') {
            root.glob(pattern)
        } else {
            vec![root.path(pattern)]
        };
        Listing {
            paths: paths.iter().map(|p| rel(root, p)).collect(),
            folder: None,
        }
    }

    fn players(root: &Root, path: &str, pattern: &str) -> Listing {
        let folder = open_folder(root, path).ok();
        let names = folder.as_ref().map(|f| dir_names(f.as_fd(), NAMES));
        let mut paths: Vec<String> = names
            .and_then(Result::ok)
            .unwrap_or_default()
            .iter()
            .filter_map(|name| name.to_str().ok())
            .filter(|name| fnmatch(pattern, name))
            .map(|name| format!("{path}/{name}"))
            .collect();
        paths.sort();
        paths.truncate(PATHS);
        Listing { paths, folder }
    }

    pub fn open(&self, root: &Root, path: &str) -> Option<File> {
        if let Some(folder) = &self.folder {
            return player_file(folder, path.rsplit('/').next()?).ok();
        }
        let path = root.path(path);
        path.is_file().then(|| File::open(path).ok())?
    }
}

/// Never read into a report, even if a glob above ever matched them.
pub(super) fn never(path: &str) -> bool {
    static CELL: std::sync::OnceLock<regex::Regex> = std::sync::OnceLock::new();
    pyre::lazy(
        &CELL,
        r"^/(media|data/music|data/ssh|root/\.ssh)/|wpa_supplicant|lastfm(-api)?\.json|scrobbles\.jsonl|library\.db|/bluez/|machine-id|entropy|/keys?/|\.pem\n?\z|\.key\n?\z|session\.json",
    )
    .is_match(path)
}

#[cfg(test)]
#[path = "sources_tests.rs"]
mod sources_tests;
