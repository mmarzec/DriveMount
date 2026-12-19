// SPDX-License-Identifier: GPL-3.0-or-later

//! How long saving and loading an image take (plan M5-07): a disk filled with this many GiB of
//! data that is not zeros, in files of 256 MiB, saved to a folder and read back with every check.
//!
//! `cargo run --release -p drivemount-ram --example image -- <folder> 1 4 8`
//!
//! The save is timed from the snapshot to the replace, with `sync_all` (`FlushFileBuffers`), so it
//! is the disk's write rate. The load reads a file Windows has just written, so it mostly comes from
//! its cache: a cold read is slower, by how much the disk reads slower than memory.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::ops::ControlFlow;
use std::path::PathBuf;
use std::time::{Instant, SystemTime};

use drivemount_ram::{ImageFiles, ImageMeta, RamFs};
use drivemount_vfs::{Bytes, Disposition, OpenMode, RemoteFs, RemotePath};

const GIB: u64 = 1 << 30;
const FILE: u64 = 256 << 20;
const BLOCK: usize = 16 << 20;

async fn filled(gib: u64) -> RamFs {
    let fs = RamFs::new(gib * GIB + (64 << 20));
    for file in 0..gib * GIB / FILE {
        let path = RemotePath::new(&format!("/file{file:03}")).unwrap();
        let handle = fs
            .open(&path, OpenMode::write(Disposition::CreateNew))
            .await
            .unwrap();
        for block in 0..FILE / BLOCK as u64 {
            // Never a page of zeros, which an image leaves out.
            let byte = (file * 31 + block) as u8 | 1;
            fs.write(
                &handle,
                block * BLOCK as u64,
                Bytes::from(vec![byte; BLOCK]),
            )
            .await
            .unwrap();
        }
        fs.close(handle).await.unwrap();
    }
    fs
}

#[tokio::main(flavor = "multi_thread")]
async fn main() {
    let mut args = std::env::args().skip(1);
    let folder = PathBuf::from(args.next().expect("image <folder> <GiB>..."));
    let sizes: Vec<u64> = args.map(|size| size.parse().unwrap()).collect();
    for gib in sizes {
        let fs = filled(gib).await;
        let files = ImageFiles::new(folder.clone(), false, format!("bench-{gib}gib"));
        let meta = ImageMeta {
            capacity: fs.capacity(),
            generation: 1,
            saved_at: SystemTime::now(),
        };
        let started = Instant::now();
        let snapshot = fs.snapshot();
        let held = snapshot.held_lock_for();
        let length = tokio::task::block_in_place(|| files.save(&snapshot, meta, |_| {})).unwrap();
        let saved = started.elapsed();
        drop(snapshot);
        let capacity = fs.capacity();
        drop(fs);

        // The file alone, read as the load reads it, to tell the disk's part from the reader's.
        let started = Instant::now();
        let mut file = std::fs::File::open(files.image()).unwrap();
        let mut buffer = vec![0u8; 4 << 20];
        while std::io::Read::read(&mut file, &mut buffer).unwrap() > 0 {}
        let raw = started.elapsed();

        let started = Instant::now();
        let loaded =
            tokio::task::block_in_place(|| files.load(capacity, |_| ControlFlow::Continue(())))
                .unwrap()
                .unwrap();
        let read = started.elapsed();
        assert_eq!(loaded.header.data_bytes, gib * GIB);
        drop(loaded);
        std::fs::remove_file(files.image()).unwrap();

        let rate = |secs: f64| (length as f64 / (1 << 20) as f64) / secs;
        println!(
            "{gib} GiB: image {:.2} GiB; save {:.2} s ({:.0} MiB/s, lock held {held:?}); load {:.2} s ({:.0} MiB/s; reading the file alone {:.2} s)",
            length as f64 / GIB as f64,
            saved.as_secs_f64(),
            rate(saved.as_secs_f64()),
            read.as_secs_f64(),
            rate(read.as_secs_f64()),
            raw.as_secs_f64(),
        );
    }
}
