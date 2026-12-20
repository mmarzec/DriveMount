// SPDX-License-Identifier: GPL-3.0-or-later

//! RAM disk images (ADR-0006, M5-07): what is written reads back as it was, attributes and odd
//! names included; a damaged, cut, newer or too big image is refused with the reason.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::ops::ControlFlow;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use drivemount_ram::{
    ENTRY_COST, IMAGE_VERSION, ImageError, ImageMeta, PAGE_SIZE, Progress, RamFs, Snapshot,
    read_image, read_image_info, write_image,
};
use drivemount_vfs::{
    AttrChanges, AttrTarget, Bytes, Disposition, FileKind, OpenMode, RemoteFs, RemotePath,
};

const GIB: u64 = 1 << 30;

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

async fn put(fs: &RamFs, file: &str, offset: u64, data: &[u8]) {
    let handle = fs
        .open(&path(file), OpenMode::write(Disposition::OpenOrCreate))
        .await
        .unwrap();
    fs.write(&handle, offset, Bytes::copy_from_slice(data))
        .await
        .unwrap();
    fs.close(handle).await.unwrap();
}

/// One entry as the file system shows it: its path, attributes, and the data it holds as runs,
/// pages of zeros left out (they read back the same, as holes).
#[derive(Debug, PartialEq, Eq)]
struct Seen {
    path: String,
    kind: FileKind,
    size: u64,
    perm: Option<u32>,
    mtime: Option<SystemTime>,
    atime: Option<SystemTime>,
    runs: Vec<(u64, Vec<u8>)>,
}

/// `time` to the 100 ns an image keeps, as Windows' own clock already is; other systems' clocks
/// tick in nanoseconds.
fn windows_time(time: SystemTime) -> SystemTime {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => UNIX_EPOCH + Duration::from_nanos((after.as_nanos() / 100 * 100) as u64),
        Err(_) => time,
    }
}

