//! `player-start`: with the mark the player is 991 for good or does not start; without it nothing
//! changes. What really happens is looked at in a child of the test (`the_start_itself`).
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use crate::testing::Fixture;
use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::{chown, symlink, PermissionsExt},
    path::Path,
    process::{Command, Output},
};

const ALL: [Step; 9] = [
    Step::Descriptors,
    Step::RealtimeLimit,
    Step::Capabilities,
    Step::Groups,
    Step::Group,
    Step::User,
    Step::NoNewPrivileges,
    Step::LookBack,
    Step::Program,
];

fn marked() -> Fixture {
    let fixture = Fixture::new();
    fixture.put(MARK, "reborn\n");
    fixture
}

fn errno(code: i32) -> io::Error {
    io::Error::from_raw_os_error(code)
}

/// The record of a start that ended at `step`.
fn failed(step: &'static str, error: &str) -> String {
    let error = error.to_owned();
    fatal(&Fault { step, error })
}

fn is_root() -> bool {
    let status = fs::read_to_string("/proc/self/status").unwrap();
    status.lines().any(|l| l.starts_with("Uid:\t0\t0\t"))
}

#[test]
fn the_steps_are_in_this_order() {
    assert_eq!(plan(&marked().root).unwrap(), ALL);
    let mut done = Vec::new();
    let all = carry_out(&ALL, &mut |step| {
        done.push(step);
        Ok(())
    });
    assert_eq!((all, &done[..]), (Ok(()), &ALL[..]));
}

#[test]
fn every_failure_ends_before_the_program_starts() {
    let mut named = std::collections::BTreeSet::new();
    for (at, fails) in ALL.into_iter().enumerate() {
        let mut done = Vec::new();
        let result = carry_out(plan(&marked().root).unwrap(), &mut |step| {
            if step == fails {
                return Err("errno 1".into());
            }
            done.push(step);
            Ok(())
        });
        assert_eq!(done, ALL[..at], "{fails:?}");
        let fault = result.unwrap_err();
        assert_eq!(fault.error, "errno 1");
        assert!(named.insert(fault.step), "{} twice", fault.step);
    }
}

#[test]
fn without_the_mark_nothing_changes_and_the_program_starts() {
    let fixture = Fixture::new();
    fixture.mkdir("/etc/y2linux");
    assert_eq!(plan(&fixture.root).unwrap(), [Step::ProgramAsToday]);
}

#[test]
fn a_mark_of_any_kind_counts() {
    type Make = fn(&Path);
    let make: [(&str, Make); 5] = [
        ("empty", |p| fs::write(p, "").unwrap()),
        ("closed", |p| {
            fs::write(p, "").unwrap();
            fs::set_permissions(p, fs::Permissions::from_mode(0o000)).unwrap();
        }),
        ("folder", |p| fs::create_dir(p).unwrap()),
        ("link", |p| symlink("/etc/passwd", p).unwrap()),
        ("dangling link", |p| symlink("/nowhere", p).unwrap()),
    ];
    for (name, make) in make {
        let fixture = Fixture::new();
        fixture.mkdir("/etc/y2linux");
        make(&fixture.path(MARK));
        assert_eq!(plan(&fixture.root).unwrap(), ALL, "{name}");
    }
}

#[test]
fn a_mark_that_cannot_be_read_is_a_failure_and_not_root() {
    // A file and a link to itself where its folder belongs: neither says that it is missing.
    let fixture = Fixture::new();
    fixture.put("/etc/y2linux", "");
    assert_eq!(
        plan(&fixture.root).unwrap_err().raw_os_error(),
        Some(libc::ENOTDIR)
    );
    let fixture = Fixture::new();
    fixture.mkdir("/etc");
    symlink("y2linux", fixture.path("/etc/y2linux")).unwrap();
    assert_eq!(
        plan(&fixture.root).unwrap_err().raw_os_error(),
        Some(libc::ELOOP)
    );
}

