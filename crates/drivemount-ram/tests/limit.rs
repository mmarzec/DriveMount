// SPDX-License-Identifier: GPL-3.0-or-later

//! The size limit (FR-RAM-02, spec §5.11): what counts, and what happens just under, exactly at and
//! past it.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use drivemount_ram::{ENTRY_COST, PAGE_SIZE, RamFs};
use drivemount_vfs::{
    AttrChanges, AttrTarget, Bytes, Disposition, FsError, FsStats, OpenMode, RemoteFs,
    RemoteHandle, RemotePath,
};

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

/// The cost of an entry with this name.
fn entry(name: &str) -> u64 {
    ENTRY_COST + name.len() as u64
}

async fn create(fs: &RamFs, name: &str) -> RemoteHandle {
    fs.open(
        &path(&format!("/{name}")),
        OpenMode::read_write(Disposition::CreateNew),
    )
    .await
    .unwrap()
}

async fn write(fs: &RamFs, handle: &RemoteHandle, offset: u64, len: usize) -> Result<(), FsError> {
    fs.write(handle, offset, Bytes::from(vec![0xab; len])).await
}

async fn free(fs: &RamFs) -> u64 {
    let stats = fs.statfs().await.unwrap();
    assert_eq!(stats.total_bytes, fs.capacity());
    assert_eq!(stats.free_bytes, fs.capacity() - fs.used());
    stats.free_bytes
}

#[tokio::test]
async fn writes_just_under_exactly_at_and_past_the_limit() {
    const DATA: u64 = 3 * PAGE_SIZE + 100;
    let fs = RamFs::new(entry("f") + DATA);
    let handle = create(&fs, "f").await;
    assert_eq!(free(&fs).await, DATA);

    write(&fs, &handle, 0, (DATA - 1) as usize).await.unwrap();
    assert_eq!(free(&fs).await, 1, "just under");

    write(&fs, &handle, DATA - 1, 1).await.unwrap();
    assert_eq!(free(&fs).await, 0, "exactly at");

    let changes = fs.changes();
    assert_eq!(write(&fs, &handle, DATA, 1).await, Err(FsError::NoSpace));
    assert_eq!(
        fs.fstat(&handle).await.unwrap().size,
        DATA,
        "nothing written"
    );
    assert_eq!(fs.changes(), changes, "not counted as a change");

    // Bytes the file holds already can still be rewritten.
    fs.write(&handle, 10, Bytes::from_static(b"rewritten"))
        .await
        .unwrap();
    assert_eq!(fs.read(&handle, 10, 9).await.unwrap(), "rewritten");
    assert_eq!(free(&fs).await, 0);
}

#[tokio::test]
async fn a_write_that_does_not_fit_writes_nothing() {
    let fs = RamFs::new(entry("f") + 2 * PAGE_SIZE);
    let handle = create(&fs, "f").await;
    write(&fs, &handle, 0, 10).await.unwrap();

    // Two whole pages would fit beside nothing; beside the 10 bytes, the last byte does not.
    let too_big = write(&fs, &handle, 0, (2 * PAGE_SIZE + 1) as usize).await;
    assert_eq!(too_big, Err(FsError::NoSpace));
    assert_eq!(fs.fstat(&handle).await.unwrap().size, 10);
    assert_eq!(fs.read(&handle, 0, 20).await.unwrap(), vec![0xab; 10]);
    assert_eq!(free(&fs).await, 2 * PAGE_SIZE - 10);
}

#[tokio::test]
async fn a_page_holds_what_comes_before_the_last_byte_written_to_it() {
    let fs = RamFs::new(1 << 20);
    let handle = create(&fs, "f").await;
    let before = fs.used();
    write(&fs, &handle, 100, 1).await.unwrap();
    assert_eq!(fs.used() - before, 101);
    // Another page: a hole between costs nothing.
    write(&fs, &handle, 5 * PAGE_SIZE, 1).await.unwrap();
    assert_eq!(fs.used() - before, 102);
}

#[tokio::test]
async fn holes_and_growing_a_file_cost_nothing() {
    let fs = RamFs::new(1 << 20);
    let handle = create(&fs, "f").await;
    let before = fs.used();
    let huge = AttrChanges {
        size: Some(1 << 45),
        ..AttrChanges::default()
    };
    fs.set_attr(AttrTarget::Handle(&handle), huge)
        .await
        .unwrap();
    assert_eq!(fs.used(), before);
    assert_eq!(fs.read(&handle, 1 << 44, 4).await.unwrap(), vec![0; 4]);
}

#[tokio::test]
async fn creating_counts_the_entry_and_its_name() {
    let fs = RamFs::new(entry("a") + entry("dir"));
    fs.close(create(&fs, "a").await).await.unwrap();
    assert_eq!(fs.used(), entry("a"));

    let no_room = fs
        .open(&path("/dirx"), OpenMode::write(Disposition::CreateNew))
        .await;
    assert_eq!(no_room, Err(FsError::NoSpace));
    assert_eq!(fs.mkdir(&path("/dirx")).await, Err(FsError::NoSpace));
    assert_eq!(fs.stat(&path("/dirx")).await, Err(FsError::NotFound));

    fs.mkdir(&path("/dir")).await.unwrap();
    assert_eq!(free(&fs).await, 0, "exactly at");
    assert_eq!(
        fs.open(&path("/b"), OpenMode::write(Disposition::OpenOrCreate))
            .await,
        Err(FsError::NoSpace)
    );
    assert_eq!(fs.read_dir(&RemotePath::root()).await.unwrap().len(), 2);

    // Opening what exists needs no room.
    let handle = fs.open(&path("/a"), OpenMode::read()).await.unwrap();
    fs.close(handle).await.unwrap();
}

