// SPDX-License-Identifier: GPL-3.0-or-later

//! Snapshots (spec §5.11, ADR-0006): taken while writes go on, each is one consistent state, and it
//! stays that state afterwards. Also the change counter a save relies on.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use drivemount_ram::{RamFs, Snapshot};
use drivemount_vfs::{
    AttrChanges, AttrTarget, Bytes, Disposition, FileKind, FsError, OpenMode, RemoteFs, RemotePath,
};

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

/// Every file's contents in a snapshot, by full path, and every directory's path with `None`.
fn contents(snapshot: &Snapshot) -> HashMap<String, Option<Vec<u8>>> {
    let mut paths: Vec<String> = Vec::new();
    let mut out = HashMap::new();
    for (index, entry) in snapshot.entries().iter().enumerate() {
        let full = if index == 0 {
            assert_eq!(entry.name(), "", "the root comes first");
            assert_eq!(entry.parent(), 0);
            String::new()
        } else {
            assert!(entry.parent() < index, "a parent before its children");
            format!("{}/{}", paths[entry.parent()], entry.name())
        };
        let attr = entry.attr();
        let data = (attr.kind == FileKind::File).then(|| {
            let mut data = vec![0; attr.size as usize];
            for (offset, run) in entry.runs() {
                let at = offset as usize;
                data[at..at + run.len()].copy_from_slice(run);
            }
            data
        });
        if attr.kind == FileKind::Dir {
            assert_eq!(entry.runs().count(), 0);
        }
        out.insert(
            if index == 0 {
                "/".to_owned()
            } else {
                full.clone()
            },
            data,
        );
        paths.push(full);
    }
    out
}

fn file<'a>(contents: &'a HashMap<String, Option<Vec<u8>>>, path: &str) -> Option<&'a [u8]> {
    contents.get(path).map(|data| data.as_deref().unwrap())
}

const WRITERS: usize = 4;
const DATA: usize = 256 * 1024;

async fn put(fs: &RamFs, file: &str, data: Vec<u8>) {
    let handle = fs
        .open(&path(file), OpenMode::write(Disposition::OpenOrCreate))
        .await
        .unwrap();
    fs.write(&handle, 0, Bytes::from(data)).await.unwrap();
    fs.close(handle).await.unwrap();
}

/// Writer `i` repeats, for k = 1, 2, …: its 4-page data file filled with k (one write), its
/// counter set to k, then k written to a new file renamed over `latest`. So in any state between
/// two calls, data is k or k + 1 where the counter is k, and `latest` is the counter or one less.
async fn writer(fs: Arc<RamFs>, i: usize, stop: Arc<AtomicBool>) -> u64 {
    let dir = format!("/w{i}");
    let mut k: u64 = 0;
    while !stop.load(Ordering::Relaxed) {
        k += 1;
        put(&fs, &format!("{dir}/data"), vec![k as u8; DATA]).await;
        put(&fs, &format!("{dir}/count"), k.to_le_bytes().to_vec()).await;
        put(&fs, &format!("{dir}/tmp"), k.to_le_bytes().to_vec()).await;
        fs.rename(
            &path(&format!("{dir}/tmp")),
            &path(&format!("{dir}/latest")),
            true,
        )
        .await
        .unwrap();
        tokio::task::yield_now().await;
    }
    k
}

fn number(bytes: &[u8]) -> u64 {
    u64::from_le_bytes(bytes.try_into().unwrap())
}

