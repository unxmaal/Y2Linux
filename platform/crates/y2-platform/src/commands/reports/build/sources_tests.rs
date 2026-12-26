//! What is listed in the player's folders is what is opened.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use std::{fs, io::Read, os::unix::fs::symlink};

fn text(mut file: File) -> String {
    let mut text = String::new();
    file.read_to_string(&mut text).unwrap();
    text
}

#[test]
fn a_folder_swapped_after_the_listing_is_not_read() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    fixture.put("/data/reborn/logs/a.jsonl", "own");
    fixture.put("/secret/a.jsonl", "rootonlycanary");
    let listing = Listing::of(root, "/data/reborn/logs/*.jsonl");
    assert_eq!(listing.paths, ["/data/reborn/logs/a.jsonl"]);
    let logs = fixture.path("/data/reborn/logs");
    fs::rename(&logs, fixture.path("/data/reborn/moved")).unwrap();
    symlink(fixture.path("/secret"), &logs).unwrap();
    let file = listing.open(root, &listing.paths[0]).unwrap();
    assert_eq!(text(file), "own");
}

#[test]
fn names_behind_a_linked_folder_are_not_listed() {
    let fixture = Fixture::new();
    fixture.put("/secret/rootonlycanary.jsonl", "x");
    fixture.mkdir("/data/reborn");
    symlink(fixture.path("/secret"), fixture.path("/data/reborn/logs")).unwrap();
    let listing = Listing::of(&fixture.root, "/data/reborn/logs/*.jsonl");
    assert!(listing.paths.is_empty(), "{:?}", listing.paths);
}

/// Guard: names, order and number are those of the glob.
#[test]
fn a_listing_is_the_globs() {
    let fixture = Fixture::new();
    let root = &fixture.root;
    for n in 0..300 {
        fixture.put(&format!("/data/reborn/logs/{}.jsonl", n * 7919 % 1000), "");
    }
    fixture.put("/data/reborn/logs/.hidden.jsonl", "");
    fixture.put("/data/reborn/logs/other.txt", "");
    let pattern = "/data/reborn/logs/*.jsonl";
    let globbed: Vec<String> = root.glob(pattern).iter().map(|p| rel(root, p)).collect();
    assert_eq!(globbed.len(), 256);
    assert_eq!(Listing::of(root, pattern).paths, globbed);
}
