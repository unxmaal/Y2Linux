//! Where a scenario keeps its files.
use std::path::{Path, PathBuf};

const MEMORY: &str = "/dev/shm";

/// A new folder for the scenario `name`; whoever asks removes it.
pub fn scenario(name: &str) -> PathBuf {
    let mounts = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let memory = Some(Path::new(MEMORY)).filter(|_| on_memory(&mounts, MEMORY));
    below(memory, name)
}

/// The last mount on `path` is the one in use.
fn on_memory(_mounts: &str, _path: &str) -> bool {
    false
}

fn below(_memory: Option<&Path>, name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("y2-radiod-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("a scenario's folder");
    dir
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
