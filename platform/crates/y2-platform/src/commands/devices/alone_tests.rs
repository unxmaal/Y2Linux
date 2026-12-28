//! What a program started with little is left with.
// SPDX-License-Identifier: GPL-2.0-only
use super::super::ssh::{spawn, stop};
use super::*;
use crate::testing::Fixture;
use std::{
    fs, thread,
    time::{Duration, Instant},
};

#[test]
fn a_program_ends_with_the_daemon_that_started_it() {
    let me = Some(std::process::id());
    let start =
        move |parent| thread::spawn(move || spawn("/bin/sleep", &["60"], &[], parent, None));
    let mut tied = start(me).join().unwrap().unwrap();
    let mut free = start(None).join().unwrap().unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while tied.try_wait().unwrap().is_none() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    let ended = (
        tied.try_wait().unwrap().is_some(),
        free.try_wait().unwrap().is_some(),
    );
    stop(&mut tied);
    stop(&mut free);
    assert_eq!(ended, (true, false));
}

#[test]
fn it_is_a_user_of_its_own_with_nothing_of_root() {
    if fs::metadata("/proc/self")
        .map(|me| std::os::unix::fs::MetadataExt::uid(&me))
        .unwrap()
        != 0
    {
        return;
    }
    let fixture = Fixture::new();
    fixture.mkdir("/told");
    let folder = fixture.root.path("/told");
    let open = <fs::Permissions as std::os::unix::fs::PermissionsExt>::from_mode;
    for folder in folder
        .ancestors()
        .filter(|path| *path != std::env::temp_dir() && path.starts_with(std::env::temp_dir()))
    {
        fs::set_permissions(folder, open(0o777)).unwrap();
    }
    let told = folder.join("environment");
    let script = format!(
        "env >{0}.new; mv {0}.new {0}; exec sleep 60",
        told.display()
    );
    let me = Some(std::process::id());
    let mut child = spawn(
        "/bin/sh",
        &["-c", &script],
        &[("A", "b")],
        me,
        Some(Alone::new(989, &[]).unwrap()),
    )
    .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while !told.exists() && Instant::now() < until {
        thread::sleep(Duration::from_millis(10));
    }
    let state = fs::read_to_string(format!("/proc/{}/status", child.id())).unwrap();
    let environment = fs::read_to_string(&told);
    stop(&mut child);
    let line = |name: &str| {
        let line = state
            .lines()
            .find_map(|line| line.strip_prefix(name))
            .unwrap();
        line.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        (line("Uid:"), line("Gid:"), line("Groups:")),
        (
            "989 989 989 989".into(),
            "989 989 989 989".into(),
            String::new()
        )
    );
    for set in ["CapInh:", "CapPrm:", "CapEff:", "CapBnd:", "CapAmb:"] {
        assert_eq!(line(set), "0000000000000000", "{set}");
    }
    assert_eq!(line("NoNewPrivs:"), "1");
    let environment = environment.unwrap();
    let mut names: Vec<_> = environment
        .lines()
        .filter_map(|l| l.split('=').next())
        .collect();
    names.retain(|name| !["PWD", "SHLVL", "_", "OLDPWD"].contains(name));
    names.sort_unstable();
    assert_eq!(names, ["A", "PATH"]);
}
