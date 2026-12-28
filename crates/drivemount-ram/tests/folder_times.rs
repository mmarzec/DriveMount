// SPDX-License-Identifier: GPL-3.0-or-later

//! A folder's modified time is when an entry last came, went or was renamed, as on NTFS and on a
//! server. Backup and sync programs go by it.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::time::{Duration, SystemTime};

use drivemount_ram::RamFs;
use drivemount_vfs::{AttrChanges, AttrTarget, Bytes, Disposition, OpenMode, RemoteFs, RemotePath};

const LONG_AGO: SystemTime = SystemTime::UNIX_EPOCH;

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

async fn create(fs: &RamFs, file: &str) {
    let mode = OpenMode::write(Disposition::CreateNew);
    let handle = fs.open(&path(file), mode).await.unwrap();
    fs.close(handle).await.unwrap();
}

/// Which of the folders were changed since this was last asked, putting their times back.
async fn changed(fs: &RamFs) -> Vec<&'static str> {
    let mut changed = Vec::new();
    for folder in ["/", "/a", "/b"] {
        let now = fs.stat(&path(folder)).await.unwrap().mtime.unwrap();
        if now != LONG_AGO {
            assert!(now.elapsed().unwrap() < Duration::from_secs(60));
            changed.push(folder);
        }
        let back = AttrChanges {
            mtime: Some(LONG_AGO),
            ..AttrChanges::default()
        };
        let target = path(folder);
        fs.set_attr(AttrTarget::Path(&target), back).await.unwrap();
    }
    changed
}

#[tokio::test]
async fn a_folders_time_follows_its_entries() {
    let fs = RamFs::new(1 << 20);
    fs.mkdir(&path("/a")).await.unwrap();
    fs.mkdir(&path("/b")).await.unwrap();
    changed(&fs).await;

    create(&fs, "/a/file").await;
    assert_eq!(changed(&fs).await, ["/a"]);
    fs.mkdir(&path("/a/dir")).await.unwrap();
    assert_eq!(changed(&fs).await, ["/a"]);
    fs.rename(&path("/a/file"), &path("/a/other"), false)
        .await
        .unwrap();
    assert_eq!(changed(&fs).await, ["/a"]);
    fs.rename(&path("/a/other"), &path("/b/other"), false)
        .await
        .unwrap();
    assert_eq!(changed(&fs).await, ["/a", "/b"]);
    fs.remove_dir(&path("/a/dir")).await.unwrap();
    assert_eq!(changed(&fs).await, ["/a"]);

    // What is in a file is not the folder's affair, and nor is a call that fails.
    let mode = OpenMode::write(Disposition::OpenExisting);
    let handle = fs.open(&path("/b/other"), mode).await.unwrap();
    fs.write(&handle, 0, Bytes::from_static(b"data"))
        .await
        .unwrap();
    fs.close(handle).await.unwrap();
    fs.mkdir(&path("/b/other")).await.unwrap_err();
    fs.remove_file(&path("/b/none")).await.unwrap_err();
    assert!(changed(&fs).await.is_empty());

    // A disk that is loaded again has the times it was saved with.
    let loaded = RamFs::from_snapshot(&fs.snapshot(), 1 << 20).unwrap();
    assert!(changed(&loaded).await.is_empty());

    fs.remove_file(&path("/b/other")).await.unwrap();
    assert_eq!(changed(&fs).await, ["/b"]);
}
