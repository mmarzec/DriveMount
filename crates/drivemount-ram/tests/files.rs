// SPDX-License-Identifier: GPL-3.0-or-later

//! Image files (spec §6.5, FR-RAM-05 to 07, M5-07): saved whole or not at all, even when the
//! process is killed half-way; loaded only when they pass their checks, and never changed by a
//! load; set aside by *Mount empty*.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::ops::ControlFlow;
use std::path::Path;
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant, UNIX_EPOCH};

use drivemount_ram::{ImageError, ImageFiles, ImageMeta, RamFs};
use drivemount_vfs::{Bytes, Disposition, OpenMode, RemoteFs, RemotePath};

const CAPACITY: u64 = 256 << 20;

fn meta(generation: u64) -> ImageMeta {
    ImageMeta {
        capacity: CAPACITY,
        generation,
        saved_at: UNIX_EPOCH + Duration::from_secs(generation),
    }
}

/// A disk holding `/file`, `len` bytes of `byte`.
fn disk(byte: u8, len: usize) -> RamFs {
    let fs = RamFs::new(CAPACITY);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let path = RemotePath::new("/file").unwrap();
        let handle = fs
            .open(&path, OpenMode::write(Disposition::CreateNew))
            .await
            .unwrap();
        fs.write(&handle, 0, Bytes::from(vec![byte; len]))
            .await
            .unwrap();
        fs.close(handle).await.unwrap();
    });
    fs
}

fn contents(fs: &RamFs) -> Vec<u8> {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    runtime.block_on(async {
        let path = RemotePath::new("/file").unwrap();
        let handle = fs.open(&path, OpenMode::read()).await.unwrap();
        let size = fs.fstat(&handle).await.unwrap().size;
        fs.read(&handle, 0, size as u32).await.unwrap().to_vec()
    })
}

fn load(files: &ImageFiles) -> Result<Option<RamFs>, ImageError> {
    files
        .load(CAPACITY, |_| ControlFlow::Continue(()))
        .map(|loaded| loaded.map(|loaded| loaded.fs))
}

#[test]
fn no_image_is_an_empty_disk_and_the_default_folder_is_made_at_the_first_save() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("ramdisks").join("id");
    let files = ImageFiles::new(folder.clone(), true, "id");
    assert!(load(&files).unwrap().is_none(), "no folder yet: a new disk");
    assert!(files.info().unwrap().is_none());
    assert!(!folder.exists(), "loading makes nothing");

    files
        .save(&disk(1, 10).snapshot(), meta(1), |_| {})
        .unwrap();
    assert!(files.image().is_file());
    assert_eq!(files.image().file_name().unwrap(), "id.dmram");
    assert!(!files.temporary().exists());
    assert_eq!(contents(&load(&files).unwrap().unwrap()), vec![1; 10]);
    let info = files.info().unwrap().unwrap();
    assert_eq!(info.header.generation, 1);
    assert_eq!(info.used, disk(1, 10).used());
}

#[test]
fn a_chosen_folder_that_is_not_there_is_refused_rather_than_mounted_empty() {
    let root = tempfile::tempdir().unwrap();
    let folder = root.path().join("usb");
    let files = ImageFiles::new(folder.clone(), false, "id");
    assert!(matches!(load(&files), Err(ImageError::FolderMissing(missing)) if missing == folder));
    assert!(matches!(files.info(), Err(ImageError::FolderMissing(_))));
    let error = files
        .save(&disk(1, 10).snapshot(), meta(1), |_| {})
        .unwrap_err();
    assert_eq!(
        error.kind(),
        std::io::ErrorKind::NotFound,
        "a chosen folder is not made"
    );
    assert!(!folder.exists());

    fs::create_dir(&folder).unwrap();
    assert!(
        load(&files).unwrap().is_none(),
        "there, with no image: a new disk"
    );
}

#[test]
fn a_damaged_image_is_refused_and_kept_and_mount_empty_sets_it_aside() {
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    files
        .save(&disk(1, 100_000).snapshot(), meta(1), |_| {})
        .unwrap();
    let mut bytes = fs::read(files.image()).unwrap();
    bytes[50_000] ^= 1;
    fs::write(files.image(), &bytes).unwrap();

    assert!(matches!(load(&files), Err(ImageError::Damaged(_))));
    assert_eq!(fs::read(files.image()).unwrap(), bytes, "kept as it was");

    // An older .bad is replaced.
    fs::write(files.bad(), b"older").unwrap();
    files.set_aside().unwrap();
    assert_eq!(fs::read(files.bad()).unwrap(), bytes);
    assert!(!files.image().exists());
    assert!(load(&files).unwrap().is_none(), "then it mounts empty");
    files.set_aside().unwrap();
    assert_eq!(
        fs::read(files.bad()).unwrap(),
        bytes,
        "nothing to set aside"
    );
}

