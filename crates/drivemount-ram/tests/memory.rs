// SPDX-License-Identifier: GPL-3.0-or-later

//! What `RamFs` really takes from the heap, against what it counts (spec §5.11, plan M5-03): small
//! files take about their size, and `ENTRY_COST` covers the rest. A counting allocator sees every
//! allocation of this test binary, so the tests here run one at a time.

#![allow(unsafe_code)]
// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use drivemount_ram::{ENTRY_COST, RamFs};
use drivemount_vfs::{Bytes, Disposition, OpenMode, RemoteFs, RemotePath};

struct Counting;

static ALLOCATED: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes straight to the system allocator with the same arguments; the counter
// only adds and subtracts the sizes it was given.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCATED.fetch_add(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's contract for `alloc` is passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        ALLOCATED.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: `ptr` came from `System.alloc` with this layout, through `alloc` above.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        ALLOCATED.fetch_add(new_size, Ordering::Relaxed);
        ALLOCATED.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller's contract for `realloc` is passed on unchanged.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Counting = Counting;

/// Tests in one binary run on parallel threads, and each would see the others' allocations.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

const FILES: usize = 100_000;
const DIRS: usize = 100;

fn allocated() -> usize {
    ALLOCATED.load(Ordering::Relaxed)
}

/// `FILES` files of `size` bytes in `DIRS` folders, named as a program might, with a current-thread
/// runtime so nothing else allocates meanwhile. Returns the file system and the heap it took.
fn fill(size: usize) -> (RamFs, usize) {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let data = Bytes::from(vec![0x5a; size]);
    let before = allocated();
    let fs = RamFs::new(1 << 40);
    runtime.block_on(async {
        for dir in 0..DIRS {
            fs.mkdir(&RemotePath::new(&format!("/folder-{dir:03}")).unwrap())
                .await
                .unwrap();
        }
        for file in 0..FILES {
            let path = format!("/folder-{:03}/file-{file:06}.txt", file % DIRS);
            let path = RemotePath::new(&path).unwrap();
            let handle = fs
                .open(&path, OpenMode::write(Disposition::CreateNew))
                .await
                .unwrap();
            if size > 0 {
                fs.write(&handle, 0, data.clone()).await.unwrap();
            }
            fs.close(handle).await.unwrap();
        }
    });
    let taken = allocated() - before;
    (fs, taken)
}

fn report(what: &str, fs: &RamFs, taken: usize) {
    let entries = (FILES + DIRS) as f64;
    println!(
        "{what}: heap {:.1} MiB, counted {:.1} MiB; heap per entry beyond the data {:.0} B",
        taken as f64 / 1048576.0,
        fs.used() as f64 / 1048576.0,
        (taken as f64 - (fs.used() as f64 - entries * ENTRY_COST as f64)) / entries,
    );
}

#[test]
fn small_files_take_about_their_size() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (fs, taken) = fill(1024);
    report("100,000 files of 1 KiB", &fs, taken);

    // The plan's mark: well under 1 GiB. Whole 64 KiB pages would have taken 6.1 GiB.
    assert!(taken < 256 << 20, "took {taken} bytes");
    // What the limit counts covers what is taken, so the disk never uses more memory than its size,
    // and not by much, which would waste the user's size.
    let used = fs.used() as usize;
    assert!(used >= taken, "counted {used}, took {taken}");
    assert!(used <= taken * 5 / 4, "counted {used}, took {taken}");
}

#[test]
fn entry_cost_covers_an_empty_file() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let (fs, taken) = fill(0);
    report("100,000 empty files", &fs, taken);
    let used = fs.used() as usize;
    assert!(used >= taken, "counted {used}, took {taken}");
    assert!(used <= taken * 2, "counted {used}, took {taken}");
}

#[test]
fn removing_everything_gives_the_memory_back() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let before = allocated();
    let (fs, _) = fill(1024);
    drop(fs);
    let left = allocated().saturating_sub(before);
    assert!(left < 1 << 20, "{left} bytes still allocated");
}

#[test]
fn a_snapshot_copies_no_data() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|e| e.into_inner());
    let runtime = tokio::runtime::Builder::new_current_thread()
        .build()
        .unwrap();
    let fs = RamFs::new(1 << 40);
    let path = RemotePath::new("/big").unwrap();
    runtime.block_on(async {
        let handle = fs
            .open(&path, OpenMode::write(Disposition::CreateNew))
            .await
            .unwrap();
        let block = Bytes::from(vec![1; 1 << 20]);
        for index in 0..256 {
            fs.write(&handle, index << 20, block.clone()).await.unwrap();
        }
        fs.close(handle).await.unwrap();
    });

    let before = allocated();
    let snapshot = fs.snapshot();
    let taken = allocated() - before;
    assert!(taken < 64 << 10, "a snapshot of 256 MiB took {taken} bytes");

    // Changing a page afterwards copies that page, and the file's map of pointers to its 4,096
    // pages, once; not the data.
    let before = allocated();
    runtime.block_on(async {
        let handle = fs
            .open(&path, OpenMode::write(Disposition::OpenExisting))
            .await
            .unwrap();
        fs.write(&handle, 5, Bytes::from_static(b"x"))
            .await
            .unwrap();
        fs.close(handle).await.unwrap();
    });
    let taken = allocated() - before;
    assert!(
        (64 << 10..512 << 10).contains(&taken),
        "a one-byte write after a snapshot took {taken} bytes"
    );
    drop(snapshot);
}
