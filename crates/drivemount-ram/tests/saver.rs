// SPDX-License-Identifier: GPL-3.0-or-later

//! When a mode 2 disk saves (FR-RAM-05, FR-RAM-06, M5-08): nothing is written when nothing
//! changed, saves take turns, a write during a save is in the next one, a failed save keeps the old
//! image and says why, and the timer saves only what changed.

// clippy.toml exempts only code inside #[test] functions, not the helpers.
#![allow(clippy::unwrap_used)]

use std::fs;
use std::ops::ControlFlow;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use drivemount_ram::{ImageFiles, RamFs, Saver, Saving};
use drivemount_vfs::{Bytes, Disposition, OpenMode, RamStatus, RemoteFs, RemotePath};
use tokio::sync::watch;

const CAPACITY: u64 = 512 << 20;

async fn write(fs: &RamFs, name: &str, byte: u8, len: usize) {
    let path = RemotePath::new(&format!("/{name}")).unwrap();
    let handle = fs
        .open(&path, OpenMode::write(Disposition::OpenOrCreate))
        .await
        .unwrap();
    fs.write(&handle, 0, Bytes::from(vec![byte; len]))
        .await
        .unwrap();
    fs.close(handle).await.unwrap();
}

async fn read(fs: &RamFs, name: &str) -> Option<Vec<u8>> {
    let path = RemotePath::new(&format!("/{name}")).unwrap();
    let handle = fs.open(&path, OpenMode::read()).await.ok()?;
    let size = fs.fstat(&handle).await.unwrap().size;
    let bytes = fs.read(&handle, 0, size as u32).await.unwrap().to_vec();
    fs.close(handle).await.unwrap();
    Some(bytes)
}

fn load(files: &ImageFiles) -> Option<drivemount_ram::Loaded> {
    files.load(CAPACITY, |_| ControlFlow::Continue(())).unwrap()
}

fn generation(files: &ImageFiles) -> Option<u64> {
    files.info().unwrap().map(|info| info.header.generation)
}

struct Disk {
    fs: Arc<RamFs>,
    saver: Arc<Saver>,
    status: watch::Receiver<RamStatus>,
    files: ImageFiles,
    _folder: tempfile::TempDir,
}

