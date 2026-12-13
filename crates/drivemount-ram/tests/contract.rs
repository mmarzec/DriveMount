// SPDX-License-Identifier: GPL-3.0-or-later

//! `RamFs` against the contract every backend passes (spec §10.2).

use std::sync::Arc;

use drivemount_ram::RamFs;
use drivemount_vfs::{RemoteFs, RemotePath, contract};

const GIB: u64 = 1 << 30;

#[tokio::test]
async fn ramfs_passes_everything() {
    // The 1 GiB file, and room beside it.
    let fs = RamFs::new(2 * GIB);
    contract::run_all(&fs, &RemotePath::root()).await;
    assert_eq!(fs.used(), 0, "everything given back");
}

#[tokio::test]
async fn ramfs_passes_in_a_subdirectory_and_cleans_up() {
    let fs = RamFs::new(GIB);
    let root = RemotePath::new("/some").unwrap();
    fs.mkdir(&root).await.unwrap();
    contract::run_quick(&fs, &root).await;
    assert!(fs.read_dir(&root).await.unwrap().is_empty());
}

/// The suite's future has to move between worker threads, as the drive's will, and it has to work
/// behind `dyn`, which is how the engine holds a file system.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn suite_runs_on_worker_threads_behind_dyn() {
    let fs: Arc<dyn RemoteFs> = Arc::new(RamFs::new(GIB));
    tokio::spawn(async move { contract::run_quick(&*fs, &RemotePath::root()).await })
        .await
        .unwrap();
}
