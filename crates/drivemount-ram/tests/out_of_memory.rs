// SPDX-License-Identifier: GPL-3.0-or-later

//! When Windows has no more memory for the data of a RAM disk, the call fails as on a full disk and
//! changes nothing (spec §5.11). Rust otherwise ends the program, and with it every drive.
//!
//! An allocator that can be told to refuse stands in for Windows. It refuses only blocks big enough
//! to be file data: the few bytes a call needs besides do come from memory the heap already has.

#![allow(unsafe_code)]
// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::SystemTime;

use drivemount_ram::{ImageError, ImageMeta, RamFs, read_image, write_image};
use drivemount_vfs::{
    AttrChanges, AttrTarget, Bytes, Disposition, FsError, OpenMode, RemoteFs, RemoteHandle,
    RemotePath,
};

struct Refusing;

static REFUSE: AtomicBool = AtomicBool::new(false);
const BIG: usize = 8 * 1024;
const PAGE: usize = 64 * 1024;

fn refused(size: usize) -> bool {
    size >= BIG && REFUSE.load(Ordering::Relaxed)
}

// SAFETY: every call goes to the system allocator with the same arguments, or fails with null, as an
// allocator may.
unsafe impl GlobalAlloc for Refusing {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if refused(layout.size()) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract for `alloc` is passed on unchanged.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: `ptr` came from `System.alloc` with this layout, through `alloc` above.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        if refused(new_size) {
            return std::ptr::null_mut();
        }
        // SAFETY: the caller's contract for `realloc` is passed on unchanged.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static GLOBAL: Refusing = Refusing;

/// Runs `work` while no big block is to be had.
async fn without_memory<T>(work: impl Future<Output = T>) -> T {
    REFUSE.store(true, Ordering::Relaxed);
    let result = work.await;
    REFUSE.store(false, Ordering::Relaxed);
    result
}

async fn contents(fs: &RamFs, handle: &RemoteHandle) -> Vec<u8> {
    let size = fs.fstat(handle).await.unwrap().size;
    fs.read(handle, 0, size as u32).await.unwrap().to_vec()
}

/// One test, as the allocator is the whole program's.
#[tokio::test]
async fn without_memory_a_call_fails_and_changes_nothing() {
    let fs = RamFs::new(1 << 30);
    let path = RemotePath::new("/file").unwrap();
    let mode = OpenMode::read_write(Disposition::CreateNew);
    let handle = fs.open(&path, mode).await.unwrap();
    let mut expected: Vec<u8> = (0..3 * PAGE + 20_000).map(|i| (i % 251) as u8).collect();
    let data = Bytes::from(expected.clone());
    fs.write(&handle, 0, data).await.unwrap();
    let (used, changes) = (fs.used(), fs.changes());

    // Over pages it has, and on past the end; from the start of a page, and from inside one.
    for offset in [PAGE, PAGE + 100] {
        let data = Bytes::from(vec![1; 4 * PAGE]);
        let result = without_memory(fs.write(&handle, offset as u64, data)).await;
        assert_eq!(result, Err(FsError::NoSpace));
        assert!(contents(&fs, &handle).await == expected);
        assert_eq!((fs.used(), fs.changes()), (used, changes));
    }

    // What needs no memory still works.
    without_memory(fs.write(&handle, 5, Bytes::from_static(b"in place")))
        .await
        .unwrap();
    expected[5..13].copy_from_slice(b"in place");
    assert!(contents(&fs, &handle).await == expected);

    // Pages shared with a snapshot have to be copied before they change, or are cut.
    let snapshot = fs.snapshot();
    let small = Bytes::from_static(b"shared");
    let result = without_memory(fs.write(&handle, 5, small.clone())).await;
    assert_eq!(result, Err(FsError::NoSpace));
    let cut = AttrChanges {
        size: Some(PAGE as u64 + 10_000),
        ..AttrChanges::default()
    };
    let result = without_memory(fs.set_attr(AttrTarget::Handle(&handle), cut)).await;
    assert_eq!(result, Err(FsError::NoSpace));
    assert!(contents(&fs, &handle).await == expected);
    assert_eq!(fs.used(), used);

    // An image cannot be loaded, which says nothing against the image.
    let meta = ImageMeta {
        capacity: 1 << 30,
        generation: 1,
        saved_at: SystemTime::now(),
    };
    let mut image = Vec::new();
    write_image(&snapshot, meta, &mut image, |_| {}).unwrap();
    drop(snapshot);
    let loaded =
        without_memory(async { read_image(&image[..], 1 << 30, |_| ControlFlow::Continue(())) })
            .await;
    assert!(matches!(loaded, Err(ImageError::Io(_))));

    let result = without_memory(fs.read(&handle, 0, 3 * PAGE as u32)).await;
    assert!(result.is_err());

    // With no snapshot a cut always works, and so does everything once there is memory again.
    without_memory(fs.set_attr(AttrTarget::Handle(&handle), cut))
        .await
        .unwrap();
    fs.write(&handle, 0, small).await.unwrap();
    expected.truncate(PAGE + 10_000);
    expected[..6].copy_from_slice(b"shared");
    assert!(contents(&fs, &handle).await == expected);
}
