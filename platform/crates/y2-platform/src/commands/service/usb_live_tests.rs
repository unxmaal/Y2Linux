//! The USB record as the live state `usb`.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::{ok, Fixture};
use std::{fs::File, os::unix::fs::MetadataExt};

const OLD: &str = "/run/y2/usb-transfer.json";
const STATE: &str = "/run/y2-live/usb.json";

/// A player with a stand-in responder (a shell that sleeps), stopped on drop.
struct Usb {
    fixture: Fixture,
    service: UsbService,
}

impl Usb {
    fn new() -> Usb {
        let fixture = Fixture::new().with_answers(vec![ok(
            &["mount", "-t", "functionfs", "mtp", "/dev/ffs-mtp"],
            "",
        )]);
        fixture
            .put("/proc/sys/kernel/random/boot_id", "boot-one")
            .put("/sys/class/udc/musb/state", "not attached")
            .mkdir("/sys/kernel/config/usb_gadget")
            .mkdir("/run/y2");
        let mut service = UsbService::new(&fixture.root);
        service.launch = Box::new(|_, _, how| {
            process::spawn(&Root::new("/"), &["/bin/sh", "-c", "exec sleep 30"], how)
        });
        Usb { fixture, service }
    }

    fn text(&self, path: &str) -> String {
        std::fs::read_to_string(self.fixture.path(path)).expect(path)
    }

    /// The state's file, held open so that its inode is not used again.
    fn state(&self) -> (File, u64) {
        let file = File::open(self.fixture.path(STATE)).expect(STATE);
        let inode = file.metadata().unwrap().ino();
        (file, inode)
    }
}

impl Drop for Usb {
    fn drop(&mut self) {
        let _ = self.service.stop();
    }
}

#[test]
fn the_usb_record_is_a_state() {
    let mut usb = Usb::new();
    usb.service.tick().unwrap();
    assert_eq!(usb.text(STATE), usb.text(OLD));
    let (_first, inode) = usb.state();
    usb.service.tick().unwrap();
    assert_eq!(usb.state().1, inode);
    usb.fixture.put("/sys/class/udc/musb/state", "configured");
    usb.service.tick().unwrap();
    assert_ne!(usb.state().1, inode);
    assert_eq!(usb.text(STATE), usb.text(OLD));
}

#[test]
fn a_state_that_cannot_be_written_does_not_stop_the_usb_service() {
    let mut usb = Usb::new();
    usb.fixture.put("/run/y2-live", "in the way");
    let record = usb.service.tick().unwrap();
    assert_eq!(record.reason.as_deref(), Some("waiting_for_descriptors"));
    assert!(usb.text(OLD).contains("waiting_for_descriptors"));
}
