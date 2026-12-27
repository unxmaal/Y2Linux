//! The service ends `media repair` at `Request::MediaRepair`'s limit: the repair must fit into it.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::own::UNMOUNT_SECONDS;
use super::super::repair::ENDS_SECONDS;
use super::repair_tests::{repair_during, stuck};
use super::*;
use y2p_contract::request::Request;

/// `blkid` looks at each partition of the card; a card has one, rarely more.
const PARTITIONS: f64 = 4.0;
/// `release_sd` waits this long for the USB service.
const RELEASE_SECONDS: f64 = 2.0;
/// The copy of the tables has no limit of its own: the largest one, from a slow card.
const COPY_SECONDS: f64 = (REPAIR_BACKUP_MAX >> 20) as f64 / 2.0;
/// For all that has no limit: the player is slow, and a command may end late.
const MARGIN: f64 = 180.0;

#[test]
fn the_longest_repair_fits_into_its_limit() {
    // A FAT card in the player whose repairer is killed at its limit and lives on almost as long as
    // it may, then the card is checked and mounted. The wait for the player is over by then.
    let card = stuck(u64::from(ENDS_SECONDS) - 1);
    let run = repair_during(&card, || ());
    assert_eq!(run.result.unwrap()["reason"], "repair_timed_out");
    let commands: Vec<(String, f64)> = card
        .calls()
        .into_iter()
        .map(|(argv, seconds)| match &*argv[0] {
            "blkid" => (argv[0].clone(), seconds * PARTITIONS),
            _ => (argv[0].clone(), seconds),
        })
        .collect();
    let names: Vec<_> = commands.iter().map(|(name, _)| &**name).collect();
    assert_eq!(
        names,
        ["umount", "blkid", "fsck.fat", "blkid", "fsck.fat", "blkid", "mount", "blkid"]
    );
    let own = commands.iter().map(|(_, seconds)| seconds).sum::<f64>()
        + run.waited.as_secs_f64().ceil()
        + 1.0
        + RELEASE_SECONDS
        + COPY_SECONDS
        + UNMOUNT_SECONDS; // what a killed `media own` left mounted
                           // 10 umount, 160 blkid, 1800 repair, 30 its end, 20 check, 30 mount, 2, 128, 120
    assert_eq!(own, 2300.0);
    let limit = Request::MediaRepair.limit().as_secs_f64();
    assert!(own + MARGIN <= limit, "{own} s and a margin in {limit} s");
}