#[test]
fn every_capability_the_kernel_knows_is_dropped() {
    // The kernel answers EINVAL for the first number it does not know.
    let kernel = |known: u32, dropped: &mut Vec<u32>| {
        drop_capabilities(&mut |number| {
            if number >= known {
                return Err(errno(libc::EINVAL));
            }
            dropped.push(number);
            Ok(())
        })
    };
    for known in [1, 38, 41, 64] {
        let mut dropped = Vec::new();
        kernel(known, &mut dropped).unwrap();
        assert_eq!(dropped, (0..known).collect::<Vec<_>>());
    }
    assert!(kernel(0, &mut Vec::new()).is_err(), "none at all");
    for refused in [0, 7, 40] {
        let result = drop_capabilities(&mut |number| match number {
            n if n == refused => Err(errno(libc::EPERM)),
            n if n > 40 => Err(errno(libc::EINVAL)),
            _ => Ok(()),
        });
        assert_eq!(result.unwrap_err().raw_os_error(), Some(libc::EPERM));
    }
}

const SETTLED: &str = "Name:\ty2-platform\nUid:\t991\t991\t991\t991\nGid:\t991\t991\t991\t991\n\
    Groups:\t28 29 991 992 993 \nCapInh:\t0000000000000000\nCapPrm:\t0000000000000000\n\
    CapEff:\t0000000000000000\nCapBnd:\t0000000000000000\nCapAmb:\t0000000000000000\n\
    NoNewPrivs:\t1\nSeccomp:\t0\n";

#[test]
fn root_that_comes_back_is_a_failure() {
    let refused = &mut || Err(errno(libc::EPERM));
    let status = || Ok(SETTLED.to_owned());
    assert_eq!(look_back(refused, &status), Ok(()));
    let error = look_back(&mut || Ok(()), &status).unwrap_err();
    assert_eq!(error, "root came back");
}

#[test]
fn the_look_back_wants_exactly_the_player() {
    let mut refused = || Err(errno(libc::EPERM));
    let mut look = |text: String| look_back(&mut refused, &|| Ok(text.clone()));
    for name in [
        "Uid",
        "Gid",
        "Groups",
        "CapInh",
        "CapPrm",
        "CapEff",
        "CapBnd",
        "CapAmb",
        "NoNewPrivs",
    ] {
        let start = format!("{name}:");
        let line = SETTLED.lines().find(|l| l.starts_with(&start)).unwrap();
        for (what, text) in [("missing", ""), ("empty", &*start), ("odd", "zz\n")] {
            let error = look(SETTLED.replace(line, text)).unwrap_err();
            assert!(error.contains(name), "{name} {what}: {error}");
        }
    }
    for (from, to) in [
        ("Uid:\t991\t991\t991\t991", "Uid:\t991\t991\t0\t991"),
        ("Uid:\t991\t991\t991\t991", "Uid:\t991\t991\t991\t0"),
        ("Uid:\t991\t991\t991\t991", "Uid:\t991\t991"),
        ("Gid:\t991\t991\t991\t991", "Gid:\t991\t991\t0\t991"),
        ("28 29 991", "0 28 29 991"),
        ("28 29 991", "28 991"),
        ("992 993", "992 993 1000"),
        ("CapInh:\t0000000000000000", "CapInh:\t0000000000000001"),
        ("CapPrm:\t0000000000000000", "CapPrm:\t000001ffffffffff"),
        ("CapEff:\t0000000000000000", "CapEff:\t0000000000200000"),
        ("CapBnd:\t0000000000000000", "CapBnd:\t0000010000000000"),
        ("CapAmb:\t0000000000000000", "CapAmb:\t0000000000000001"),
        ("CapAmb:\t0000000000000000", "CapAmb:\t0000 0000"),
        ("CapAmb:\t0000000000000000", "CapAmb:\tnone"),
        ("NoNewPrivs:\t1", "NoNewPrivs:\t0"),
    ] {
        assert!(SETTLED.contains(from));
        assert!(look(SETTLED.replace(from, to)).is_err(), "{to}");
    }
    assert!(look(String::new()).is_err());
    let unread = look_back(&mut refused, &|| Err(errno(libc::ENOENT)));
    assert_eq!(unread.unwrap_err(), "errno 2");
}

