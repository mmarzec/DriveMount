// SPDX-License-Identifier: GPL-3.0-or-later

//! What one `RamFs` call costs against `MemFs`, in process, with 8 threads as WinFsp's dispatcher
//! has (plan M5-03: the M5-01 speed numbers hold). Through a drive, each call also pays the trip
//! from the kernel and the adapter, which this leaves out.
//!
//! `cargo run --release -p drivemount-ram --example ops -- ram` (or `mem` for `MemFs`)

#![allow(clippy::unwrap_used)]

use std::sync::Arc;
use std::time::Instant;

use drivemount_ram::RamFs;
use drivemount_vfs::{Bytes, Disposition, MemFs, OpenMode, RemoteFs, RemotePath};

const THREADS: usize = 8;
const FILE: u64 = 64 << 20;
const OPS: u64 = 200_000;
const SMALL: u64 = 100_000;

fn path(path: &str) -> RemotePath {
    RemotePath::new(path).unwrap()
}

/// A cheap random number generator, so the threads share nothing.
fn next(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

async fn timed<F, Fut>(threads: usize, work: F) -> f64
where
    F: Fn(usize) -> Fut,
    Fut: Future<Output = ()> + Send + 'static,
{
    let started = Instant::now();
    let tasks: Vec<_> = (0..threads).map(|t| tokio::spawn(work(t))).collect();
    for task in tasks {
        task.await.unwrap();
    }
    started.elapsed().as_secs_f64()
}

async fn bench(name: &str, fs: Arc<dyn RemoteFs>) {
    println!("{name}:");
    let block = Bytes::from(vec![7u8; 1 << 20]);
    for t in 0..THREADS {
        let handle = fs
            .open(
                &path(&format!("/data{t}")),
                OpenMode::write(Disposition::CreateNew),
            )
            .await
            .unwrap();
        for offset in (0..FILE).step_by(1 << 20) {
            // Split as the adapter would, by the session's max_write.
            let max = fs.capabilities().max_write as usize;
            for (index, chunk) in block.chunks(max).enumerate() {
                fs.write(
                    &handle,
                    offset + (index * max) as u64,
                    block.slice_ref(chunk),
                )
                .await
                .unwrap();
            }
        }
        fs.close(handle).await.unwrap();
    }

    for (write, threads) in [(false, 1), (false, THREADS), (true, 1), (true, THREADS)] {
        let secs = timed(threads, |t| {
            let fs = Arc::clone(&fs);
            async move {
                let mode = if write {
                    OpenMode::read_write(Disposition::OpenExisting)
                } else {
                    OpenMode::read()
                };
                let handle = fs.open(&path(&format!("/data{t}")), mode).await.unwrap();
                let data = Bytes::from(vec![t as u8; 4096]);
                let mut state = 0x9e37_79b9_7f4a_7c15 ^ t as u64;
                for _ in 0..OPS / threads as u64 {
                    let offset = next(&mut state) % (FILE / 4096) * 4096;
                    if write {
                        fs.write(&handle, offset, data.clone()).await.unwrap();
                    } else {
                        fs.read(&handle, offset, 4096).await.unwrap();
                    }
                }
                fs.close(handle).await.unwrap();
            }
        })
        .await;
        let kind = if write { "write" } else { "read" };
        println!(
            "  rand {kind} 4 KiB, {threads} thread(s), own files: {:>10.0} ops/s",
            OPS as f64 / secs
        );
    }

    for threads in [1, THREADS] {
        let secs = timed(threads, |t| {
            let fs = Arc::clone(&fs);
            let block = block.clone();
            async move {
                let file = path(&format!("/seq{threads}-{t}"));
                let handle = fs
                    .open(&file, OpenMode::write(Disposition::CreateNew))
                    .await
                    .unwrap();
                let max = fs.capabilities().max_write as usize;
                for offset in (0..FILE).step_by(1 << 20) {
                    for (index, chunk) in block.chunks(max).enumerate() {
                        fs.write(
                            &handle,
                            offset + (index * max) as u64,
                            block.slice_ref(chunk),
                        )
                        .await
                        .unwrap();
                    }
                }
                fs.close(handle).await.unwrap();
            }
        })
        .await;
        println!(
            "  seq write 1 MiB, {threads} thread(s), new files: {:>10.0} MiB/s",
            (FILE >> 20) as f64 * threads as f64 / secs
        );
        for t in 0..threads {
            fs.remove_file(&path(&format!("/seq{threads}-{t}")))
                .await
                .unwrap();
        }
    }

    for threads in [1, THREADS] {
        let secs = timed(threads, |t| {
            let fs = Arc::clone(&fs);
            async move {
                let dir = format!("/small{threads}-{t}");
                fs.mkdir(&path(&dir)).await.unwrap();
                let data = Bytes::from(vec![1u8; 1024]);
                for i in 0..SMALL / threads as u64 {
                    let file = path(&format!("{dir}/f{i:06}.txt"));
                    let handle = fs
                        .open(&file, OpenMode::write(Disposition::CreateNew))
                        .await
                        .unwrap();
                    fs.write(&handle, 0, data.clone()).await.unwrap();
                    fs.close(handle).await.unwrap();
                }
            }
        })
        .await;
        println!(
            "  create 100,000 1 KiB files, {threads} thread(s): {:>10.0} files/s",
            SMALL as f64 / secs
        );
    }
}

#[tokio::main(flavor = "multi_thread", worker_threads = 8)]
async fn main() {
    // One file system per process: the one run second inherits the first one's freed heap and
    // runs slower, by up to half on 1 MiB writes.
    match std::env::args().nth(1).as_deref() {
        Some("ram") => bench("RamFs", Arc::new(RamFs::new(8 << 30))).await,
        Some("mem") => bench("MemFs", Arc::new(MemFs::new())).await,
        _ => eprintln!("ops ram|mem"),
    }
}
