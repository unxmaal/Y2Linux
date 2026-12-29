//! `/run/y2/hardware/`: links with stable names to this player's own devices, so a program names
//! none of its chips (Y2Reborn #260). Another player's platform makes its own links; a name without
//! a device has no link. docs/developer/PROGRAMS.md lists them.
// SPDX-License-Identifier: GPL-2.0-only
use crate::reply::Failure;
use std::{
    fs,
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};
use y2p_core::Root;

const LINKS: &str = "/run/y2/hardware";
/// Input devices by the name their driver gives them.
const INPUTS: [(&str, &str); 2] = [
    ("headphone-switch", "Y2Audio Headphone"),
    ("vibration", "regulator-haptic"),
];
/// The DAC (I2C address 0x30) sits on bus 0 or 1, by probe order.
const DAC: [(&str, &str); 2] = [("headphone-state", "jack"), ("dac-hold", "hold")];
const FM: &str = "/sys/devices/platform/18070000.connectivity/fm";
/// What the tuner needs from the owner's stock firmware: these links are there before the files.
const FM_FIRMWARE: [(&str, &str); 2] = [
    ("fm-firmware-patch", "mt6627_fm_v1_patch.bin"),
    ("fm-firmware-coeff", "mt6627_fm_v1_coeff.bin"),
];

fn input(root: &Root, driver: &str) -> Option<PathBuf> {
    let named = |event: &PathBuf| {
        fs::read_to_string(event.join("device/name")).is_ok_and(|name| name.trim() == driver)
    };
    let event = root
        .glob("/sys/class/input/event*")
        .into_iter()
        .find(named)?;
    Some(root.path("/dev/input").join(event.file_name()?))
}

/// Make the links afresh; one that cannot be made is a device the program does not have.
pub fn publish(root: &Root) -> Result<(), Failure> {
    let links = root.path(LINKS);
    if links.is_dir() {
        fs::remove_dir_all(&links)?;
    }
    fs::create_dir_all(&links)?;
    // The player is not root; the folder above lets only its group through.
    fs::set_permissions(&links, fs::Permissions::from_mode(0o755))?;
    let link = |name: &str, target: &Path| symlink(target, links.join(name));
    for (name, driver) in INPUTS {
        if let Some(device) = input(root, driver) {
            link(name, &device)?;
        }
    }
    for (name, file) in DAC {
        let found = root.glob(&format!("/sys/bus/i2c/devices/*-0030/y2_hp/{file}"));
        if let Some(path) = found.first() {
            link(name, path)?;
        }
    }
    let tuner = root.path(FM);
    if tuner.is_dir() {
        link("fm", &tuner)?;
        for (name, file) in FM_FIRMWARE {
            link(name, &root.path("/lib/firmware/mediatek/mt6582").join(file))?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Fixture;

    #[test]
    fn links_name_what_this_player_has_and_nothing_else() {
        let fixture = Fixture::new();
        fixture
            .put("/sys/class/input/event2/device/name", "regulator-haptic\n")
            .put("/sys/class/input/event5/device/name", "mt6582-keypad\n")
            .put("/sys/bus/i2c/devices/0-0050/y2_hp/hold", "0\n")
            .put("/sys/bus/i2c/devices/1-0030/y2_hp/hold", "1\n");
        // Twice: a session that starts again finds its own links.
        for _ in 0..2 {
            publish(&fixture.root).ok().unwrap();
        }
        let links = fixture.path(LINKS);
        let mut names: Vec<_> = fs::read_dir(&links)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        assert_eq!(names, ["dac-hold", "vibration"]);
        assert_eq!(fs::read_to_string(links.join("dac-hold")).unwrap(), "1\n");
        assert_eq!(
            fs::read_link(links.join("vibration")).unwrap(),
            fixture.path("/dev/input/event2")
        );
        // The tuner's firmware is named before the owner has brought it.
        fixture.put(&format!("{FM}/power"), "0\n");
        publish(&fixture.root).ok().unwrap();
        assert!(links.join("fm/power").exists());
        assert!(fs::symlink_metadata(links.join("fm-firmware-patch")).is_ok());
        assert!(!links.join("fm-firmware-patch").exists());
    }
}
