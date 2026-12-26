//! Made-up images whose numbers would cost memory or time without a limit. Each is read by a child
//! of its own with little memory and time.
// SPDX-License-Identifier: GPL-2.0-only
use super::*;
use std::{
    io::Write,
    path::PathBuf,
    process::Command,
    sync::atomic::{AtomicU32, Ordering},
};

const IMAGE: &str = "Y2_TEST_IMAGE";
/// The child's address space; the test program itself takes much of it.
const KIB: u32 = 256 << 10;
const SECONDS: &str = "20";
const BLOCK: usize = 4096;

/// What a child found, as text.
fn found(name: &str, bytes: &[u8], length: u64) -> String {
    static NUMBER: AtomicU32 = AtomicU32::new(0);
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    let path: PathBuf =
        std::env::temp_dir().join(format!("y2-image-{}-{number}", std::process::id()));
    let mut file = File::create(&path).unwrap();
    file.write_all(bytes).unwrap();
    file.set_len(length.max(bytes.len() as u64)).unwrap();
    let limited = format!("ulimit -v {KIB}; exec \"$0\" \"$@\"");
    let child = "commands::service::image::image_tests::read_in_a_child";
    let output = Command::new("timeout")
        .args([SECONDS, "sh", "-c", &limited])
        .arg(std::env::current_exe().unwrap())
        .args(["--exact", child, "--nocapture", "--test-threads", "1"])
        .env(IMAGE, &path)
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_ne!(output.status.code(), Some(124), "{name}: without an end");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let line = text.lines().find_map(|l| l.split_once("found "));
    let errors = String::from_utf8_lossy(&output.stderr);
    line.unwrap_or_else(|| panic!("{name}: {} {errors}", output.status))
        .1
        .to_owned()
}

#[test]
fn read_in_a_child() {
    let Some(path) = std::env::var_os(IMAGE) else {
        return;
    };
    let read = Image::open(Path::new(&path))
        .and_then(Ext4::new)
        .and_then(|mut fs| fs.read("/a", 1 << 20));
    println!("found {:?}", read.map(|data| data.len()));
}

fn put(image: &mut [u8], at: usize, bytes: &[u8]) {
    image[at..at + bytes.len()].copy_from_slice(bytes);
}

fn half(image: &mut [u8], at: usize, value: u16) {
    put(image, at, &value.to_le_bytes());
}

fn word(image: &mut [u8], at: usize, value: u32) {
    put(image, at, &value.to_le_bytes());
}

/// Of an extent node: the logical block, the length or the child's block, the block.
type Entry = (u32, u32, u32);

/// A node with its entries.
fn node(image: &mut [u8], at: usize, depth: u16, entries: &[Entry]) {
    half(image, at, 0xF30A);
    half(image, at + 2, entries.len() as u16);
    half(image, at + 6, depth);
    for (i, (logical, second, block)) in entries.iter().enumerate() {
        let e = at + 12 + 12 * i;
        word(image, e, *logical);
        if depth != 0 {
            word(image, e + 4, *second);
            word(image, e + 8, *block);
        } else {
            half(image, e + 4, *second as u16);
            word(image, e + 8, *block);
        }
    }
}

const TABLE: usize = 2;
const DIRECTORY: u32 = 3;
const FILE: u32 = 4;
/// The first block no one uses.
const FREE: usize = 5;

fn inode(number: usize) -> usize {
    TABLE * BLOCK + (number - 1) * 256
}

/// The smallest ext4 with `/a`, inode 12, of 5000 bytes in blocks 4 and none.
fn ext4() -> Vec<u8> {
    let mut image = vec![0u8; 16 * BLOCK];
    let sb = 1024;
    half(&mut image, sb + 56, 0xEF53);
    word(&mut image, sb + 24, 2);
    word(&mut image, sb + 40, 16);
    word(&mut image, sb + 76, 1);
    half(&mut image, sb + 88, 256);
    word(&mut image, sb + 96, 0x42);
    word(&mut image, BLOCK + 8, TABLE as u32);
    for (number, mode, size, block) in [
        (2, S_IFDIR, BLOCK as u32, DIRECTORY),
        (12, S_IFREG, 5000, FILE),
    ] {
        let at = inode(number);
        half(&mut image, at, mode);
        word(&mut image, at + 4, size);
        word(&mut image, at + 0x20, 0x80000);
        node(&mut image, at + 0x28, 0, &[(0, 1, block)]);
    }
    let entry = DIRECTORY as usize * BLOCK;
    word(&mut image, entry, 12);
    half(&mut image, entry + 4, BLOCK as u16);
    image[entry + 6] = 1;
    image[entry + 8] = b'a';
    image
}

