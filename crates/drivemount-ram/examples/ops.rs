// SPDX-License-Identifier: GPL-3.0-or-later

//! What one `RamFs` call costs against `MemFs`, in process, with 8 threads as WinFsp's dispatcher
//! has (plan M5-03: the M5-01 speed numbers hold). Through a drive, each call also pays the trip
//! from the kernel and the adapter, which this leaves out.
//!
//! `cargo run --release -p drivemount-ram --example ops -- ram` (or `mem` for `MemFs`), and
//! `-- snapshot` for how long a snapshot holds the lock with 100,100 entries (M5-07: under 1 ms),
//! and the longest a write waits meanwhile.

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

    let secs = timed(1, |_| {
        let fs = Arc::clone(&fs);
        async move {
            let mode = OpenMode::write(Disposition::CreateNew);
            let handle = fs.open(&path("/log"), mode).await.unwrap();
            let line = Bytes::from(vec![1u8; 100]);
            for i in 0..OPS {
                fs.write(&handle, i * 100, line.clone()).await.unwrap();
            }
            fs.close(handle).await.unwrap();
        }
    })
    .await;
    println!(
        "  append 100 B, 1 thread:                     {:>10.0} ops/s",
        OPS as f64 / secs
    );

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

/// 100 folders of 1,000 1 KiB files, snapshots taken while a writer rewrites a file in a loop:
/// how long each held the lock, how long it took in all, and the writer's longest call.
async fn snapshots() {
    let fs = Arc::new(RamFs::new(8 << 30));
    let data = Bytes::from(vec![1u8; 1024]);
    for d in 0..100 {
        let dir = format!("/d{d}");
        fs.mkdir(&path(&dir)).await.unwrap();
        for i in 0..1_000 {
            let handle = fs
                .open(
                    &path(&format!("{dir}/f{i}")),
                    OpenMode::write(Disposition::CreateNew),
                )
                .await
                .unwrap();
            fs.write(&handle, 0, data.clone()).await.unwrap();
            fs.close(handle).await.unwrap();
        }
    }
    let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let writer = {
        let (fs, stop) = (Arc::clone(&fs), Arc::clone(&stop));
        tokio::spawn(async move {
            let handle = fs
                .open(&path("/d0/f0"), OpenMode::write(Disposition::OpenExisting))
                .await
                .unwrap();
            let mut longest = std::time::Duration::ZERO;
            let mut writes = 0u64;
            while !stop.load(std::sync::atomic::Ordering::Relaxed) {
                let started = Instant::now();
                fs.write(&handle, 0, Bytes::from_static(b"x"))
                    .await
                    .unwrap();
                longest = longest.max(started.elapsed());
                writes += 1;
                tokio::task::yield_now().await;
            }
            (longest, writes)
        })
    };
    let mut held = Vec::new();
    let mut took = Vec::new();
    for _ in 0..20 {
        let started = Instant::now();
        let snapshot = fs.snapshot();
        took.push(started.elapsed());
        held.push(snapshot.held_lock_for());
        assert_eq!(snapshot.entries().len(), 100_101);
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    stop.store(true, std::sync::atomic::Ordering::Relaxed);
    let (longest, writes) = writer.await.unwrap();
    held.sort();
    took.sort();
    println!(
        "snapshot of 100,101 entries, 20 runs: lock held median {:?}, max {:?}; whole snapshot median {:?}, max {:?}",
        held[10], held[19], took[10], took[19]
    );
    println!("  a write in a loop meanwhile: {writes} writes, the longest {longest:?}");
}

#[tokio::main(flavor = "multi_thread", worker_threads = 8)]
async fn main() {
    // One file system per process: the one run second inherits the first one's freed heap and
    // runs slower, by up to half on 1 MiB writes.
    match std::env::args().nth(1).as_deref() {
        Some("ram") => bench("RamFs", Arc::new(RamFs::new(8 << 30))).await,
        Some("mem") => bench("MemFs", Arc::new(MemFs::new())).await,
        Some("snapshot") => snapshots().await,
        _ => eprintln!("ops ram|mem|snapshot"),
    }
}
