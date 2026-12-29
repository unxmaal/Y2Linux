//! The volumes of `observe.storage(ctx)['volumes']` as transfer, maintenance, diagnostics and update
//! read them (`transfer.data_volume`): root, Y2DATA, the SD card and Y2Media, in that consumer order,
//! each checked for its controller and filesystem UUID with the same `blkid` request. The SD card's
//! own claim and protected read-only mounts (`media-mount.json`) belong to the storage group's
//! observation; nothing here reads them.
// SPDX-License-Identifier: GPL-2.0-only
use crate::{
    command,
    mounts::{mounts, mounts_at},
    sys::statvfs,
    Root,
};
use serde::Serialize;
use std::path::{Path, PathBuf};

/// The volume paths in their consumer order (an index order consumers rely on).
pub const TARGETS: [&str; 4] = ["/", "/data", "/media/sd", "/media/internal"];

/// The eMMC's controller (MSDC0) and the SD card's (MSDC1), as their sysfs device paths name them.
pub const EMMC_CONTROLLER: &str = "11230000.mmc";
pub const SD_CONTROLLER: &str = "11240000.mmc";
/// The filesystem UUIDs the image's own volumes are made with.
pub const ROOT_UUID: &str = "79324c69-6e75-4801-8000-000000000101";
pub const DATA_UUID: &str = "79324c69-6e75-4801-8000-000000000102";
pub const Y2MEDIA_UUID: &str = "79324c69-6e75-4801-8000-000000000103";
/// Y2Media's partition (eMMC p8): its start and size in sectors, as sysfs `start`/`size` read.
pub const Y2MEDIA_START: &str = "3742720";
pub const Y2MEDIA_SIZE: &str = "11460608";

/// The filesystem UUID a volume target must have (none for the SD card).
pub fn expected_uuid(target: &str) -> Option<&'static str> {
    match target {
        "/" => Some(ROOT_UUID),
        "/data" => Some(DATA_UUID),
        "/media/internal" => Some(Y2MEDIA_UUID),
        _ => None,
    }
}

/// The controller a volume target's device sits on: the SD card on MSDC1, everything else on the
/// eMMC.
pub fn controller(target: &str) -> &'static str {
    if target == "/media/sd" {
        SD_CONTROLLER
    } else {
        EMMC_CONTROLLER
    }
}

/// A volume's state: `Ready`, `Degraded` (mounted read-only), `Failed` (wrong controller or
/// filesystem, or no statvfs), `Unavailable` (not mounted exactly once).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum VolumeState {
    Ready,
    Degraded,
    Failed,
    Unavailable,
}

/// A volume's capacity budget (`space_state`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum SpaceState {
    Normal,
    LowSpace,
    CriticalSpace,
    /// Mounted read-only.
    ReadOnlyRisk,
    Failed,
    Unavailable,
}

impl VolumeState {
    /// The text records and replies carry.
    pub fn as_str(self) -> &'static str {
        match self {
            VolumeState::Ready => "Ready",
            VolumeState::Degraded => "Degraded",
            VolumeState::Failed => "Failed",
            VolumeState::Unavailable => "Unavailable",
        }
    }
}

impl SpaceState {
    /// The text records and replies carry.
    pub fn as_str(self) -> &'static str {
        match self {
            SpaceState::Normal => "Normal",
            SpaceState::LowSpace => "LowSpace",
            SpaceState::CriticalSpace => "CriticalSpace",
            SpaceState::ReadOnlyRisk => "ReadOnlyRisk",
            SpaceState::Failed => "Failed",
            SpaceState::Unavailable => "Unavailable",
        }
    }
}

/// One entry of `storage(ctx)['volumes']`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Volume {
    pub path: &'static str,
    pub state: VolumeState,
    /// `<boot id>:<mount id>:<device id>`: the same value means the same mount of the same device
    /// this boot.
    pub generation: Option<String>,
    pub uuid: Option<String>,
    pub space_state: SpaceState,
    pub available_bytes: Option<u64>,
}

/// `observe.space_state`: product capacity budget, not electrical thresholds. Never delete user data.
pub fn space_state(available: u64, total: u64, readonly: bool, error: bool) -> SpaceState {
    const MIB: u64 = 1024 * 1024;
    if error {
        SpaceState::Failed
    } else if readonly {
        SpaceState::ReadOnlyRisk
    } else if available < (32 * MIB).max(total / 20) {
        SpaceState::CriticalSpace
    } else if available < (96 * MIB).max(total / 10) {
        SpaceState::LowSpace
    } else {
        SpaceState::Normal
    }
}