#[test]
fn a_truncated_image_is_refused_and_kept() {
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    files
        .save(&disk(1, 100_000).snapshot(), meta(1), |_| {})
        .unwrap();
    let bytes = fs::read(files.image()).unwrap();
    fs::write(files.image(), &bytes[..bytes.len() / 2]).unwrap();
    assert!(matches!(load(&files), Err(ImageError::Damaged(_))));
    assert_eq!(fs::read(files.image()).unwrap().len(), bytes.len() / 2);
}

#[test]
fn an_image_too_big_for_the_disk_is_refused_and_kept() {
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    let fs = disk(1, 1 << 20);
    files.save(&fs.snapshot(), meta(1), |_| {}).unwrap();
    let before = fs::read(files.image()).unwrap();
    let result = files.load(1 << 20, |_| ControlFlow::Continue(()));
    assert!(
        matches!(result, Err(ImageError::TooBig { needs, capacity: 1_048_576 }) if needs == fs.used())
    );
    assert_eq!(fs::read(files.image()).unwrap(), before);
}

#[test]
fn a_save_replaces_the_image_and_a_temporary_file_left_behind() {
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    files
        .save(&disk(1, 10).snapshot(), meta(1), |_| {})
        .unwrap();
    fs::write(files.temporary(), vec![0xEE; 1 << 20]).unwrap();
    files
        .save(&disk(2, 20).snapshot(), meta(2), |_| {})
        .unwrap();
    assert!(!files.temporary().exists());
    let loaded = files
        .load(CAPACITY, |_| ControlFlow::Continue(()))
        .unwrap()
        .unwrap();
    assert_eq!(loaded.header.generation, 2);
    assert_eq!(contents(&loaded.fs), vec![2; 20]);
}

/// When set, `a_save_killed_half_way_leaves_the_previous_image` runs as the process to kill: it
/// saves a big disk into this folder, slowly, until it is killed.
const CHILD: &str = "DRIVEMOUNT_RAM_SAVE_CHILD";

fn save_slowly(folder: &Path) {
    let files = ImageFiles::new(folder.to_owned(), false, "id");
    let fs = disk(2, 64 << 20);
    files
        .save(&fs.snapshot(), meta(2), |_| {
            thread::sleep(Duration::from_millis(5))
        })
        .unwrap();
    // It should never get here: the parent kills it first.
    eprintln!("the save finished before the kill");
}

#[test]
fn a_save_killed_half_way_leaves_the_previous_image() {
    if let Some(folder) = std::env::var_os(CHILD) {
        save_slowly(Path::new(&folder));
        return;
    }
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    files
        .save(&disk(1, 100_000).snapshot(), meta(1), |_| {})
        .unwrap();
    let before = fs::read(files.image()).unwrap();

    let mut child = Command::new(std::env::current_exe().unwrap())
        .args([
            "a_save_killed_half_way_leaves_the_previous_image",
            "--exact",
            "--nocapture",
            "--test-threads=1",
        ])
        .env(CHILD, folder.path())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Wait for the copy to be part-written: past the writer's first 4 MiB block.
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        let written = fs::metadata(files.temporary()).map_or(0, |metadata| metadata.len());
        if written >= 8 << 20 {
            break;
        }
        assert!(Instant::now() < deadline, "the child never wrote 8 MiB");
        assert!(
            child.try_wait().unwrap().is_none(),
            "the child ended before the kill"
        );
        thread::sleep(Duration::from_millis(10));
    }
    child.kill().unwrap();
    child.wait().unwrap();

    assert!(files.temporary().exists(), "the copy was cut short");
    assert_eq!(
        fs::read(files.image()).unwrap(),
        before,
        "the image is as it was"
    );
    let loaded = files
        .load(CAPACITY, |_| ControlFlow::Continue(()))
        .unwrap()
        .unwrap();
    assert_eq!(loaded.header.generation, 1);
    assert_eq!(contents(&loaded.fs), vec![1; 100_000]);

    // The next save goes over what the killed one left.
    files
        .save(&disk(3, 10).snapshot(), meta(3), |_| {})
        .unwrap();
    assert!(!files.temporary().exists());
    assert_eq!(contents(&load(&files).unwrap().unwrap()), vec![3; 10]);
}