fn empty_disk() -> Disk {
    let folder = tempfile::tempdir().unwrap();
    let files = ImageFiles::new(folder.path().to_owned(), false, "id");
    let fs = Arc::new(RamFs::new(CAPACITY));
    let status = watch::Sender::new(RamStatus::default());
    let saver = Arc::new(Saver::new(
        files.clone(),
        Arc::clone(&fs),
        status.clone(),
        None,
    ));
    Disk {
        fs,
        saver,
        status: status.subscribe(),
        files,
        _folder: folder,
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_changed_nothing_written() {
    let disk = empty_disk();
    assert_eq!(disk.saver.save(Saving::IfChanged).await.unwrap(), None);
    assert!(
        !disk.files.image().exists(),
        "a new, empty disk has no image"
    );
    assert_eq!(disk.status.borrow().last_saved, None);

    write(&disk.fs, "a", 1, 1000).await;
    let saved = disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    assert_eq!(generation(&disk.files), Some(1));
    assert_eq!(disk.status.borrow().last_saved, Some(saved));
    let written = fs::metadata(disk.files.image())
        .unwrap()
        .modified()
        .unwrap();

    // Reading changes nothing.
    assert_eq!(read(&disk.fs, "a").await.unwrap(), vec![1; 1000]);
    assert_eq!(disk.saver.save(Saving::IfChanged).await.unwrap(), None);
    assert_eq!(generation(&disk.files), Some(1));
    let after = fs::metadata(disk.files.image())
        .unwrap()
        .modified()
        .unwrap();
    assert_eq!(written, after, "the image was not written again");

    // Save now writes all the same.
    assert!(disk.saver.save(Saving::Always).await.unwrap().is_some());
    assert_eq!(generation(&disk.files), Some(2));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_loaded_disk_has_its_images_time_and_saves_only_what_changed_since() {
    let disk = empty_disk();
    write(&disk.fs, "a", 7, 100).await;
    let first = disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();

    let loaded = load(&disk.files).unwrap();
    let fs = Arc::new(loaded.fs);
    let status = watch::Sender::new(RamStatus::default());
    let saver = Saver::new(
        disk.files.clone(),
        Arc::clone(&fs),
        status.clone(),
        Some(&loaded.header),
    );
    // The header keeps milliseconds.
    let shown = status.borrow().last_saved.unwrap();
    let apart = first.duration_since(shown).unwrap_or_else(|e| e.duration());
    assert!(
        apart < Duration::from_millis(1),
        "{first:?} against {shown:?}"
    );

    assert_eq!(saver.save(Saving::IfChanged).await.unwrap(), None);
    write(&fs, "b", 8, 100).await;
    assert!(saver.save(Saving::IfChanged).await.unwrap().is_some());
    assert_eq!(
        generation(&disk.files),
        Some(2),
        "it follows on from the image loaded"
    );
    let again = load(&disk.files).unwrap().fs;
    assert_eq!(read(&again, "a").await.unwrap(), vec![7; 100]);
    assert_eq!(read(&again, "b").await.unwrap(), vec![8; 100]);
}

#[tokio::test(flavor = "multi_thread")]
async fn saves_take_turns_and_one_that_waited_saves_only_what_changed_meanwhile() {
    let disk = empty_disk();
    write(&disk.fs, "big", 3, 64 << 20).await;
    let (first, second) = tokio::join!(
        disk.saver.save(Saving::IfChanged),
        disk.saver.save(Saving::IfChanged)
    );
    let saved: Vec<_> = [first.unwrap(), second.unwrap()]
        .into_iter()
        .flatten()
        .collect();
    assert_eq!(saved.len(), 1, "the second found nothing new: {saved:?}");
    assert_eq!(generation(&disk.files), Some(1));
}

#[tokio::test(flavor = "multi_thread")]
async fn a_write_during_a_save_is_not_held_up_and_is_in_the_next() {
    let disk = empty_disk();
    // Enough not to be over before the write.
    write(&disk.fs, "big", 5, 256 << 20).await;
    let saving = tokio::spawn({
        let saver = Arc::clone(&disk.saver);
        async move { saver.save(Saving::IfChanged).await }
    });
    let mut status = disk.status.clone();
    status
        .wait_for(|status| status.saving.is_some())
        .await
        .unwrap();

    let started = Instant::now();
    write(&disk.fs, "during", 9, 4096).await;
    write(&disk.fs, "big", 6, 1).await;
    let took = started.elapsed();
    assert!(
        disk.status.borrow().saving.is_some(),
        "the save was still writing"
    );
    assert!(
        took < Duration::from_millis(100),
        "the writes waited {took:?}"
    );

    saving.await.unwrap().unwrap().unwrap();
    let image = load(&disk.files).unwrap().fs;
    assert_eq!(read(&image, "during").await, None, "taken before the write");
    assert_eq!(read(&image, "big").await.unwrap()[0], 5);

    disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    let image = load(&disk.files).unwrap().fs;
    assert_eq!(read(&image, "during").await.unwrap(), vec![9; 4096]);
    assert_eq!(read(&image, "big").await.unwrap()[0], 6);
    assert_eq!(disk.status.borrow().saving, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_save_keeps_the_old_image_and_says_why_until_one_works() {
    let disk = empty_disk();
    write(&disk.fs, "a", 1, 100).await;
    let first = disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    let old = fs::read(disk.files.image()).unwrap();

    // A chosen folder is never made, so moving it away fails the save, as a removed disk would.
    let away = disk.files.folder().with_extension("away");
    fs::rename(disk.files.folder(), &away).unwrap();
    write(&disk.fs, "b", 2, 100).await;
    disk.saver.save(Saving::IfChanged).await.unwrap_err();
    let status = disk.status.borrow().clone();
    assert!(status.save_failed.is_some(), "{status:?}");
    assert_eq!(
        status.last_saved,
        Some(first),
        "the image from then is kept"
    );
    assert_eq!(status.saving, None);
    fs::rename(&away, disk.files.folder()).unwrap();
    assert_eq!(fs::read(disk.files.image()).unwrap(), old);

    // What failed is still to save.
    let second = disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    let status = disk.status.borrow().clone();
    assert_eq!(status.save_failed, None);
    assert_eq!(status.last_saved, Some(second));
    let image = load(&disk.files).unwrap().fs;
    assert_eq!(read(&image, "b").await.unwrap(), vec![2; 100]);
}

/// On a paused clock, which goes on only when nothing else is running, a save included. So no tick
/// comes between creating the file and filling it, which would rightly make two saves, and it does
/// not matter how long the disk takes.
#[tokio::test(start_paused = true)]
async fn the_timer_saves_what_changed_and_stops_when_dropped() {
    const PERIOD: Duration = Duration::from_secs(60);
    let disk = empty_disk();
    let started = tokio::time::Instant::now();
    let timer = Saver::every(Arc::clone(&disk.saver), PERIOD);
    tokio::time::sleep(PERIOD * 5 / 2).await;
    assert_eq!(generation(&disk.files), None, "nothing changed");

    write(&disk.fs, "a", 1, 100).await;
    let mut status = disk.status.clone();
    status.wait_for(|s| s.last_saved.is_some()).await.unwrap();
    let waited = started.elapsed();
    assert!(
        (PERIOD * 3..PERIOD * 3 + Duration::from_secs(1)).contains(&waited),
        "saved at the next tick, not after {waited:?}"
    );
    tokio::time::sleep(PERIOD * 3).await;
    assert_eq!(generation(&disk.files), Some(1), "one save for one change");

    drop(timer);
    write(&disk.fs, "b", 1, 100).await;
    tokio::time::sleep(PERIOD * 3).await;
    assert_eq!(generation(&disk.files), Some(1), "stopped");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_save_whose_caller_stopped_waiting_still_finishes_before_the_next() {
    let disk = empty_disk();
    write(&disk.fs, "big", 4, 128 << 20).await;
    let saver = Arc::clone(&disk.saver);
    let given_up = tokio::spawn(async move { saver.save(Saving::IfChanged).await });
    let mut status = disk.status.clone();
    status.wait_for(|s| s.saving.is_some()).await.unwrap();
    given_up.abort();

    write(&disk.fs, "small", 1, 10).await;
    let before = SystemTime::now();
    disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    assert!(before <= disk.status.borrow().last_saved.unwrap());
    assert_eq!(generation(&disk.files), Some(2), "the first one finished");
    let image = load(&disk.files).unwrap().fs;
    assert_eq!(read(&image, "small").await.unwrap(), vec![1; 10]);
}

/// Windows' cache holds the last writes to open files: a save has them written to the file system
/// first, and only then looks whether anything changed.
#[tokio::test(flavor = "multi_thread")]
async fn a_save_has_the_drives_cache_written_out_first() {
    let disk = empty_disk();
    let (fs, runtime) = (Arc::clone(&disk.fs), tokio::runtime::Handle::current());
    disk.saver.flush_first(Some(Arc::new(move || {
        runtime.block_on(write(&fs, "cached", 7, 1000));
        Ok(())
    })));
    disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    let loaded = load(&disk.files).unwrap();
    assert_eq!(read(&loaded.fs, "cached").await, Some(vec![7; 1000]));

    // Once the drive is about to go there is nothing to flush, and here nothing changed.
    disk.saver.flush_first(None);
    assert_eq!(disk.saver.save(Saving::IfChanged).await.unwrap(), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_flush_does_not_keep_the_rest_from_being_saved() {
    let disk = empty_disk();
    write(&disk.fs, "a", 1, 1000).await;
    disk.saver.flush_first(Some(Arc::new(|| {
        Err(std::io::Error::other("no such drive"))
    })));
    disk.saver.save(Saving::IfChanged).await.unwrap().unwrap();
    let loaded = load(&disk.files).unwrap();
    assert_eq!(read(&loaded.fs, "a").await, Some(vec![1; 1000]));
}