#[tokio::test]
async fn removing_and_truncating_give_space_back() {
    let fs = RamFs::new(1 << 20);
    let handle = create(&fs, "f").await;
    write(&fs, &handle, 0, 300_000).await.unwrap();
    assert_eq!(fs.used(), entry("f") + 300_000);

    let shrink = AttrChanges {
        size: Some(70_000),
        ..AttrChanges::default()
    };
    fs.set_attr(AttrTarget::Handle(&handle), shrink)
        .await
        .unwrap();
    assert_eq!(fs.used(), entry("f") + 70_000);

    fs.close(handle).await.unwrap();
    let handle = fs
        .open(&path("/f"), OpenMode::write(Disposition::TruncateExisting))
        .await
        .unwrap();
    assert_eq!(fs.used(), entry("f"));
    write(&fs, &handle, 0, 1000).await.unwrap();
    fs.close(handle).await.unwrap();

    fs.remove_file(&path("/f")).await.unwrap();
    assert_eq!(fs.used(), 0);
    fs.mkdir(&path("/d")).await.unwrap();
    fs.remove_dir(&path("/d")).await.unwrap();
    assert_eq!(fs.used(), 0);
}

#[tokio::test]
async fn a_removed_file_keeps_its_space_until_its_last_handle_closes() {
    let fs = RamFs::new(1 << 20);
    let first = create(&fs, "f").await;
    let second = fs.open(&path("/f"), OpenMode::read()).await.unwrap();
    write(&fs, &first, 0, 5000).await.unwrap();

    fs.remove_file(&path("/f")).await.unwrap();
    assert_eq!(fs.used(), 5000, "the entry is gone, the data is not");
    write(&fs, &first, 5000, 1000).await.unwrap();
    assert_eq!(fs.used(), 6000, "and it can still grow");

    fs.close(first).await.unwrap();
    assert_eq!(fs.used(), 6000);
    fs.close(second).await.unwrap();
    assert_eq!(fs.used(), 0);
}

#[tokio::test]
async fn a_rename_needs_room_only_for_a_longer_name() {
    let fs = RamFs::new(entry("ab") + 10);
    let handle = create(&fs, "ab").await;
    write(&fs, &handle, 0, 10).await.unwrap();
    fs.close(handle).await.unwrap();
    assert_eq!(free(&fs).await, 0);

    assert_eq!(
        fs.rename(&path("/ab"), &path("/abc"), false).await,
        Err(FsError::NoSpace)
    );
    assert_eq!(fs.stat(&path("/ab")).await.unwrap().size, 10, "left alone");

    fs.rename(&path("/ab"), &path("/a"), false).await.unwrap();
    assert_eq!(free(&fs).await, 1);
    fs.rename(&path("/a"), &path("/ab"), false).await.unwrap();
    assert_eq!(free(&fs).await, 0);
}

#[tokio::test]
async fn replacing_a_file_by_rename_gives_its_space_back_first() {
    // The way programs save: write a new copy beside the old one, then rename it over the old one.
    let fs = RamFs::new(entry("doc") + entry("doc.new") + 2000);
    let old = create(&fs, "doc").await;
    write(&fs, &old, 0, 1000).await.unwrap();
    fs.close(old).await.unwrap();
    let new = create(&fs, "doc.new").await;
    write(&fs, &new, 0, 1000).await.unwrap();
    fs.close(new).await.unwrap();
    assert_eq!(free(&fs).await, 0);

    fs.rename(&path("/doc.new"), &path("/doc"), true)
        .await
        .unwrap();
    assert_eq!(fs.used(), entry("doc") + 1000);
}

#[tokio::test]
async fn statfs_reports_the_limit_and_what_is_used() {
    let fs = RamFs::new(64 << 20);
    assert_eq!(
        fs.statfs().await.unwrap(),
        FsStats {
            total_bytes: 64 << 20,
            free_bytes: 64 << 20
        }
    );
    fs.mkdir(&path("/d")).await.unwrap();
    let handle = create(&fs, "d/f").await;
    write(&fs, &handle, 0, 1 << 20).await.unwrap();
    let used = entry("d") + entry("f") + (1 << 20);
    assert_eq!(fs.used(), used);
    assert_eq!(free(&fs).await, (64 << 20) - used);
}

#[tokio::test]
async fn a_snapshot_bigger_than_the_limit_is_refused() {
    let fs = RamFs::new(1 << 20);
    let handle = create(&fs, "f").await;
    write(&fs, &handle, 0, 1000).await.unwrap();
    let snapshot = fs.snapshot();
    assert!(RamFs::from_snapshot(&snapshot, entry("f") + 999).is_err());
    let copy = RamFs::from_snapshot(&snapshot, entry("f") + 1000).unwrap();
    assert_eq!(copy.used(), fs.used());
}