/// `Path.resolve()` (strict=False): symlinks resolved as far as the path exists.
fn resolve(path: &Path) -> PathBuf {
    if let Ok(real) = crate::sys::real_path(path) {
        return real;
    }
    let mut missing = Vec::new();
    let mut existing = path.to_path_buf();
    while !existing.as_os_str().is_empty() {
        if let Ok(mut real) = crate::sys::real_path(&existing) {
            for part in missing.iter().rev() {
                real.push(part);
            }
            return real;
        }
        match (existing.file_name(), existing.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name.to_os_string());
                existing = parent.to_path_buf();
            }
            _ => break,
        }
    }
    path.to_path_buf()
}

/// `observe.storage(ctx)['volumes']`. Stacked mounts are ambiguous to consumers: a target that is not
/// mounted exactly once is Unavailable.
pub fn volumes(root: &Root) -> Vec<Volume> {
    let mounts = mounts(root);
    let boot_id = root.boot_id();
    TARGETS
        .into_iter()
        .map(|target| probe(root, &mounts, boot_id.as_deref(), target, command::TIMEOUT))
        .collect()
}

/// One target's entry: its single mount's controller, filesystem UUID (`blkid`) and space.
fn probe(
    root: &Root,
    mounts: &[crate::mounts::Mount],
    boot_id: Option<&str>,
    target: &'static str,
    limit: f64,
) -> Volume {
    {
        let found: Vec<_> = mounts.iter().filter(|m| m.path == target).collect();
        let [item] = found[..] else {
            return Volume {
                path: target,
                state: VolumeState::Unavailable,
                generation: None,
                uuid: None,
                space_state: SpaceState::Unavailable,
                available_bytes: None,
            };
        };
        let generation = boot_id
            .filter(|b| !b.is_empty())
            .map(|b| format!("{b}:{}:{}", item.mount_id, item.device_id));
        let device = root.path(&format!("/sys/dev/block/{}", item.device_id));
        let expected = controller(target);
        let controller_valid =
            resolve(&device).to_string_lossy().contains(expected) && device.exists();
        let mut state = if controller_valid {
            VolumeState::Ready
        } else {
            VolumeState::Failed
        };
        let mut uuid = None;
        if controller_valid {
            let answer = command::run(
                root,
                &["blkid", "-p", "-s", "UUID", "-o", "value", &item.source],
                limit,
            );
            let late = answered_late(root, item, &answer);
            uuid = if answer.ok {
                answer.output.filter(|o| !o.is_empty())
            } else {
                None
            };
            let expected_uuid = expected_uuid(target);
            if expected_uuid.is_some() && uuid.as_deref() != expected_uuid && !late {
                state = VolumeState::Failed;
            }
        }
        let readonly = item.read_only();
        let (space_state, available_bytes) = match statvfs(&root.path(target)) {
            Ok(space) => {
                let mut space_state = space_state(
                    space.available(),
                    space.total(),
                    readonly,
                    state == VolumeState::Failed,
                );
                if space.files > 0 && space.favail == 0 {
                    space_state = SpaceState::CriticalSpace;
                }
                (space_state, Some(space.available()))
            }
            Err(_) => {
                state = VolumeState::Failed;
                (SpaceState::Failed, None)
            }
        };
        if state == VolumeState::Ready && readonly {
            state = VolumeState::Degraded;
        }
        Volume {
            path: target,
            state,
            generation,
            uuid,
            space_state,
            available_bytes,
        }
    }
}

/// The volume at `path` (one of [`TARGETS`]), probed alone: the other volumes (the SD card's
/// `blkid` and `statvfs` among them) are not touched.
pub fn volume(root: &Root, path: &str) -> Volume {
    volume_within(root, path, command::TIMEOUT)
}

fn volume_within(root: &Root, path: &str, limit: f64) -> Volume {
    let target = TARGETS
        .into_iter()
        .find(|t| *t == path)
        .expect("one of the four volume targets");
    let boot_id = root.boot_id();
    probe(root, &mounts(root), boot_id.as_deref(), target, limit)
}

