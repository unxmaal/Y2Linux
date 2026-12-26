//! A database in a folder another user can write to is never opened through a link.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::root::tests::tempdir::Dir;
use std::os::unix::fs::symlink;

#[test]
fn a_database_is_not_opened_through_a_link() {
    let dir = Dir::new();
    let base = dir.path().canonicalize().unwrap();
    std::fs::create_dir(base.join("folder")).unwrap();
    let path = base.join("folder/library.db");
    let database = Database::open(&path.to_string_lossy(), 500).unwrap();
    database.query("create table tracks (id integer)").unwrap();
    drop(database);
    symlink(&path, base.join("file-link.db")).unwrap();
    symlink(base.join("folder"), base.join("folder-link")).unwrap();
    let opened = |name: &str| {
        let name = format!("file:{}?mode=ro", base.join(name).display());
        let database = Database::open_nofollow(&name, 500)?;
        database.query("select name from sqlite_master")
    };
    assert_eq!(opened("folder/library.db").unwrap().len(), 1);
    for link in ["file-link.db", "folder-link/library.db"] {
        let refused = opened(link).expect_err(link);
        assert_eq!(refused.class(), "OperationalError", "{link}");
    }
}