fn seen(snapshot: &Snapshot) -> Vec<Seen> {
    let mut paths: Vec<String> = Vec::new();
    let mut out: Vec<Seen> = snapshot
        .entries()
        .iter()
        .enumerate()
        .map(|(index, entry)| {
            let full = if index == 0 {
                String::new()
            } else {
                format!("{}/{}", paths[entry.parent()], entry.name())
            };
            paths.push(full.clone());
            let attr = entry.attr();
            Seen {
                path: if index == 0 { "/".to_owned() } else { full },
                kind: attr.kind,
                size: attr.size,
                perm: attr.perm,
                mtime: attr.mtime.map(windows_time),
                atime: attr.atime.map(windows_time),
                runs: entry
                    .runs()
                    .filter(|(_, run)| run.iter().any(|&byte| byte != 0))
                    .map(|(offset, run)| (offset, run.to_vec()))
                    .collect(),
            }
        })
        .collect();
    // The tree order of two snapshots of one tree may differ: compare by path.
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

fn meta(capacity: u64) -> ImageMeta {
    ImageMeta {
        capacity,
        generation: 7,
        saved_at: UNIX_EPOCH + Duration::from_millis(1_766_000_000_123),
    }
}

fn image(fs: &RamFs) -> Vec<u8> {
    let mut out = Vec::new();
    let length = write_image(&fs.snapshot(), meta(fs.capacity()), &mut out, |_| {}).unwrap();
    assert_eq!(length, out.len() as u64);
    out
}

fn load(image: &[u8], capacity: u64) -> Result<RamFs, ImageError> {
    read_image(image, capacity, |_| ControlFlow::Continue(())).map(|loaded| loaded.fs)
}

/// Writes `fs` as an image, reads it back, and checks that everything came back: the tree, the
/// attributes, the data, the space used, and what the header and `read_image_info` say.
fn round_trip(fs: &RamFs) -> RamFs {
    let bytes = image(fs);
    let info = read_image_info(&bytes[..]).unwrap();
    let loaded = read_image(&bytes[..], fs.capacity(), |_| ControlFlow::Continue(())).unwrap();
    assert_eq!(seen(&loaded.fs.snapshot()), seen(&fs.snapshot()));
    assert_eq!(loaded.header, info.header);
    assert_eq!(loaded.header.version, IMAGE_VERSION);
    assert_eq!(loaded.header.generation, 7);
    assert_eq!(loaded.header.capacity, fs.capacity());
    assert_eq!(loaded.header.saved_at, meta(0).saved_at);
    assert_eq!(loaded.header.entries, fs.snapshot().entries().len() as u64);
    assert_eq!(
        info.used,
        loaded.fs.used(),
        "what the info says the image takes"
    );
    assert_eq!(loaded.fs.changes(), 0);
    loaded.fs
}

#[tokio::test]
async fn an_empty_disk_comes_back_empty() {
    let fs = RamFs::new(16 << 20);
    let bytes = image(&fs);
    // Header, the root (47 bytes, no name) and trailer.
    assert_eq!(bytes.len(), 64 + 47 + 24);
    let loaded = round_trip(&fs);
    assert_eq!(loaded.used(), 0);
    assert!(!loaded.status().borrow().holds_data);
}

#[tokio::test]
async fn a_deep_tree_with_files_at_every_level_comes_back() {
    let fs = RamFs::new(GIB);
    let mut dir = String::new();
    for depth in 0..200 {
        dir = format!("{dir}/d{depth}");
        fs.mkdir(&path(&dir)).await.unwrap();
        put(
            &fs,
            &format!("{dir}/f.txt"),
            0,
            format!("level {depth}").as_bytes(),
        )
        .await;
        if depth % 10 == 0 {
            fs.mkdir(&path(&format!("{dir}/empty"))).await.unwrap();
            put(&fs, &format!("{dir}/nothing"), 0, b"").await;
        }
    }
    // A wide folder too.
    for i in 0..2_000 {
        put(&fs, &format!("/d0/n{i}"), 0, &[(i % 255 + 1) as u8; 300]).await;
    }
    let loaded = round_trip(&fs);
    assert_eq!(loaded.used(), fs.used());
    let deep = format!("{dir}/f.txt");
    let handle = loaded.open(&path(&deep), OpenMode::read()).await.unwrap();
    assert_eq!(
        &loaded.read(&handle, 0, 100).await.unwrap()[..],
        b"level 199"
    );
}

#[tokio::test]
async fn sparse_and_8_gib_files_keep_their_holes_and_size() {
    let fs = RamFs::new(GIB);
    // 8 GiB logical, with data at the start, in the middle (not on a page boundary) and the end.
    put(&fs, "/big", 0, b"start").await;
    put(&fs, "/big", 3 * GIB + 100, &[0xAB; 200_000]).await;
    put(&fs, "/big", 8 * GIB - 5, b"end!!").await;
    // A file whose size reaches past its last data.
    put(&fs, "/tail", 0, b"x").await;
    fs.set_attr(
        AttrTarget::Path(&path("/tail")),
        AttrChanges {
            size: Some(10 * PAGE_SIZE + 3),
            ..AttrChanges::default()
        },
    )
    .await
    .unwrap();
    let bytes = image(&fs);
    assert!(
        bytes.len() < 1 << 20,
        "holes are not written: {} bytes",
        bytes.len()
    );
    let loaded = round_trip(&fs);
    assert_eq!(loaded.stat(&path("/big")).await.unwrap().size, 8 * GIB);
    assert_eq!(
        loaded.stat(&path("/tail")).await.unwrap().size,
        10 * PAGE_SIZE + 3
    );
    let handle = loaded.open(&path("/big"), OpenMode::read()).await.unwrap();
    let middle = loaded.read(&handle, 3 * GIB, 300).await.unwrap();
    assert!(middle[..100].iter().all(|&byte| byte == 0));
    assert!(middle[100..].iter().all(|&byte| byte == 0xAB));
    assert_eq!(
        &loaded.read(&handle, 8 * GIB - 5, 10).await.unwrap()[..],
        b"end!!"
    );
}

#[tokio::test]
async fn pages_of_zeros_are_left_out_and_read_back_as_zeros() {
    let fs = RamFs::new(GIB);
    let mut data = vec![0u8; 4 * PAGE_SIZE as usize];
    data[2 * PAGE_SIZE as usize + 7] = 1;
    put(&fs, "/zeros", 0, &data).await;
    assert_eq!(fs.snapshot().data_bytes(), 4 * PAGE_SIZE);
    let bytes = image(&fs);
    let info = read_image_info(&bytes[..]).unwrap();
    assert_eq!(
        info.header.data_bytes, PAGE_SIZE,
        "only the page with a one in it"
    );
    let loaded = round_trip(&fs);
    assert_eq!(loaded.used(), fs.used() - 3 * PAGE_SIZE);
    let handle = loaded
        .open(&path("/zeros"), OpenMode::read())
        .await
        .unwrap();
    assert_eq!(
        &loaded.read(&handle, 0, data.len() as u32).await.unwrap()[..],
        &data[..]
    );
}

#[tokio::test]
async fn odd_names_attributes_and_times_come_back_exactly() {
    let fs = RamFs::new(GIB);
    let names = [
        "Readme.TXT",
        "readme.txt",
        "zażółć gęślą jaźń",
        "名前",
        "🦀 emoji",
        "\u{f022}private use\u{f03c}",
        " leading and trailing ",
        "dots...",
        &"x".repeat(255),
        &"ł".repeat(255),
    ];
    for name in names {
        put(&fs, &format!("/{name}"), 0, name.as_bytes()).await;
    }
    fs.mkdir(&path("/Folder")).await.unwrap();
    fs.mkdir(&path("/folder")).await.unwrap();
    let odd_time = UNIX_EPOCH + Duration::new(1_700_000_000, 123_456_700);
    let before_1970 = UNIX_EPOCH - Duration::new(86_400 * 365 * 50, 900);
    fs.set_attr(
        AttrTarget::Path(&path("/Readme.TXT")),
        AttrChanges {
            read_only: Some(true),
            mtime: Some(odd_time),
            atime: Some(before_1970),
            ..AttrChanges::default()
        },
    )
    .await
    .unwrap();
    fs.set_attr(
        AttrTarget::Path(&path("/Folder")),
        AttrChanges {
            mtime: Some(odd_time),
            ..AttrChanges::default()
        },
    )
    .await
    .unwrap();
    let loaded = round_trip(&fs);
    let attr = loaded.stat(&path("/Readme.TXT")).await.unwrap();
    assert_eq!(attr.perm, Some(0o444));
    assert_eq!(attr.mtime, Some(odd_time));
    assert_eq!(attr.atime, Some(before_1970));
    assert_eq!(
        loaded.stat(&path("/Folder")).await.unwrap().mtime,
        Some(odd_time)
    );
    assert_eq!(
        loaded
            .find_name(&RemotePath::root(), "ZAŻÓŁĆ GĘŚLĄ JAŹŃ")
            .await
            .unwrap(),
        Ok(Some("zażółć gęślą jaźń".to_owned()))
    );
}

#[tokio::test]
async fn progress_counts_up_to_the_data_and_can_stop_loading() {
    let fs = RamFs::new(GIB);
    put(&fs, "/a", 0, &[1; 3 * PAGE_SIZE as usize + 10]).await;
    put(&fs, "/b", 0, &[2; 100]).await;
    let total = 3 * PAGE_SIZE + 10 + 100;

    let mut written: Vec<Progress> = Vec::new();
    let mut bytes = Vec::new();
    write_image(&fs.snapshot(), meta(GIB), &mut bytes, |progress| {
        written.push(progress)
    })
    .unwrap();
    let mut read: Vec<Progress> = Vec::new();
    read_image(&bytes[..], GIB, |progress| {
        read.push(progress);
        ControlFlow::Continue(())
    })
    .unwrap();
    for steps in [&written, &read] {
        assert_eq!(steps.first().unwrap().done, 0);
        assert_eq!(steps.last().unwrap().done, total);
        assert!(steps.iter().all(|step| step.total == total));
        assert!(steps.windows(2).all(|pair| pair[0].done <= pair[1].done));
    }
    assert_eq!(read.last().unwrap().percent(), 100);
    assert_eq!(Progress { done: 2, total: 5 }.percent(), 40);
    assert_eq!(Progress { done: 0, total: 0 }.percent(), 100);

    let mut calls = 0;
    let cancelled = read_image(&bytes[..], GIB, |_| {
        calls += 1;
        if calls == 3 {
            ControlFlow::Break(())
        } else {
            ControlFlow::Continue(())
        }
    });
    assert!(matches!(cancelled, Err(ImageError::Cancelled)));
}

/// A load of 64 MiB or more takes its full pages from helper threads: what comes back is the same,
/// short pages included, and a cancel part-way stops them.
#[tokio::test(flavor = "multi_thread")]
async fn a_big_load_comes_back_the_same_and_can_be_stopped() {
    let fs = RamFs::new(GIB);
    let page = PAGE_SIZE as usize;
    for file in 0..20u8 {
        // 4 MiB and a bit: every file ends in a short page.
        let data: Vec<u8> = (0..64 * page + 100 + usize::from(file))
            .map(|i| (i % 251) as u8 ^ file | 1)
            .collect();
        put(&fs, &format!("/f{file}"), 0, &data).await;
    }
    let loaded = tokio::task::block_in_place(|| round_trip(&fs));
    assert_eq!(seen(&loaded.snapshot()).len(), 21);

    let bytes = image(&fs);
    let mut calls = 0;
    let cancelled = tokio::task::block_in_place(|| {
        read_image(&bytes[..], GIB, |_| {
            calls += 1;
            if calls == 500 {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(())
            }
        })
    });
    assert!(matches!(cancelled, Err(ImageError::Cancelled)));
}

/// A disk with something in every part of an image.
async fn sample() -> RamFs {
    let fs = RamFs::new(64 << 20);
    fs.mkdir(&path("/dir")).await.unwrap();
    put(&fs, "/dir/one", 0, &[1; 70_000]).await;
    put(&fs, "/two", 0, b"two").await;
    fs
}

fn assert_damaged(result: Result<RamFs, ImageError>, what: &str) {
    match result {
        Err(ImageError::Damaged(_)) => {}
        Err(other) => panic!("{what}: {other}"),
        Ok(_) => panic!("{what}: loaded"),
    }
}

#[tokio::test]
async fn a_changed_byte_anywhere_is_found() {
    let fs = sample().await;
    let bytes = image(&fs);
    // Every byte but the trailer's 4 reserved ones, which nothing reads.
    for at in 0..bytes.len() - 4 {
        let mut changed = bytes.clone();
        changed[at] ^= 0x10;
        assert_damaged(
            load(&changed, 64 << 20),
            &format!("byte {at} of {}", bytes.len()),
        );
    }
}

#[tokio::test]
async fn a_cut_image_is_found_wherever_it_is_cut() {
    let fs = sample().await;
    let bytes = image(&fs);
    for len in 0..bytes.len() {
        assert_damaged(load(&bytes[..len], 64 << 20), &format!("cut at {len}"));
    }
    let mut longer = bytes.clone();
    longer.push(0);
    assert_damaged(load(&longer, 64 << 20), "a byte past the end");
    assert_damaged(load(b"", 64 << 20), "an empty file");
    assert_damaged(
        load(
            b"PK\x03\x04 not an image at all, but long enough for a header....",
            64 << 20,
        ),
        "a zip",
    );
}

/// Rewrites the header's version and flags, and its CRC to match.
fn with_version(bytes: &[u8], version: u32, flags: u32) -> Vec<u8> {
    let mut bytes = bytes.to_vec();
    bytes[8..12].copy_from_slice(&version.to_le_bytes());
    bytes[12..16].copy_from_slice(&flags.to_le_bytes());
    let crc = crc32c(&bytes[..60]);
    bytes[60..64].copy_from_slice(&crc.to_le_bytes());
    bytes
}

/// CRC32C, bit by bit, to check the format without the writer's own code.
fn crc32c(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0x82F6_3B78
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

#[tokio::test]
async fn the_format_is_the_adr_s() {
    let fs = sample().await;
    let bytes = image(&fs);
    assert_eq!(&bytes[..8], b"DMRAMIMG");
    assert_eq!(crc32c(&bytes[..60]).to_le_bytes(), bytes[60..64]);
    let trailer = &bytes[bytes.len() - 24..];
    assert_eq!(&trailer[..8], b"DMRAMEND");
    assert_eq!(trailer[8..16], (bytes.len() as u64).to_le_bytes());
    assert_eq!(
        trailer[16..20],
        crc32c(&bytes[..bytes.len() - 24]).to_le_bytes()
    );
    assert_eq!(trailer[20..], [0; 4]);
    assert_eq!(bytes[56..60], [0; 4]);
}

#[tokio::test]
async fn a_newer_image_is_refused_as_newer() {
    let fs = sample().await;
    let bytes = image(&fs);
    for (version, flags) in [(IMAGE_VERSION + 1, 0), (IMAGE_VERSION, 1)] {
        let newer = with_version(&bytes, version, flags);
        assert!(
            matches!(load(&newer, 64 << 20), Err(ImageError::Newer { version: v, flags: f }) if v == version && f == flags)
        );
        assert!(matches!(
            read_image_info(&newer[..]),
            Err(ImageError::Newer { .. })
        ));
    }
    assert_damaged(load(&with_version(&bytes, 0, 0), 64 << 20), "version 0");
}

#[tokio::test]
async fn an_image_bigger_than_the_disk_is_refused_before_its_data_is_read() {
    let fs = sample().await;
    let bytes = image(&fs);
    let needs = fs.used();
    assert_eq!(needs, 3 * ENTRY_COST + 3 + 3 + 3 + 70_000 + 3);
    assert!(load(&bytes, needs).is_ok(), "exactly its size");
    match load(&bytes, needs - 1) {
        Err(ImageError::TooBig { needs: n, capacity }) => {
            assert_eq!((n, capacity), (needs, needs - 1));
        }
        other => panic!("{:?}", other.map(|_| ())),
    }
    // Only the header and the tree are read.
    let tree_end = 64 + 3 * 47 + "dir".len() + "one".len() + "two".len() + 47;
    assert!(matches!(
        load(&bytes[..tree_end], needs - 1),
        Err(ImageError::TooBig { .. })
    ));
}
