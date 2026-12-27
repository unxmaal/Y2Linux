//! Where a scenario keeps its files.
use std::path::{Path, PathBuf};

const MEMORY: &str = "/dev/shm";

/// A new folder for the scenario `name`; whoever asks removes it.
pub fn scenario(name: &str) -> PathBuf {
    let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let memory = on_memory(&mounts, MEMORY).then_some(Path::new(MEMORY));
    below(memory, name)
}

/// The last mount on `path` is the one in use.
fn on_memory(mounts: &str, path: &str) -> bool {
    let mut kinds = mounts.lines().filter_map(|line| {
        let mut words = line.split(' ').skip(1);
        (words.next() == Some(path)).then(|| words.next())?
    });
    kinds.next_back() == Some("tmpfs")
}

/// On the memory disk if it takes the folder: the 25 times faster clock counts a slow disk write 25
/// times.
fn below(memory: Option<&Path>, name: &str) -> PathBuf {
    // The time too: containers that share /dev/shm can have the same process number.
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default();
    let unique = format!("y2-radiod-{name}-{}-{}", std::process::id(), now.as_nanos());
    let made = |parent: &Path| {
        let dir = parent.join(&unique);
        std::fs::create_dir(&dir).map(|()| dir)
    };
    memory
        .and_then(|memory| made(memory).ok())
        .unwrap_or_else(|| made(&std::env::temp_dir()).expect("a scenario's folder"))
}

#[test]
fn a_memory_disk_is_told_from_another_mount() {
    let mounts = "tmpfs /dev tmpfs rw 0 0\nshm /dev/shm tmpfs rw,size=65536k 0 0\n";
    assert!(on_memory(mounts, MEMORY));
    assert!(!on_memory("tmpfs /dev tmpfs rw 0 0\n", MEMORY));
    let covered = format!("{mounts}/dev/sda1 /dev/shm ext4 rw 0 0\n");
    assert!(!on_memory(&covered, MEMORY));
}

#[test]
fn a_scenario_is_on_the_memory_disk_that_takes_it() {
    let usual = std::env::temp_dir();
    let memory = usual.join(format!("y2-radiod-memory-{}", std::process::id()));
    std::fs::create_dir_all(&memory).expect("memory");
    let chosen = [Some(memory.as_path()), Some(Path::new("/proc")), None];
    let dirs = chosen.map(|memory| below(memory, "folder"));
    let again = below(Some(&memory), "folder");
    let made = dirs.iter().chain([&again]).all(|dir| dir.is_dir());
    let parents = dirs.each_ref().map(|dir| dir.parent().map(Path::to_owned));
    for dir in dirs.iter().chain([&again, &memory]) {
        let _ = std::fs::remove_dir_all(dir);
    }
    assert!(made);
    assert_eq!(parents, [memory, usual.clone(), usual].map(Some));
    assert_ne!(again, dirs[0], "two runs meet");
}