/// A sparse image: its block size, chunk count and total blocks, then the chunks as they are.
fn sparse(block: u32, count: u32, total: u32, chunks: &[u8]) -> Vec<u8> {
    let mut out = 0xED26_FF3Au32.to_le_bytes().to_vec();
    for v in [1u16, 0, 28, 12] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    for v in [block, total, count, 0] {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out.extend_from_slice(chunks);
    out
}

fn chunk(kind: u16, blocks: u32, size: u32) -> Vec<u8> {
    let mut out = kind.to_le_bytes().to_vec();
    out.extend_from_slice(&[0, 0]);
    out.extend_from_slice(&blocks.to_le_bytes());
    out.extend_from_slice(&size.to_le_bytes());
    out
}

fn refused(reason: &str) -> String {
    format!("Err(Value({reason:?}))")
}

/// Guard: what the others change one number of can be read.
#[test]
fn the_made_up_image_is_read() {
    assert_eq!(found("raw", &ext4(), 0), "Ok(5000)");
    let image = ext4();
    let size = 12 + image.len() as u32;
    let mut chunks = chunk(RAW, 16, size);
    chunks.extend_from_slice(&image);
    let packed = sparse(BLOCK as u32, 1, 16, &chunks);
    assert_eq!(found("sparse", &packed, 0), "Ok(5000)");
}

#[test]
fn chunks_of_no_size_are_refused() {
    let image = sparse(4096, u32::MAX, 0, &chunk(DONT_CARE, 0, 0));
    assert_eq!(found("no size", &image, 0), refused("sparse_chunk_count"));
    for (kind, size) in [(DONT_CARE, 0), (DONT_CARE, 16), (FILL, 12), (CRC, 0)] {
        let image = sparse(4096, 1, 0, &chunk(kind, 0, size));
        let answer = found("size", &image, 0);
        assert_eq!(answer, refused("sparse_chunk_size"), "{kind:x} {size}");
    }
}

/// Guard: a checksum has no data, whatever number of blocks it names.
#[test]
fn blocks_of_a_checksum_are_not_there() {
    let mut chunks = chunk(CRC, 1, 16);
    chunks.extend_from_slice(&[0; 4]);
    chunks.extend(chunk(DONT_CARE, 15, 12));
    let image = sparse(4096, 2, 16, &chunks);
    assert_eq!(found("gap", &image, 0), refused("image_offset_outside"));
}

#[test]
fn more_chunks_than_any_image_has_are_refused() {
    let many = 300_000;
    let chunks = chunk(DONT_CARE, 0, 12).repeat(many as usize);
    let image = sparse(4096, many, 0, &chunks);
    assert_eq!(found("chunks", &image, 0), refused("sparse_chunk_count"));
}

#[test]
fn blocks_no_image_has_are_refused() {
    for block in [0, 4, 512, 4100, 1 << 17, 1 << 31, u32::MAX - 3] {
        let image = sparse(block, 1, 1, &chunk(DONT_CARE, 1, 12));
        let answer = found("block", &image, 0);
        assert_eq!(answer, refused("unsupported_sparse_image"), "{block}");
    }
}

/// A block may not be as large as a file with a hole of 8 GiB: the folder's extents are in block 0,
/// which holds everything.
#[test]
fn a_file_system_block_is_never_large() {
    for log in [20, 3, 22, 64, 65, u32::MAX] {
        let mut image = ext4();
        word(&mut image, 1024 + 24, log);
        // The group's table is in the hole, so inode 2 is the second one from the start.
        half(&mut image, 256, S_IFDIR);
        word(&mut image, 256 + 4, BLOCK as u32);
        word(&mut image, 256 + 0x20, 0x80000);
        node(&mut image, 256 + 0x28, 1, &[(0, 0, 0)]);
        let answer = found("log", &image, 8 << 30);
        assert_eq!(answer, refused("ext4_layout"), "{log}");
    }
}

#[test]
fn inodes_and_groups_no_image_has_are_refused() {
    let cases: [(usize, &[u8]); 7] = [
        (40, &0u32.to_le_bytes()),
        (40, &u32::MAX.to_le_bytes()),
        (88, &0u16.to_le_bytes()),
        (88, &127u16.to_le_bytes()),
        (88, &300u16.to_le_bytes()),
        (88, &u16::MAX.to_le_bytes()),
        (88, &8192u16.to_le_bytes()),
    ];
    for (at, bytes) in cases {
        let mut image = ext4();
        put(&mut image, 1024 + at, bytes);
        let answer = found("inode", &image, 0);
        assert_eq!(answer, refused("ext4_layout"), "{at} {bytes:?}");
    }
    for size in [1u16, 31, 48, 2048, u16::MAX] {
        let mut image = ext4();
        word(&mut image, 1024 + 96, 0xC2);
        half(&mut image, 1024 + 254, size);
        assert_eq!(found("group", &image, 0), refused("ext4_layout"), "{size}");
    }
}

/// `/a`'s extents: the inode's own node, then the nodes from block 5 on.
fn with_extents(root: (u16, &[Entry]), below: &[(u16, Vec<Entry>)]) -> Vec<u8> {
    let mut image = ext4();
    let at = inode(12);
    word(&mut image, at + 4, 1 << 20);
    node(&mut image, at + 0x28, root.0, root.1);
    for (i, (depth, entries)) in below.iter().enumerate() {
        node(&mut image, (FREE + i) * BLOCK, *depth, entries);
    }
    image
}

#[test]
fn an_extent_node_that_leads_to_itself_ends() {
    let to = |block: u32| vec![(0, block, 0); 340];
    let free = FREE as u32;
    let itself = with_extents((1, &[(0, free, 0)]), &[(1, to(free))]);
    let answer = found("itself", &itself, 0);
    assert_eq!(answer, refused("ext4_extent_header"));
    // A node below one of its own level, which would end by itself.
    let level = [(1, vec![(0, free + 1, 0)]), (0, vec![(0, 1, FILE)])];
    let answer = found("level", &with_extents((1, &[(0, free, 0)]), &level), 0);
    assert_eq!(answer, refused("ext4_extent_header"));
    // Every level is right, but each leads 340 times to the next.
    let chain: Vec<_> = (1..5)
        .map(|i| (5 - i as u16, to(free + i)))
        .chain([(0, vec![])])
        .collect();
    let answer = found("chain", &with_extents((5, &[(0, free, 0)]), &chain), 0);
    assert_eq!(answer, refused("ext4_extent_header"));
}

#[test]
fn extents_out_of_order_are_refused() {
    let cases: [&[Entry]; 3] = [
        &[(0, 2, 4), (1, 1, 4)],
        &[(1, 1, 4), (0, 1, 4)],
        &[(0, 0, 4), (0, 1, 4)],
    ];
    for entries in cases {
        let answer = found("order", &with_extents((0, entries), &[]), 0);
        assert_eq!(answer, refused("ext4_extent_header"), "{entries:?}");
    }
}

/// Room kept behind the end of a file is no error and not looked at.
#[test]
fn extents_behind_the_end_are_left_out() {
    let entries = [(0, 1, 4), (256, 1, 4), (300, 32768 + 5, 4)];
    let image = with_extents((0, &entries), &[]);
    assert_eq!(found("behind", &image, 0), "Ok(1048576)");
    let free = FREE as u32;
    let root = [(0, free, 0), (256, u32::MAX, 0)];
    let image = with_extents((1, &root), &[(0, vec![(0, 1, FILE)])]);
    assert_eq!(found("node behind", &image, 0), "Ok(1048576)");
}

/// Guard: block maps that lead to themselves end with the file's size.
#[test]
fn a_block_map_that_leads_to_itself_ends() {
    let mut image = ext4();
    let at = inode(12);
    word(&mut image, at + 0x20, 0);
    word(&mut image, at + 4, 1 << 20);
    for i in 0..15 {
        word(&mut image, at + 0x28 + 4 * i, FREE as u32);
    }
    for i in 0..BLOCK / 4 {
        word(&mut image, FREE * BLOCK + 4 * i, FREE as u32);
    }
    assert_eq!(found("map", &image, 0), "Ok(1048576)");
}

#[test]
fn a_large_folder_is_refused() {
    for size in [(1 << 20) + 1, 1 << 24, u32::MAX] {
        let mut image = ext4();
        word(&mut image, inode(2) + 4, size);
        let answer = found("folder", &image, 0);
        assert_eq!(answer, refused("ext4_file_too_large"), "{size}");
    }
}

/// Guard: whatever one number says, the child ends within its memory.
#[test]
fn any_number_changed_ends() {
    let good = ext4();
    let places = [
        1024 + 20,
        1024 + 24,
        1024 + 40,
        1024 + 88,
        1024 + 96,
        BLOCK + 8,
    ]
    .into_iter()
    .chain((0..60).step_by(12).map(|i| inode(2) + i))
    .chain((0..24).step_by(4).map(|i| DIRECTORY as usize * BLOCK + i));
    for at in places {
        for value in [0, u32::MAX, 0x8000_0001] {
            let mut image = good.clone();
            word(&mut image, at, value);
            let answer = found("changed", &image, 1 << 33);
            assert!(answer.starts_with("Ok") || answer.starts_with("Err"));
        }
    }
}
