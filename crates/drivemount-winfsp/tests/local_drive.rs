// SPDX-License-Identifier: GPL-3.0-or-later

//! A RAM disk's drive: `RamFs` straight under the adapter, with everything in Windows' cache while a
//! file is open (spec §5.11).

#![cfg(windows)]
#![allow(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

mod support;

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::os::windows::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use drivemount_ram::RamFs;
use drivemount_vfs::{Disposition, DriveLetter, OpenMode, RemoteFs};
use drivemount_win::files::flush_drive;
use drivemount_winfsp::{Caching, Volume, VolumeConfig};
use support::{free_letter, pattern, remote, start_on_a_free_letter, unique_slug};
use tokio::runtime::Runtime;

const CAPACITY: u64 = 64 << 20;

/// A RAM disk on a drive, which goes away with this value.
struct RamDisk {
    fs: Arc<RamFs>,
    volume: Volume,
    letter: DriveLetter,
    runtime: Runtime,
}

impl RamDisk {
    fn new() -> Self {
        Self::shown_as(true)
    }

    fn shown_as(network_drive: bool) -> Self {
        let runtime = Runtime::new().unwrap();
        let fs = Arc::new(RamFs::new(CAPACITY));
        let config = VolumeConfig {
            slug: unique_slug(),
            label: "DriveMount Test".to_owned(),
            file_system_name: "DM-RAM".to_owned(),
            op_timeout: Duration::from_secs(30),
            caching: Caching::Local,
            network_drive,
            threads: 0,
            read_only: false,
        };
        let volume = Volume::new(
            Arc::clone(&fs) as Arc<dyn RemoteFs>,
            config,
            runtime.handle().clone(),
        );
        let letter = start_on_a_free_letter(&volume);
        Self {
            fs,
            volume,
            letter,
            runtime,
        }
    }

    fn path(&self, relative: &str) -> PathBuf {
        PathBuf::from(format!(r"{}\{relative}", self.letter))
    }

    /// Creates a file straight in the file system, which no handle of the drive has open.
    fn put(&self, path: &str, data: &'static [u8]) {
        self.runtime.block_on(async {
            let mode = OpenMode::write(Disposition::CreateNew);
            let handle = self.fs.open(&remote(path), mode).await.unwrap();
            self.fs.write(&handle, 0, data.into()).await.unwrap();
            self.fs.close(handle).await.unwrap();
        });
    }

    /// What an image saved now would hold for a file.
    fn saved(&self, path: &str) -> Vec<u8> {
        let image = RamFs::from_snapshot(&self.fs.snapshot(), CAPACITY).unwrap();
        self.runtime.block_on(async {
            let handle = image.open(&remote(path), OpenMode::read()).await.unwrap();
            let mut data = Vec::new();
            loop {
                let offset = data.len() as u64;
                let bytes = image.read(&handle, offset, 1 << 20).await.unwrap();
                if bytes.is_empty() {
                    return data;
                }
                data.extend_from_slice(&bytes);
            }
        })
    }
}

impl Drop for RamDisk {
    fn drop(&mut self) {
        self.volume.stop();
    }
}

#[test]
fn copying_a_read_only_file_over_another_replaces_it() {
    let disk = RamDisk::new();
    let folder = tempfile::tempdir().unwrap();
    let source = folder.path().join("source");
    fs::write(&source, b"after").unwrap();
    let writable = fs::metadata(&source).unwrap().permissions();
    let mut read_only = writable.clone();
    read_only.set_readonly(true);
    fs::set_permissions(&source, read_only).unwrap();
    disk.put("/copy", b"before");

    let copied = fs::copy(&source, disk.path("copy"));
    fs::set_permissions(&source, writable).unwrap();
    copied.unwrap();
    assert_eq!(disk.saved("/copy"), b"after");
    assert!(
        fs::metadata(disk.path("copy"))
            .unwrap()
            .permissions()
            .readonly()
    );
}

#[test]
fn what_was_written_before_a_file_became_read_only_arrives() {
    let disk = RamDisk::new();
    disk.put("/file", b"before");
    let mut file = OpenOptions::new()
        .write(true)
        .open(disk.path("file"))
        .unwrap();
    // Stays in Windows' cache until the close, which has nobody to tell of a failure.
    file.write_all(b"AFT").unwrap();
    let mut permissions = file.metadata().unwrap().permissions();
    permissions.set_readonly(true);
    file.set_permissions(permissions).unwrap();
    drop(file);
    assert_eq!(disk.saved("/file"), b"AFTore");
}

/// A file a program keeps open for itself alone, with contents that only Windows' cache has.
fn open_unflushed(disk: &RamDisk, name: &str, data: &[u8]) -> File {
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .share_mode(0)
        .open(disk.path(name))
        .unwrap();
    file.write_all(data).unwrap();
    file
}

#[test]
fn flushing_the_drive_writes_out_files_still_open() {
    for network_drive in [true, false] {
        let disk = RamDisk::shown_as(network_drive);
        fs::create_dir(disk.path("dir")).unwrap();
        let data = pattern(300_000, 3);
        let _big = open_unflushed(&disk, "big", &data);
        let mut small = open_unflushed(&disk, r"dir\small", b"important");

        flush_drive(disk.letter).unwrap();
        assert!(disk.saved("/big") == data);
        assert_eq!(disk.saved("/dir/small"), b"important");

        // The file goes on as before, and so does the next flush.
        small.write_all(b", and more").unwrap();
        flush_drive(disk.letter).unwrap();
        assert_eq!(disk.saved("/dir/small"), b"important, and more");
    }
}

#[test]
fn stopping_the_drive_writes_out_files_still_open() {
    let disk = RamDisk::new();
    let data = pattern(300_000, 5);
    let _file = open_unflushed(&disk, "file", &data);
    disk.volume.stop();
    assert!(disk.saved("/file") == data);
}

#[test]
fn a_drive_that_is_not_there_cannot_be_flushed() {
    assert!(flush_drive(free_letter()).is_err());
}

/// Windows keeps the details of what is open on a RAM disk without a time limit. So this is of a folder
/// nobody has open; one that is shows its new time once it has been closed.
#[test]
fn a_folders_time_follows_its_entries() {
    for network_drive in [true, false] {
        let disk = RamDisk::shown_as(network_drive);
        let folder = disk.path("folder");
        fs::create_dir(&folder).unwrap();
        let time = || fs::metadata(&folder).unwrap().modified().unwrap();
        let mut last = time();
        let mut later = |what: &str| {
            let now = time();
            assert!(now > last, "{what}: {now:?} after {last:?}");
            last = now;
            std::thread::sleep(Duration::from_millis(20));
        };
        std::thread::sleep(Duration::from_millis(20));
        fs::write(folder.join("file"), "data").unwrap();
        later("a new file");
        fs::rename(folder.join("file"), folder.join("other")).unwrap();
        later("a rename");
        fs::remove_file(folder.join("other")).unwrap();
        later("a removal");
    }
}