/// The look back with only number `at` of the line `name` changed to `wrong`.
fn one_wrong(name: &str, at: usize, wrong: &str) {
    let start = format!("{name}:\t");
    let line = SETTLED.lines().find(|l| l.starts_with(&start)).unwrap();
    let mut numbers: Vec<_> = line[start.len()..].split('\t').collect();
    numbers[at] = wrong;
    let text = SETTLED.replace(line, &format!("{start}{}", numbers.join("\t")));
    let error = look_back(&mut || Err(errno(libc::EPERM)), &|| Ok(text.clone())).unwrap_err();
    assert_eq!(error, format!("{name} {}", numbers.join(" ")));
}

#[test]
fn no_user_number_may_be_wrong() {
    for at in 0..4 {
        one_wrong("Uid", at, "0");
        one_wrong("Uid", at, "1000");
    }
}

#[test]
fn no_group_number_may_be_wrong() {
    for at in 0..4 {
        one_wrong("Gid", at, "0");
        one_wrong("Gid", at, "1000");
    }
}

#[test]
fn no_inheritable_capability_may_be_left() {
    one_wrong("CapInh", 0, "0000000000000001");
}

#[test]
fn no_permitted_capability_may_be_left() {
    one_wrong("CapPrm", 0, "0000000000200000");
}

#[test]
fn no_effective_capability_may_be_left() {
    one_wrong("CapEff", 0, "0000000000000080");
}

#[test]
fn no_bounding_capability_may_be_left() {
    one_wrong("CapBnd", 0, "0000010000000000");
}

#[test]
fn no_ambient_capability_may_be_left() {
    one_wrong("CapAmb", 0, "0000000000000001");
}

#[test]
fn only_the_player_can_be_started() {
    let routed = |args: &[&str]| match crate::cli::parse(args) {
        crate::cli::Outcome::Parsed(canonical) => {
            let canonical: Vec<&str> = canonical.iter().map(String::as_str).collect();
            crate::commands::route(&canonical).is_some()
        }
        _ => false,
    };
    assert!(routed(&["player-start"]), "no command");
    for more in ["/bin/sh", "root", "0", "--user", "--program=/bin/sh"] {
        assert!(!routed(&["player-start", more]), "{more}");
        assert!(!routed(&["player-start", "--", more]), "-- {more}");
        assert!(crate::commands::route(&["player-start", more]).is_none());
    }
}