/// blkid found no time on a busy device, and the same mount is still there: its identity is not known
/// this time, which is no sign of another filesystem.
pub fn answered_late(root: &Root, mount: &crate::mounts::Mount, answer: &command::Outcome) -> bool {
    answer.reason.as_deref() == Some("command_timeout")
        && matches!(&mounts_at(root, &mount.path)[..], [now]
            if now.mount_id == mount.mount_id && now.device_id == mount.device_id)
}

/// The volume at `path` when it is verified: Ready, with its UUID and a generation this boot.
/// Just written to, a volume answers late, which must not end the work that wrote: up to 21 s.
pub fn verified(root: &Root, path: &str) -> Option<Volume> {
    verified_within(root, path, &[command::TIMEOUT, 5.0, 15.0])
}

/// [`verified`] for work with a time limit of its own: a volume that answers late is not verified.
pub fn verified_at_once(root: &Root, path: &str) -> Option<Volume> {
    verified_within(root, path, &[command::TIMEOUT])
}

fn verified_within(root: &Root, path: &str, limits: &[f64]) -> Option<Volume> {
    let expected = expected_uuid(path);
    limits
        .iter()
        .map(|limit| volume_within(root, path, *limit))
        .find(|v| v.state != VolumeState::Ready || expected.is_none() || v.uuid.is_some())
        .filter(|v| {
            v.state == VolumeState::Ready
                && v.generation.is_some()
                && expected.is_none_or(|expected| v.uuid.as_deref() == Some(expected))
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn space_states_follow_the_budget() {
        assert_eq!(
            space_state(10, 100, false, false),
            SpaceState::CriticalSpace
        );
        assert_eq!(
            space_state(1 << 40, 1 << 41, false, false),
            SpaceState::Normal
        );
        assert_eq!(
            space_state(80 << 20, 100 << 20, false, false),
            SpaceState::LowSpace
        );
        assert_eq!(
            space_state(1 << 40, 1 << 41, true, false),
            SpaceState::ReadOnlyRisk
        );
        assert_eq!(
            space_state(1 << 40, 1 << 41, true, true),
            SpaceState::Failed
        );
    }

    /// `/data` mounted from the eMMC, `blkid` answered by `answer(how many times asked before)`.
    fn data(
        answer: impl Fn(usize) -> command::Outcome + Send + 'static,
    ) -> (crate::root::tests::tempdir::Dir, Root) {
        let dir = crate::root::tests::tempdir::Dir::new();
        let put = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        };
        put(
            "proc/self/mountinfo",
            "9 1 179:7 / /data rw - ext4 /dev/mmcblk0p7 rw\n",
        );
        put("proc/sys/kernel/random/boot_id", "boot-one");
        put("data/a", "");
        let device = dir.path().join("sys/devices").join(EMMC_CONTROLLER);
        std::fs::create_dir_all(device.join("179:7")).unwrap();
        std::fs::create_dir_all(dir.path().join("sys/dev/block")).unwrap();
        let link = dir.path().join("sys/dev/block/179:7");
        std::os::unix::fs::symlink(device.join("179:7"), link).unwrap();
        let mut asked = 0;
        let runner = command::Scripted::responding(move |argv, _| {
            assert_eq!(argv[0], "blkid");
            asked += 1;
            answer(asked - 1)
        });
        let root = Root::fixture(dir.path()).with_runner(std::sync::Arc::new(runner));
        (dir, root)
    }

    fn said(uuid: Option<&str>, reason: Option<&str>) -> command::Outcome {
        command::Outcome {
            ok: uuid.is_some(),
            reason: reason.map(str::to_owned),
            output: uuid.map(str::to_owned),
        }
    }

    #[test]
    fn a_busy_volume_is_asked_again_and_given_more_time() {
        let (_dir, root) = data(|before| match before {
            0 | 1 => said(None, Some("command_timeout")),
            _ => said(Some(DATA_UUID), None),
        });
        assert!(verified(&root, "/data").is_some());
        let limits: Vec<f64> = root.calls().iter().map(|(_, limit)| *limit).collect();
        assert_eq!(limits, [1.0, 5.0, 15.0]);
    }

    #[test]
    fn a_volume_that_never_answers_or_is_another_one_is_not_verified() {
        for (answer, asked) in [
            (said(None, Some("command_timeout")), 3),
            (said(None, Some("command_failed")), 1),
            (said(Some("another"), None), 1),
        ] {
            let (_dir, root) = data(move |_| answer.clone());
            assert!(verified(&root, "/data").is_none());
            assert_eq!(root.calls().len(), asked);
        }
    }
}