/// Checks the writers' invariants in one snapshot, and returns their counters.
fn check(contents: &HashMap<String, Option<Vec<u8>>>) -> Vec<u64> {
    (0..WRITERS)
        .map(|i| {
            let data = file(contents, &format!("/w{i}/data")).unwrap();
            let count = number(file(contents, &format!("/w{i}/count")).unwrap());
            assert_eq!(data.len(), DATA);
            let first = data[0];
            assert!(
                data.iter().all(|&byte| byte == first),
                "writer {i}: a torn write"
            );
            assert!(
                first == count as u8 || first == (count + 1) as u8,
                "writer {i}: data {first} with counter {count}"
            );
            match file(contents, &format!("/w{i}/latest")) {
                Some(latest) => {
                    let latest = number(latest);
                    assert!(
                        latest == count || latest + 1 == count,
                        "writer {i}: latest {latest} with counter {count}"
                    );
                }
                None => assert!(count <= 1, "writer {i}: latest missing at {count}"),
            }
            count
        })
        .collect()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn snapshots_taken_during_writes_are_consistent_and_stay_so() {
    let fs = Arc::new(RamFs::new(1 << 30));
    for i in 0..WRITERS {
        fs.mkdir(&path(&format!("/w{i}"))).await.unwrap();
        put(&fs, &format!("/w{i}/data"), vec![0; DATA]).await;
        put(&fs, &format!("/w{i}/count"), 0u64.to_le_bytes().to_vec()).await;
    }
    let stop = Arc::new(AtomicBool::new(false));
    let writers: Vec<_> = (0..WRITERS)
        .map(|i| tokio::spawn(writer(Arc::clone(&fs), i, Arc::clone(&stop))))
        .collect();

    let mut kept = Vec::new();
    let mut last = vec![0; WRITERS];
    let started = Instant::now();
    while started.elapsed() < Duration::from_secs(2) || last.iter().any(|&count| count < 20) {
        let snapshot = fs.snapshot();
        let seen = contents(&snapshot);
        let counts = check(&seen);
        for (now, before) in counts.iter().zip(&last) {
            assert!(now >= before, "a later snapshot went back");
        }
        last = counts;
        if kept.len() < 8 {
            kept.push((snapshot, seen));
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }

    stop.store(true, Ordering::Relaxed);
    for (i, writer) in writers.into_iter().enumerate() {
        let k = writer.await.unwrap();
        assert!(k >= 20, "writer {i} wrote only {k} rounds");
    }

    // The writes since did not reach the snapshots kept.
    for (snapshot, seen) in &kept {
        assert_eq!(&contents(snapshot), seen);
    }

    // A file system made from a snapshot holds what the snapshot does.
    let (snapshot, seen) = &kept[kept.len() - 1];
    let copy = RamFs::from_snapshot(snapshot, 1 << 30).unwrap();
    assert_eq!(&contents(&copy.snapshot()), seen);
    assert_eq!(copy.changes(), snapshot.changes());
    for (file, data) in seen {
        let Some(data) = data else { continue };
        let handle = copy.open(&path(file), OpenMode::read()).await.unwrap();
        assert_eq!(&copy.read(&handle, 0, 1 << 20).await.unwrap(), data);
        copy.close(handle).await.unwrap();
    }
}

#[tokio::test]
async fn a_snapshot_has_open_files_but_not_removed_ones() {
    let fs = RamFs::new(1 << 20);
    fs.mkdir(&path("/d")).await.unwrap();
    let open = fs
        .open(&path("/d/open"), OpenMode::write(Disposition::CreateNew))
        .await
        .unwrap();
    fs.write(&open, 0, Bytes::from_static(b"open"))
        .await
        .unwrap();
    let removed = fs
        .open(&path("/gone"), OpenMode::write(Disposition::CreateNew))
        .await
        .unwrap();
    fs.remove_file(&path("/gone")).await.unwrap();

    let seen = contents(&fs.snapshot());
    assert_eq!(seen.len(), 3, "{:?}", seen.keys());
    assert_eq!(file(&seen, "/d/open"), Some(&b"open"[..]));
    assert_eq!(seen.get("/d"), Some(&None));
    fs.close(open).await.unwrap();
    fs.close(removed).await.unwrap();
}

#[tokio::test]
async fn a_snapshot_keeps_names_attributes_and_holes() {
    let fs = RamFs::new(1 << 30);
    fs.mkdir(&path("/Dir")).await.unwrap();
    let handle = fs
        .open(
            &path("/Dir/a:b\\c"),
            OpenMode::write(Disposition::CreateNew),
        )
        .await
        .unwrap();
    fs.write(&handle, 200_000, Bytes::from_static(b"far"))
        .await
        .unwrap();
    let grow = AttrChanges {
        size: Some(1 << 30),
        read_only: Some(true),
        mtime: Some(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000)),
        ..AttrChanges::default()
    };
    let attr = fs
        .set_attr(AttrTarget::Handle(&handle), grow)
        .await
        .unwrap();
    fs.close(handle).await.unwrap();

    let snapshot = fs.snapshot();
    let entry = snapshot
        .entries()
        .iter()
        .find(|entry| entry.name() == "a:b\\c")
        .unwrap();
    assert_eq!(entry.attr(), attr);
    let runs: Vec<_> = entry.runs().collect();
    assert_eq!(runs.len(), 1, "one page, the holes left out");
    assert_eq!(runs[0].0, 196_608);
    assert_eq!(&runs[0].1[200_000 - 196_608..], b"far");
    assert_eq!(snapshot.data_bytes(), 200_003 - 196_608);

    let copy = RamFs::from_snapshot(&snapshot, 1 << 30).unwrap();
    assert_eq!(copy.stat(&path("/Dir/a:b\\c")).await.unwrap(), attr);
    assert_eq!(copy.stat(&path("/Dir")).await, fs.stat(&path("/Dir")).await);
    assert_eq!(copy.used(), fs.used());
}

#[tokio::test]
async fn the_change_counter_counts_changes_only() {
    let fs = RamFs::new(1 << 20);
    let mut last = fs.changes();
    let mut expect = |fs: &RamFs, changed: bool, what: &str| {
        let now = fs.changes();
        assert_eq!(now > last, changed, "{what}");
        last = now;
    };

    let handle = fs
        .open(&path("/f"), OpenMode::read_write(Disposition::CreateNew))
        .await
        .unwrap();
    expect(&fs, true, "create");
    fs.write(&handle, 0, Bytes::from_static(b"abc"))
        .await
        .unwrap();
    expect(&fs, true, "write");
    fs.write(&handle, 0, Bytes::new()).await.unwrap();
    expect(&fs, false, "an empty write");

    fs.read(&handle, 0, 10).await.unwrap();
    fs.stat(&path("/f")).await.unwrap();
    fs.fstat(&handle).await.unwrap();
    fs.read_dir(&RemotePath::root()).await.unwrap();
    fs.statfs().await.unwrap();
    fs.flush(&handle).await.unwrap();
    fs.find_name(&RemotePath::root(), "F")
        .await
        .unwrap()
        .unwrap();
    drop(fs.snapshot());
    let reader = fs.open(&path("/f"), OpenMode::read()).await.unwrap();
    fs.close(reader).await.unwrap();
    expect(&fs, false, "reads, lookups and opens");

    let same = fs.fstat(&handle).await.unwrap();
    let no_op = AttrChanges {
        size: Some(3),
        read_only: Some(false),
        mtime: same.mtime,
        atime: same.atime,
    };
    fs.set_attr(AttrTarget::Handle(&handle), no_op)
        .await
        .unwrap();
    expect(&fs, false, "set_attr to what is there");
    let older = AttrChanges {
        mtime: Some(std::time::UNIX_EPOCH),
        ..AttrChanges::default()
    };
    fs.set_attr(AttrTarget::Path(&path("/f")), older)
        .await
        .unwrap();
    expect(&fs, true, "a new time");
    let shrink = AttrChanges {
        size: Some(1),
        ..AttrChanges::default()
    };
    fs.set_attr(AttrTarget::Handle(&handle), shrink)
        .await
        .unwrap();
    expect(&fs, true, "a new size");
    fs.close(handle).await.unwrap();
    expect(&fs, false, "close");

    let truncate = fs
        .open(&path("/f"), OpenMode::write(Disposition::TruncateExisting))
        .await
        .unwrap();
    expect(&fs, true, "truncate on open");
    fs.close(truncate).await.unwrap();

    fs.mkdir(&path("/d")).await.unwrap();
    expect(&fs, true, "mkdir");
    assert_eq!(fs.mkdir(&path("/d")).await, Err(FsError::Exists));
    expect(&fs, false, "a failed mkdir");
    fs.rename(&path("/f"), &path("/d/f"), false).await.unwrap();
    expect(&fs, true, "rename");
    fs.remove_file(&path("/d/f")).await.unwrap();
    expect(&fs, true, "remove");
    fs.remove_dir(&path("/d")).await.unwrap();
    expect(&fs, true, "rmdir");
}

#[tokio::test]
async fn a_snapshot_of_100_000_files_is_quick() {
    let fs = RamFs::new(1 << 30);
    for dir in 0..100 {
        fs.mkdir(&path(&format!("/d{dir}"))).await.unwrap();
    }
    for file in 0..100_000 {
        let handle = fs
            .open(
                &path(&format!("/d{}/f{file}", file % 100)),
                OpenMode::write(Disposition::CreateNew),
            )
            .await
            .unwrap();
        fs.write(&handle, 0, Bytes::from_static(b"data"))
            .await
            .unwrap();
        fs.close(handle).await.unwrap();
    }
    let started = Instant::now();
    let snapshot = fs.snapshot();
    let took = started.elapsed();
    println!("snapshot of 100,100 entries: {took:?}");
    assert_eq!(snapshot.entries().len(), 100_101);
    // Generous, for debug builds and busy CI runners; the release build's time is in PROGRESS.md.
    assert!(took < Duration::from_secs(2), "took {took:?}");
}

/// FR-RAM-05: file operations wait only while a snapshot is taken, under 1 ms. The tree is read
/// after the lock has gone; under it, only a pointer per 256 entries is copied. Even a debug build
/// does that in microseconds for 100,000 entries: the best of five rules out a descheduled run.
#[tokio::test]
async fn a_snapshot_of_100_000_entries_holds_the_lock_under_a_millisecond() {
    let fs = RamFs::new(1 << 30);
    for d in 0..100 {
        fs.mkdir(&path(&format!("/d{d}"))).await.unwrap();
        for i in 0..1_000 {
            let handle = fs
                .open(
                    &path(&format!("/d{d}/f{i}")),
                    OpenMode::write(Disposition::CreateNew),
                )
                .await
                .unwrap();
            fs.close(handle).await.unwrap();
        }
    }
    let best = (0..5)
        .map(|_| {
            let snapshot = fs.snapshot();
            assert_eq!(snapshot.entries().len(), 100_101);
            snapshot.held_lock_for()
        })
        .min()
        .unwrap();
    assert!(
        best < Duration::from_millis(1),
        "held the lock for {best:?}"
    );
}