#[test]
fn a_failure_is_the_players_fatal_record() {
    for (step, message) in [
        ("groups", "The app has the wrong rights."),
        ("mark", "The app has the wrong rights."),
        ("program", "The app cannot be started."),
    ] {
        let record = failed(step, "errno 1");
        // reborn-supervise looks for these two in the last line of the error output.
        assert!(record.contains(r#""event":"fatal""#), "{record}");
        assert!(record.contains(&format!(r#""message":"{message}""#)));
        assert!(!record.contains('\n'));
        let read: serde_json::Value = serde_json::from_str(&record).unwrap();
        assert_eq!(
            read,
            serde_json::json!({"event": "fatal", "level": "ERROR", "reason": "other",
                "message": message, "subsystem": "startup",
                "details": {"step": step, "error": "errno 1"}})
        );
    }
}

// ---- the start itself, in a child -----------------------------------------------------------

const CHILD: &str = "Y2_PLAYER_START_TEST";

/// Not a test of its own: what `started` runs, and what turns into the player.
#[test]
fn the_start_itself() {
    let Some(base) = std::env::var_os(CHILD) else {
        return;
    };
    let root = Root::fixture(base);
    let limits = fs::read_to_string("/proc/self/limits").unwrap();
    let realtime = limits.lines().find(|l| l.contains("realtime priority"));
    if !is_root() || realtime.is_none_or(|l| !l.contains(" 0 ")) {
        std::process::exit(i32::from(run(&root).unwrap().code));
    }
    // Only the real root may raise a limit of 0, not the root of a container.
    let result = carry_out(plan(&root).unwrap(), &mut |step| match act(&root, step) {
        Err(error) if step == Step::RealtimeLimit && error == "errno 1" => Ok(()),
        other => other,
    });
    eprintln!("{}", fatal(&result.unwrap_err()));
    std::process::exit(125);
}

/// Starts a player that tells what it is, from a shell like the supervisor's: `before` runs there.
/// An empty line first, since the test's name may stand on the last one; and the status is read by
/// the shell itself, which blocks its signals while it starts another program.
fn started(fixture: &Fixture, before: &str) -> (Output, BTreeMap<String, String>) {
    fixture.put_mode(
        "/usr/bin/reborn",
        "#!/bin/sh\necho\necho \"pid: $$\"\necho \"umask: $(umask)\"\necho \"pwd: $(pwd)\"\n\
         env | sed 's/^/env /; s/=/: /'\nwhile read -r l; do echo \"$l\"; done </proc/$$/status\n\
         for fd in /proc/$$/fd/*; do echo \"fd ${fd##*/}: $(readlink $fd)\"; done\n\
         grep 'realtime priority' /proc/$$/limits | sed 's/priority  */priority: /'\n\
         echo told >&2\nexit 7\n",
        0o755,
    );
    let test = "commands::service::player::tests::the_start_itself";
    let script = format!(
        "umask 077; cd \"$1\"; trap '' INT QUIT; exec 7<\"$0\" 8>/dev/null; {before} \
         exec $as \"$0\" --exact {test} --nocapture --test-threads=1"
    );
    let output = Command::new("sh")
        .args(["-c", &script])
        .arg(std::env::current_exe().unwrap())
        .arg(fixture.base())
        .env(CHILD, fixture.base())
        .env("FROM_ROOT", "x")
        .env("HOME", "/root")
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let told = text
        .lines()
        .filter_map(|l| l.split_once(':'))
        .map(|(name, value)| {
            let words: Vec<&str> = value.split_whitespace().collect();
            (name.to_owned(), words.join(" "))
        })
        .collect();
    (output, told)
}

fn last_line(output: &Output) -> String {
    let text = String::from_utf8_lossy(&output.stderr);
    text.lines().last().unwrap_or_default().to_owned()
}

#[test]
fn without_the_mark_the_player_gets_all_it_gets_today() {
    let fixture = Fixture::new();
    let own = fs::read_to_string("/proc/self/status").unwrap();
    let (output, told) = started(&fixture, "");
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(last_line(&output), "told");
    for name in ["Uid", "Gid", "Groups", "CapEff", "CapBnd", "NoNewPrivs"] {
        let line = own.lines().find(|l| l.starts_with(&format!("{name}:")));
        let words: Vec<_> = line.unwrap().split_whitespace().skip(1).collect();
        assert_eq!(told[name], words.join(" "), "{name}");
    }
    assert_eq!(told["env HOME"], "/root");
    assert_eq!(told["env FROM_ROOT"], "x");
    assert_eq!(told["umask"], "0077");
    assert_eq!(Path::new(&told["pwd"]), fixture.base());
    assert!(told.contains_key("fd 7") && told.contains_key("fd 8"));
}

#[test]
fn a_missing_player_is_named_with_and_without_the_mark() {
    for fixture in [Fixture::new(), marked()] {
        let mark = fixture.exists(MARK);
        if mark && !is_root() {
            continue;
        }
        let (output, _) = started(&fixture, "rm usr/bin/reborn;");
        assert_eq!(output.status.code(), Some(125), "{output:?}");
        let expected = failed("program", "errno 2");
        assert_eq!(last_line(&output), expected, "mark: {mark}");
    }
}

#[test]
fn whoever_may_not_become_the_player_starts_nothing() {
    if is_root() {
        return; // the next two
    }
    let (output, told) = started(&marked(), "");
    assert_eq!(output.status.code(), Some(125), "{output:?}");
    assert!(!told.contains_key("Uid"), "the player ran: {told:?}");
    let line = last_line(&output);
    assert!(line.contains(r#""event":"fatal""#), "{line}");
    assert!(line.contains(r#""error":"errno 1""#), "{line}");
}

#[test]
fn the_started_program_is_991_without_capabilities() {
    if !is_root() {
        eprintln!("not root: the_started_program_is_991_without_capabilities did not run");
        return;
    }
    let fixture = marked();
    fixture.mkdir("/data/reborn");
    chown(fixture.path("/data/reborn"), Some(991), Some(991)).unwrap();
    let (output, told) = started(&fixture, "echo $$;");
    assert_eq!(output.status.code(), Some(7), "{output:?}");
    assert_eq!(last_line(&output), "told");
    for (name, value) in [
        ("Uid", "991 991 991 991"),
        ("Gid", "991 991 991 991"),
        ("Groups", "28 29 991 992 993"),
        ("CapInh", "0000000000000000"),
        ("CapPrm", "0000000000000000"),
        ("CapEff", "0000000000000000"),
        ("CapBnd", "0000000000000000"),
        ("CapAmb", "0000000000000000"),
        ("NoNewPrivs", "1"),
        ("SigBlk", "0000000000000000"),
        ("umask", "0077"),
        ("pwd", "/"),
    ] {
        assert_eq!(told[name], value, "{name}");
    }
    // The shell's INT and QUIT, ignored as in the supervisor's background job. Signals from 32 on
    // are the C library's, which this test's own way to start a shell ignores.
    let ignored = u64::from_str_radix(&told["SigIgn"], 16).unwrap();
    assert_eq!(ignored & 0x7fff_ffff, 0b110, "{ignored:x}");
    let text = String::from_utf8_lossy(&output.stdout);
    let shell = text.lines().next().unwrap();
    assert_eq!(told["pid"], shell, "a child, not the same process");
    let environment: Vec<_> = told
        .iter()
        .filter_map(|(name, value)| Some((name.strip_prefix("env ")?, value.as_str())))
        .filter(|(name, _)| *name != "PWD" && *name != "_") // the test player's own shell's
        .collect();
    assert_eq!(
        environment,
        [
            ("HOME", "/data/reborn"),
            ("LOGNAME", "reborn"),
            ("PATH", "/usr/sbin:/usr/bin:/sbin:/bin"),
            ("USER", "reborn"),
        ]
    );
    assert!(told.contains_key("fd 2"));
    assert!(!told.contains_key("fd 7") && !told.contains_key("fd 8"));
    let realtime = &told["Max realtime priority"];
    match realtime.as_str() {
        "1 1" => {}
        "0 0" => eprintln!("a container's root: the limit for real-time priority was not set"),
        other => panic!("{other}"),
    }
}

#[test]
fn root_without_a_right_it_needs_starts_nothing() {
    if !is_root() {
        eprintln!("not root: root_without_a_right_it_needs_starts_nothing did not run");
        return;
    }
    for (right, step) in [
        ("setpcap", "capabilities"),
        ("setgid", "groups"),
        ("setuid", "user"),
    ] {
        let lacks = format!("as='setpriv --bounding-set=-{right} --inh-caps=-{right}';");
        let (output, told) = started(&marked(), &lacks);
        assert_eq!(output.status.code(), Some(125), "{right}: {output:?}");
        assert!(!told.contains_key("Uid"), "{right}: the player ran");
        let expected = failed(step, "errno 1");
        assert_eq!(last_line(&output), expected, "{right}");
    }
    // A root that keeps its capabilities when it changes its user is seen.
    let keeps = "as='setpriv --securebits=+no_setuid_fixup';";
    let (output, told) = started(&marked(), keeps);
    assert_eq!(output.status.code(), Some(125), "{output:?}");
    assert!(!told.contains_key("Uid"), "the player ran");
    let expected = failed("look back", "root came back");
    assert_eq!(last_line(&output), expected);
}