/// FR-RAM-11: a new folder takes the image with it, made first if it is the default one; the same
/// folder written another way, or no image, moves nothing.
#[test]
fn a_new_folder_takes_the_image_and_the_same_one_moves_nothing() {
    let root = tempfile::tempdir().unwrap();
    let chosen = ImageFiles::new(root.path().join("chosen"), false, "id");
    fs::create_dir(chosen.folder()).unwrap();
    let default = ImageFiles::new(root.path().join("ramdisks").join("id"), true, "id");
    let mover: drivemount_ram::Replace = |from, to| fs::rename(from, to);

    chosen.move_to(&default, mover).unwrap();
    assert!(!default.folder().exists(), "no image: nothing to move");

    chosen
        .save(&disk(5, 100).snapshot(), meta(1), |_| {})
        .unwrap();
    let same = ImageFiles::new(root.path().join("CHOSEN").join(""), false, "id");
    chosen
        .move_to(&same, |_, _| panic!("moved onto itself"))
        .unwrap();

    chosen.move_to(&default, mover).unwrap();
    assert!(!chosen.image().exists());
    assert_eq!(contents(&load(&default).unwrap().unwrap()), [5; 100]);

    // An older image where it goes is replaced; a failed move leaves the image where it was.
    chosen
        .save(&disk(6, 100).snapshot(), meta(2), |_| {})
        .unwrap();
    let refused = chosen.move_to(&default, |_, _| Err(std::io::Error::other("full")));
    assert!(refused.is_err());
    assert_eq!(contents(&load(&chosen).unwrap().unwrap()), [6; 100]);
    chosen.move_to(&default, mover).unwrap();
    assert_eq!(contents(&load(&default).unwrap().unwrap()), [6; 100]);
}

/// FR-PROF-07, spec §6.5: deleting the profile takes `<id>.dmram`, `.tmp` and `.bad`, and the
/// default folder once it is empty; another disk's files and a chosen folder stay.
#[test]
fn deleting_takes_every_file_of_the_disk_and_an_empty_default_folder() {
    let root = tempfile::tempdir().unwrap();
    let put_all = |files: &ImageFiles| {
        files
            .save(&disk(1, 100).snapshot(), meta(1), |_| {})
            .unwrap();
        fs::write(files.temporary(), b"left by a crash").unwrap();
        fs::write(files.bad(), b"set aside").unwrap();
    };
    let gone = |files: &ImageFiles| {
        !files.image().exists() && !files.temporary().exists() && !files.bad().exists()
    };

    let default = ImageFiles::new(root.path().join("ramdisks").join("id"), true, "id");
    default.delete_all().unwrap();
    assert!(!default.folder().exists(), "nothing there is no error");
    put_all(&default);
    default.delete_all().unwrap();
    assert!(gone(&default));
    assert!(!default.folder().exists(), "the empty default folder goes");
    assert!(root.path().join("ramdisks").is_dir(), "only the disk's own");

    // The default folder keeps what is not the disk's.
    put_all(&default);
    let notes = default.folder().join("notes.txt");
    fs::write(&notes, b"mine").unwrap();
    default.delete_all().unwrap();
    assert!(gone(&default));
    assert!(notes.is_file());

    // A chosen folder stays, with another disk's image.
    let chosen = ImageFiles::new(root.path().join("chosen"), false, "id");
    fs::create_dir(chosen.folder()).unwrap();
    let other = ImageFiles::new(chosen.folder().to_owned(), false, "other");
    put_all(&chosen);
    put_all(&other);
    chosen.delete_all().unwrap();
    assert!(gone(&chosen));
    assert!(other.image().is_file() && other.temporary().is_file() && other.bad().is_file());
    other.delete_all().unwrap();
    assert!(chosen.folder().is_dir(), "a chosen folder is never deleted");

    // One missing is not an error either: a USB disk that is not plugged in.
    ImageFiles::new(root.path().join("usb"), false, "id")
        .delete_all()
        .unwrap();
}

/// A file that cannot be deleted is the error, the others go all the same, and the folder stays.
#[test]
fn a_file_that_cannot_be_deleted_is_reported_and_the_others_still_go() {
    let root = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(root.path().join("ramdisks").join("id"), true, "id");
    files
        .save(&disk(1, 100).snapshot(), meta(1), |_| {})
        .unwrap();
    fs::write(files.bad(), b"set aside").unwrap();
    // A folder where the `.tmp` would be, which `remove_file` refuses on every platform.
    fs::create_dir(files.temporary()).unwrap();

    assert!(files.delete_all().is_err());
    assert!(!files.image().exists());
    assert!(!files.bad().exists());
    assert!(files.folder().is_dir());

    fs::remove_dir(files.temporary()).unwrap();
    files.delete_all().unwrap();
    assert!(!files.folder().exists(), "and it can be tried again");
}
