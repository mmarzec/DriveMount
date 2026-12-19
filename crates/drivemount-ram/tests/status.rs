// SPDX-License-Identifier: GPL-3.0-or-later

//! `RamFs::status` and `RamConnector`: what a mounted RAM disk says about itself (FR-RAM-04), and the
//! one file system a drive gets for its whole mount (FR-RAM-12).

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Duration;

use drivemount_ram::{RamConnector, RamFs};
use drivemount_vfs::{
    Bytes, Connector, Disposition, HostKeyDecision, HostKeyRequest, KbdIntRequest, LoginAnswer,
    LoginRequest, OpenMode, Prompter, Remember, RemoteFs, RemotePath, Secret, SecretRequest,
    async_trait,
};

fn path(text: &str) -> RemotePath {
    RemotePath::new(text).unwrap()
}

#[tokio::test]
async fn the_status_follows_whether_anything_is_on_the_disk_and_only_that() {
    let fs = RamFs::new(16 << 20);
    let mut status = fs.status();
    assert!(
        !status.borrow_and_update().holds_data,
        "a new disk is empty"
    );

    fs.mkdir(&path("/d")).await.unwrap();
    assert!(status.has_changed().unwrap());
    assert!(
        status.borrow_and_update().holds_data,
        "an empty folder counts"
    );

    // Writing more into a disk that holds data says nothing new.
    let file = path("/d/f");
    let handle = fs
        .open(&file, OpenMode::write(Disposition::CreateNew))
        .await
        .unwrap();
    for offset in 0..10 {
        fs.write(&handle, offset * 4096, Bytes::from(vec![1; 4096]))
            .await
            .unwrap();
    }
    assert!(
        !status.has_changed().unwrap(),
        "no news while it holds data"
    );

    // A removed file still open keeps its data until it is closed.
    fs.remove_file(&file).await.unwrap();
    fs.remove_dir(&path("/d")).await.unwrap();
    assert!(status.borrow().holds_data);
    fs.close(handle).await.unwrap();
    assert!(status.has_changed().unwrap());
    assert!(!status.borrow_and_update().holds_data, "empty again");

    // A change that fails changes nothing.
    assert!(fs.mkdir(&path("/missing/d")).await.is_err());
    assert!(!status.has_changed().unwrap());
}

#[tokio::test]
async fn a_disk_made_from_a_snapshot_starts_with_what_it_holds() {
    let fs = RamFs::new(16 << 20);
    fs.mkdir(&path("/d")).await.unwrap();
    let copy = RamFs::from_snapshot(&fs.snapshot(), 16 << 20).unwrap();
    assert!(copy.status().borrow().holds_data);
    let empty = RamFs::from_snapshot(&RamFs::new(1 << 20).snapshot(), 1 << 20).unwrap();
    assert!(!empty.status().borrow().holds_data);
}

/// A RAM disk asks nothing.
struct NoPrompts;

#[async_trait]
impl Prompter for NoPrompts {
    async fn secret(&self, _: SecretRequest) -> Option<(Secret<String>, Remember)> {
        unreachable!()
    }
    async fn login(&self, _: LoginRequest) -> Option<LoginAnswer> {
        unreachable!()
    }
    async fn keyboard_interactive(&self, _: KbdIntRequest) -> Option<Vec<Secret<String>>> {
        unreachable!()
    }
    async fn host_key(&self, _: HostKeyRequest) -> HostKeyDecision {
        unreachable!()
    }
}

#[tokio::test]
async fn every_connect_gives_the_same_file_system_and_the_probe_always_answers() {
    let connector = RamConnector::new(16 << 20);
    let first = connector.connect(&NoPrompts).await.unwrap();
    first.mkdir(&path("/kept")).await.unwrap();
    let second = connector.connect(&NoPrompts).await.unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    second.stat(&path("/kept")).await.unwrap();
    assert_eq!(connector.probe().await.unwrap(), Duration::ZERO);
    assert_eq!(connector.fs().capacity(), 16 << 20);
    assert!(connector.fs().status().borrow().holds_data);
}

#[tokio::test]
async fn a_loaded_disk_installed_before_the_first_connect_is_the_one_handed_out() {
    let connector = RamConnector::new(16 << 20);
    let loaded = Arc::new(RamFs::new(32 << 20));
    assert!(!connector.has_fs());
    assert!(connector.clone().install(Arc::clone(&loaded)).is_ok());
    assert!(connector.has_fs(), "clones share it");
    let fs = connector.connect(&NoPrompts).await.unwrap();
    fs.mkdir(&path("/seen")).await.unwrap();
    assert!(loaded.status().borrow().holds_data);
    assert!(
        connector.install(Arc::new(RamFs::new(1))).is_err(),
        "only once"
    );

    let handed_out = RamConnector::new(16 << 20);
    handed_out.connect(&NoPrompts).await.unwrap();
    assert!(handed_out.install(loaded).is_err(), "not after a connect");
}
