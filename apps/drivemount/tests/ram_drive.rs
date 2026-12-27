// SPDX-License-Identifier: GPL-3.0-or-later

//! A RAM disk through the manager and the real factory, onto a real drive (M5-05): the `fsx`-style
//! exerciser as a local disk and as a network drive (FR-RAM-09), and for 100,000 operations, on its
//! own and on a mode 2 disk mounted again every 10,000 (M5-09), 100,000 small files in one folder
//! at a steady rate (spec §5.11: no `CachedFs`), a full disk (FR-RAM-02), and the process's memory
//! after an unmount (FR-RAM-10). These need WinFsp, and tell Explorer about their drives.
//!
//! ```text
//! cargo test -p drivemount --test ram_drive -- --ignored --test-threads=1
//! ```

#![cfg(windows)]
#![allow(unsafe_code)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

/// The `fsx`-style exerciser of `drivemount-winfsp`'s tests, which needs only `std` and `windows`.
#[path = "../../../crates/drivemount-winfsp/tests/support/exerciser.rs"]
mod exerciser;

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};

use drivemount_app::backend::{DriveFactory, SystemDriveLetters, SystemRamDisks};
use drivemount_core::config::{Config, ConfigStore};
use drivemount_core::manager::{ManagerParts, MountEvent, MountManager, MountState};
use drivemount_core::profile::{Persistence, Profile, Protocol, RamProfile};
use drivemount_ram::{ImageFiles, ImageMeta, RamFs};
use drivemount_vfs::{
    Bytes, Disposition, DriveLetter, HostKeyDecision, HostKeyRequest, KbdIntRequest, LoginAnswer,
    LoginRequest, MemorySecretStore, MountError, OpenMode, Prompter, RamImageProblem, Remember,
    RemoteFs, RemotePath, Secret, SecretRequest, SecretStore, async_trait,
};
use drivemount_win::drives::is_letter_free;
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::time::timeout;
use uuid::Uuid;
use windows::Win32::Storage::FileSystem::{
    GetDiskFreeSpaceExW, GetDriveTypeW, GetVolumeInformationW,
};
use windows::Win32::System::ProcessStatus::{
    K32GetPerformanceInfo, K32GetProcessMemoryInfo, PERFORMANCE_INFORMATION,
    PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::PCWSTR;

const PATIENCE: Duration = Duration::from_secs(60);
const MIB: u64 = 1024 * 1024;

/// `GetDriveTypeW`'s answers.
const DRIVE_FIXED: u32 = 3;
const DRIVE_REMOTE: u32 = 4;
/// `ERROR_DISK_FULL`.
const DISK_FULL: i32 = 112;

/// A RAM disk asks nothing.
struct NoPrompts;

#[async_trait]
impl Prompter for NoPrompts {
    async fn secret(&self, _: SecretRequest) -> Option<(Secret<String>, Remember)> {
        panic!("a RAM disk asked for a secret");
    }

    async fn login(&self, _: LoginRequest) -> Option<LoginAnswer> {
        panic!("a RAM disk asked for a login");
    }

    async fn keyboard_interactive(&self, _: KbdIntRequest) -> Option<Vec<Secret<String>>> {
        panic!("a RAM disk asked for answers");
    }

    async fn host_key(&self, _: HostKeyRequest) -> HostKeyDecision {
        panic!("a RAM disk asked about a host key");
    }
}

/// One test at a time: the memory test measures the whole process.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

fn ram_disk(name: &str, size_mib: u64, network_drive: bool) -> Profile {
    let mut ram = RamProfile::new(size_mib);
    ram.network_drive = network_drive;
    Profile::new(name, Protocol::Ram(ram))
}

struct World {
    _folder: TempDir,
    secrets: Arc<MemorySecretStore>,
    manager: MountManager,
    events: broadcast::Receiver<MountEvent>,
    _turn: MutexGuard<'static, ()>,
}

fn world(profiles: Vec<Profile>) -> World {
    let turn = ONE_AT_A_TIME.lock().unwrap_or_else(PoisonError::into_inner);
    let folder = TempDir::new().unwrap();
    let mut store = ConfigStore::open(folder.path().join("config.toml"));
    store
        .save(&Config {
            profiles,
            ..Config::default()
        })
        .unwrap();
    let secrets = Arc::new(MemorySecretStore::new());
    let manager = MountManager::new(ManagerParts {
        store,
        factory: Arc::new(DriveFactory::new(
            Arc::clone(&secrets) as Arc<dyn SecretStore>,
            folder.path().join("known_hosts"),
        )),
        secrets: Arc::clone(&secrets) as Arc<dyn SecretStore>,
        letters: Arc::new(SystemDriveLetters),
        ram: Arc::new(SystemRamDisks),
        prompter: Arc::new(NoPrompts),
    });
    let events = manager.subscribe();
    World {
        _folder: folder,
        secrets,
        manager,
        events,
        _turn: turn,
    }
}

impl World {
    async fn next_event(&mut self) -> MountEvent {
        timeout(PATIENCE, self.events.recv())
            .await
            .expect("no event came")
            .expect("the event channel broke")
    }

    async fn mounted(&mut self, id: Uuid) -> DriveLetter {
        self.manager.mount(id).await.unwrap();
        assert_eq!(self.next_event().await.state, MountState::Connecting);
        let mounted = self.next_event().await;
        assert_eq!(mounted.state, MountState::Mounted, "{mounted:?}");
        let letter = mounted.detail.unwrap().letter;
        assert!(
            !is_letter_free(letter).unwrap(),
            "the drive is really there"
        );
        letter
    }

    async fn unmounted(&mut self, id: Uuid) {
        self.manager.unmount(id).await;
        assert_eq!(self.next_event().await.state, MountState::Unmounting);
        assert_eq!(self.next_event().await.state, MountState::Disconnected);
    }
}

fn root(letter: DriveLetter) -> PathBuf {
    PathBuf::from(format!(r"{letter}\"))
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .to_string_lossy()
        .encode_utf16()
        .chain([0])
        .collect()
}

fn drive_type(letter: DriveLetter) -> u32 {
    let root = wide(&root(letter));
    // SAFETY: `root` is a NUL-terminated string that outlives the call.
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) }
}

/// The volume label and the file system's name.
fn volume(letter: DriveLetter) -> (String, String) {
    let root = wide(&root(letter));
    let (mut label, mut file_system) = ([0_u16; 64], [0_u16; 64]);
    // SAFETY: `root` is NUL-terminated, and both buffers outlive the call, which writes within them.
    unsafe {
        GetVolumeInformationW(
            PCWSTR(root.as_ptr()),
            Some(&mut label),
            None,
            None,
            None,
            Some(&mut file_system),
        )
        .unwrap();
    }
    let text = |buffer: &[u16]| {
        let end = buffer.iter().position(|&unit| unit == 0).unwrap_or(0);
        String::from_utf16_lossy(&buffer[..end])
    };
    (text(&label), text(&file_system))
}

/// The drive's size and its free bytes, as Explorer is told them.
fn space(letter: DriveLetter) -> (u64, u64) {
    let root = wide(&root(letter));
    let (mut free, mut total) = (0, 0);
    // SAFETY: `root` is NUL-terminated, and both outputs outlive the call.
    unsafe {
        GetDiskFreeSpaceExW(
            PCWSTR(root.as_ptr()),
            Some(&raw mut free),
            Some(&raw mut total),
            None,
        )
        .unwrap();
    }
    (total, free)
}

/// This process's committed private memory and its working set, in bytes.
fn process_memory() -> (u64, u64) {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: u32::try_from(size_of::<PROCESS_MEMORY_COUNTERS_EX>()).unwrap(),
        ..Default::default()
    };
    // SAFETY: the EX struct starts with the plain one, and `cb` says which it is.
    unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
        .ok()
        .unwrap();
    }
    (counters.PrivateUsage as u64, counters.WorkingSetSize as u64)
}

/// What the whole system has: the kernel's non-paged pool and the memory still available, in bytes.
fn system_memory() -> (u64, u64) {
    let mut info = PERFORMANCE_INFORMATION {
        cb: u32::try_from(size_of::<PERFORMANCE_INFORMATION>()).unwrap(),
        ..Default::default()
    };
    // SAFETY: `info` outlives the call, and `cb` is its size.
    unsafe { K32GetPerformanceInfo(&raw mut info, info.cb).ok().unwrap() };
    let page = info.PageSize as u64;
    (
        info.KernelNonpaged as u64 * page,
        info.PhysicalAvailable as u64 * page,
    )
}

/// Plan M5-05: `fsx` 10,000 operations on a RAM drive, as a local disk and as a network drive, with
/// what each looks like to Windows (FR-RAM-09); M5-09: 100,000. `FSX_OPS` sets the number instead.
/// The next mount is a new, empty disk (mode *None*).
async fn fsx_on(network_drive: bool, ops: u64) {
    let ops = exerciser::from_env("FSX_OPS", ops);
    let seed = exerciser::from_env("FSX_SEED", exerciser::DEFAULT_SEED);
    let name = if network_drive {
        "RAM net M5-05"
    } else {
        "RAM M5-05"
    };
    let saved = ram_disk(name, 256, network_drive);
    let id = saved.id;
    let mut world = world(vec![saved]);

    let letter = world.mounted(id).await;
    let expected_type = if network_drive {
        DRIVE_REMOTE
    } else {
        DRIVE_FIXED
    };
    assert_eq!(drive_type(letter), expected_type);
    assert_eq!(volume(letter), (name.to_owned(), "DM-RAM".to_owned()));
    let mut status = world.manager.ram_status(id).expect("a RAM disk");
    assert!(!status.borrow_and_update().holds_data);

    let file = root(letter).join("fsx").join("fsx");
    let start = Instant::now();
    let copy = tokio::task::block_in_place(|| {
        fs::create_dir(file.parent().unwrap()).unwrap();
        // The exerciser reads the whole file through a new handle now and then, and checks it.
        exerciser::run(&file, ops, seed, &mut |_, _| {})
    });
    println!(
        "{ops} operations with seed {seed:#x} in {:?}, the file {} bytes at the end",
        start.elapsed(),
        copy.len()
    );
    assert!(status.borrow_and_update().holds_data);
    assert_eq!(
        tokio::task::block_in_place(|| fs::read(&file).unwrap()),
        copy
    );
    world.unmounted(id).await;
    assert!(is_letter_free(letter).unwrap(), "the drive is really gone");

    // Mode *None*: a new mount is a new disk.
    let letter = world.mounted(id).await;
    let entries = tokio::task::block_in_place(|| fs::read_dir(root(letter)).unwrap().count());
    assert_eq!(entries, 0, "the next mount starts empty");
    world.unmounted(id).await;
    assert!(world.secrets.is_empty(), "a RAM disk keeps no secret");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn fsx_on_a_local_ram_disk_loses_nothing() {
    fsx_on(false, exerciser::DEFAULT_OPS).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn fsx_on_a_ram_disk_shown_as_a_network_drive_loses_nothing() {
    fsx_on(true, exerciser::DEFAULT_OPS).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn fsx_a_hundred_thousand_operations_on_a_ram_disk_lose_nothing() {
    fsx_on(false, 100_000).await;
}

/// Plan M5-09: `fsx` 100,000 operations on a mode 2 disk, unmounted and mounted again every 10,000
/// (`FSX_OPS`, `FSX_PART`). Each unmount saves the image and each mount loads it, so the file the
/// next part starts from has been through an image; the last mount checks it once more.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn fsx_on_a_mode_2_disk_unmounted_and_mounted_every_10_000_operations_loses_nothing() {
    let ops = exerciser::from_env("FSX_OPS", 100_000);
    let part = exerciser::from_env("FSX_PART", 10_000).min(ops);
    let seed = exerciser::from_env("FSX_SEED", exerciser::DEFAULT_SEED);
    let parts = ops.div_ceil(part);
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM fsx M5-09", 64, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    let mut world = world(vec![saved]);

    let start = Instant::now();
    let mut copy = Vec::new();
    for number in 0..parts {
        let letter = world.mounted(id).await;
        let file = root(letter).join("fsx").join("fsx");
        let ops = part.min(ops - number * part);
        let seed = seed.wrapping_add(number);
        copy = tokio::task::block_in_place(|| {
            if number == 0 {
                fs::create_dir(file.parent().unwrap()).unwrap();
                exerciser::run(&file, ops, seed, &mut |_, _| {})
            } else {
                exerciser::resume(&file, copy, ops, seed, &mut |_, _| {})
            }
        });
        world.unmounted(id).await;
        assert_eq!(generation(&files), Some(number + 1), "the unmount saved");
    }
    println!(
        "{ops} operations in {parts} parts in {:?}, the file {} bytes at the end",
        start.elapsed(),
        copy.len()
    );

    let letter = world.mounted(id).await;
    let file = root(letter).join("fsx").join("fsx");
    let read = tokio::task::block_in_place(|| fs::read(&file).unwrap());
    exerciser::compare("the file after the last mount", &read, &copy, 0, &[]);
    world.unmounted(id).await;
    assert_eq!(generation(&files), Some(parts), "reading changed nothing");
}

/// Plan M5-05: 100,000 files of 1 KiB in one folder, created through the drive at a steady rate.
/// M5-01 found `CachedFs`'s name indexes made this quadratic: it never finished.
///
/// Twice this test left Windows unstable, before the drive let go of closed files
/// (`FlushAndPurgeOnCleanup`, spec §5.11). So it watches the kernel: past `KERNEL_GROWTH` more
/// non-paged pool, or with less than `LOW_MEMORY` left, it stops writing, unmounts and fails. Each
/// tenth goes to stderr as it ends. `RAM_FILES` sets the number of files, to try a smaller run first.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp; takes a minute or two"]
async fn a_hundred_thousand_small_files_go_into_one_folder_at_a_steady_rate() {
    const KERNEL_GROWTH: u64 = 512 * MIB;
    const LOW_MEMORY: u64 = 1024 * MIB;
    let files = exerciser::from_env("RAM_FILES", 100_000) as usize;
    let batch = (files / 10).max(1);
    let saved = ram_disk("RAM files M5-05", 512, false);
    let id = saved.id;
    let mut world = world(vec![saved]);
    let letter = world.mounted(id).await;
    let folder = root(letter).join("many");

    let (pool_before, _) = system_memory();
    let (batches, stopped) = tokio::task::block_in_place(|| {
        fs::create_dir(&folder).unwrap();
        let data = [0x5A_u8; 1024];
        let mut batches = Vec::new();
        for first in (0..files).step_by(batch) {
            let start = Instant::now();
            for index in first..files.min(first + batch) {
                fs::write(folder.join(format!("file-{index:06}.txt")), data).unwrap();
            }
            let took = start.elapsed();
            batches.push(took);
            let (pool, available) = system_memory();
            eprintln!(
                "{} files, the last {batch} at {:.0}/s; non-paged pool {} MiB, {} MiB available",
                files.min(first + batch),
                batch as f64 / took.as_secs_f64(),
                pool / MIB,
                available / MIB
            );
            if pool > pool_before + KERNEL_GROWTH || available < LOW_MEMORY {
                return (batches, Some((pool, available)));
            }
        }
        (batches, None)
    });
    if let Some((pool, available)) = stopped {
        world.unmounted(id).await;
        panic!(
            "stopped: the kernel's non-paged pool grew from {} to {} MiB, {} MiB available",
            pool_before / MIB,
            pool / MIB,
            available / MIB
        );
    }
    let rates: Vec<u64> = batches
        .iter()
        .map(|took| (batch as f64 / took.as_secs_f64()) as u64)
        .collect();
    println!("files a second, by {batch}: {rates:?}");
    let (first, last) = (rates[0], rates[rates.len() - 1]);

    let (listed, last_file) = tokio::task::block_in_place(|| {
        (
            fs::read_dir(&folder).unwrap().count(),
            fs::read(folder.join(format!("FILE-{:06}.TXT", files - 1))).unwrap(),
        )
    });
    world.unmounted(id).await;
    assert!(
        last * 2 >= first,
        "the last {batch} went at {last}/s, the first at {first}/s"
    );
    assert_eq!(listed, files);
    assert_eq!(last_file, [0x5A; 1024]);
}

/// FR-RAM-02 through a drive: Explorer's size and free space are the disk's, and a write past the
/// size fails as *disk full*.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn a_full_disk_says_so_and_explorer_sees_its_size() {
    let saved = ram_disk("RAM full M5-05", 16, false);
    let id = saved.id;
    let mut world = world(vec![saved]);
    let letter = world.mounted(id).await;

    let (total, free) = space(letter);
    assert_eq!(total, 16 * MIB);
    assert_eq!(free, 16 * MIB, "nothing used yet");

    let refused = tokio::task::block_in_place(|| {
        let mut file = File::create(root(letter).join("big")).unwrap();
        let block = vec![0xA5_u8; MIB as usize];
        let mut refused = None;
        for _ in 0..32 {
            if let Err(error) = file.write_all(&block).and_then(|()| file.sync_all()) {
                refused = Some(error);
                break;
            }
        }
        refused
    });
    let refused = refused.expect("32 MiB went onto a 16 MiB disk");
    assert_eq!(refused.raw_os_error(), Some(DISK_FULL), "{refused}");
    let (_, free) = space(letter);
    assert!(free < MIB, "{free} bytes free");

    tokio::task::block_in_place(|| fs::remove_file(root(letter).join("big")).unwrap());
    world.unmounted(id).await;
}

/// FR-RAM-02 at the limit (M5-09): a file that takes all the free space Explorer is shown goes in,
/// Explorer then sees none left, and a write past it is refused by the write itself. Before, the
/// free space stayed as it was at the mount, and the write went into Windows' cache and failed
/// only when written back, as a "Delayed Write Failed", the program none the wiser until it flushed.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn a_write_up_to_the_free_space_goes_in_and_one_past_it_is_refused_at_once() {
    let saved = ram_disk("RAM limit M5-09", 16, false);
    let id = saved.id;
    let mut world = world(vec![saved]);
    let letter = world.mounted(id).await;

    let (exact, past) = tokio::task::block_in_place(|| {
        // Both made first, as a new name takes room too.
        let mut file = File::create(root(letter).join("exact")).unwrap();
        let mut other = File::create(root(letter).join("past")).unwrap();
        let (_, free) = space(letter);
        let data = vec![0xC3_u8; usize::try_from(free).unwrap()];
        // In pieces that do not end on a page, as a program's would not.
        let exact = data
            .chunks(300_001)
            .try_for_each(|piece| file.write_all(piece))
            .and_then(|()| file.sync_all());
        // Windows keeps the free space it was told for a second.
        let since = Instant::now();
        let mut left = space(letter).1;
        while left != 0 && since.elapsed() < Duration::from_secs(2) {
            std::thread::sleep(Duration::from_millis(50));
            left = space(letter).1;
        }
        assert_eq!(
            left,
            0,
            "Explorer sees the disk full {:?} on",
            since.elapsed()
        );
        // No flush: the write itself is to fail.
        let past = other.write_all(&[1; 8192]);
        (exact.map(|()| free), past)
    });
    let written = exact.expect("a write that ends at the free space goes in");
    let refused = past.expect_err("a write past the limit goes in");
    assert_eq!(refused.raw_os_error(), Some(DISK_FULL), "{refused}");
    let read = tokio::task::block_in_place(|| fs::read(root(letter).join("exact")).unwrap());
    assert_eq!(read.len() as u64, written);
    assert!(read.iter().all(|&byte| byte == 0xC3));
    tokio::task::block_in_place(|| fs::remove_file(root(letter).join("exact")).unwrap());
    world.unmounted(id).await;
}

/// FR-RAM-10: the memory goes back to Windows within a second of the unmount: the private memory
/// and the working set, after `data_mib` written to a disk of `disk_mib`.
async fn the_memory_goes_back(disk_mib: u64, data_mib: u64) {
    let data = data_mib * MIB;
    let saved = ram_disk("RAM memory M5-05", disk_mib, false);
    let id = saved.id;
    let mut world = world(vec![saved]);
    let (before, set_before) = process_memory();
    let letter = world.mounted(id).await;

    tokio::task::block_in_place(|| {
        let mut file = File::create(root(letter).join("data")).unwrap();
        let mut block = vec![0_u8; MIB as usize];
        for index in 0..data_mib {
            block.fill(u8::try_from(index % 251).unwrap() + 1);
            file.write_all(&block).unwrap();
        }
        // Out of Windows' cache and into the disk.
        file.sync_all().unwrap();
    });
    let (_, free) = space(letter);
    let (full, set_full) = process_memory();
    println!(
        "private memory {} MiB, working set {} MiB before; {} and {} MiB with {data_mib} MiB on the \
         disk, {} MiB free",
        before / MIB,
        set_before / MIB,
        full / MIB,
        set_full / MIB,
        free / MIB
    );
    assert!(
        full >= before + data * 9 / 10,
        "the data is in this process"
    );
    assert!(
        set_full >= set_before + data * 9 / 10,
        "and in its working set"
    );

    world.unmounted(id).await;
    let unmounted = Instant::now();
    let back =
        |(private, set): (u64, u64)| private <= before + data / 10 && set <= set_before + data / 10;
    let mut after = process_memory();
    while !back(after) && unmounted.elapsed() < Duration::from_secs(1) {
        tokio::time::sleep(Duration::from_millis(20)).await;
        after = process_memory();
    }
    println!(
        "private memory {} MiB, working set {} MiB, {:?} after the unmount",
        after.0 / MIB,
        after.1 / MIB,
        unmounted.elapsed()
    );
    assert!(
        back(after),
        "{} MiB private, {} MiB working set still held a second after the unmount",
        after.0.saturating_sub(before) / MIB,
        after.1.saturating_sub(set_before) / MIB
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp and 1 GiB of memory"]
async fn the_memory_goes_back_within_a_second_of_the_unmount() {
    the_memory_goes_back(1100, 1024).await;
}

/// FR-RAM-10's own case (M5-09): a full 4 GiB disk, all but the last MiB of it one file.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp and 4 GiB of memory"]
async fn a_full_4_gib_disk_gives_its_memory_back_within_a_second_of_the_unmount() {
    the_memory_goes_back(4096, 4095).await;
}

/// A mode 2 disk of `size_mib` whose image goes in `images`.
fn kept_disk(name: &str, size_mib: u64, images: &Path) -> Profile {
    let mut saved = ram_disk(name, size_mib, false);
    let Protocol::Ram(ram) = &mut saved.protocol else {
        unreachable!();
    };
    ram.persistence = Persistence::Snapshot { every_mins: None };
    ram.image_dir = Some(images.to_owned());
    saved
}

/// Saves an image of a disk holding `\Docs\Notes.txt` and a file of `big` bytes, as a save would.
async fn save_image(files: &ImageFiles, big: usize) {
    let fs = RamFs::new(1 << 30);
    let path = |path: &str| RemotePath::new(path).unwrap();
    fs.mkdir(&path("/Docs")).await.unwrap();
    for (file, data) in [
        ("/Docs/Notes.txt", b"hello".to_vec()),
        ("/big", vec![7; big]),
    ] {
        let handle = fs
            .open(&path(file), OpenMode::write(Disposition::CreateNew))
            .await
            .unwrap();
        fs.write(&handle, 0, Bytes::from(data)).await.unwrap();
        fs.close(handle).await.unwrap();
    }
    let meta = ImageMeta {
        capacity: 1 << 30,
        generation: 1,
        saved_at: SystemTime::now(),
    };
    files.save(&fs.snapshot(), meta, |_| {}).unwrap();
}

/// FR-RAM-07 through a drive: a mode 2 disk comes up with what its image holds; a damaged image
/// keeps it from mounting, with E-RAM-IMAGE, and stays as it was.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn a_mode_2_disk_mounts_with_its_image_and_not_with_a_damaged_one() {
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM image M5-07", 64, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    save_image(&files, 3 * MIB as usize).await;
    let mut world = world(vec![saved]);

    let letter = world.mounted(id).await;
    let notes = tokio::task::block_in_place(|| {
        fs::read_to_string(root(letter).join("Docs").join("Notes.txt")).unwrap()
    });
    assert_eq!(notes, "hello");
    let big = tokio::task::block_in_place(|| fs::read(root(letter).join("big")).unwrap());
    assert_eq!(big, vec![7; 3 * MIB as usize]);
    world.unmounted(id).await;

    let mut bytes = fs::read(files.image()).unwrap();
    let middle = bytes.len() / 2;
    bytes[middle] ^= 1;
    fs::write(files.image(), &bytes).unwrap();
    world.manager.mount(id).await.unwrap();
    assert_eq!(world.next_event().await.state, MountState::Connecting);
    let failed = world.next_event().await;
    let MountState::Error(MountError::RamImage { problem, image, .. }) = failed.state else {
        panic!("{failed:?}");
    };
    assert_eq!(problem, RamImageProblem::Damaged);
    assert_eq!(image, files.image());
    assert_eq!(fs::read(files.image()).unwrap(), bytes, "kept as it was");
}

/// FR-RAM-07: an image bigger than the disk refuses the mount with E-RAM-FULL.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn an_image_bigger_than_the_disk_does_not_mount() {
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM too big M5-07", 16, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    save_image(&files, 17 * MIB as usize).await;
    let mut world = world(vec![saved]);

    world.manager.mount(id).await.unwrap();
    assert_eq!(world.next_event().await.state, MountState::Connecting);
    let failed = world.next_event().await;
    let MountState::Error(MountError::RamFull { needs, size, .. }) = failed.state else {
        panic!("{failed:?}");
    };
    assert_eq!(size, 16 * MIB);
    assert!(needs > 17 * MIB, "{needs}");
}

/// What the image says it holds, by its generation.
fn generation(files: &ImageFiles) -> Option<u64> {
    files.info().unwrap().map(|info| info.header.generation)
}

/// FR-RAM-05 through a drive (M5-08): what is written to a mode 2 disk is saved at unmount and
/// comes back at the next mount; an unmount with nothing changed writes nothing; *Save now* writes
/// whatever the disk holds.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn a_mode_2_disk_keeps_what_was_written_across_an_unmount() {
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM kept M5-08", 64, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    let mut world = world(vec![saved]);

    let letter = world.mounted(id).await;
    tokio::task::block_in_place(|| {
        fs::create_dir(root(letter).join("Docs")).unwrap();
        fs::write(root(letter).join("Docs").join("Notes.txt"), "kept").unwrap();
        fs::write(root(letter).join("big"), vec![9; 5 * MIB as usize]).unwrap();
    });
    world.unmounted(id).await;
    assert_eq!(generation(&files), Some(1));

    let letter = world.mounted(id).await;
    let (notes, big) = tokio::task::block_in_place(|| {
        (
            fs::read_to_string(root(letter).join("Docs").join("Notes.txt")).unwrap(),
            fs::read(root(letter).join("big")).unwrap(),
        )
    });
    assert_eq!(notes, "kept");
    assert_eq!(big, vec![9; 5 * MIB as usize]);
    let status = world.manager.ram_status(id).unwrap().borrow().clone();
    assert!(status.last_saved.is_some(), "the image's time");

    let before = SystemTime::now();
    let saved_at = world.manager.save_now(id).await.unwrap();
    assert!(saved_at >= before);
    assert_eq!(
        generation(&files),
        Some(2),
        "Save now writes even unchanged"
    );
    let status = world.manager.ram_status(id).unwrap().borrow().clone();
    assert_eq!(status.last_saved, Some(saved_at));
    assert_eq!(status.save_failed, None);

    // Reading changed nothing since, so the unmount writes nothing.
    let written = fs::metadata(files.image()).unwrap().modified().unwrap();
    world.unmounted(id).await;
    assert_eq!(generation(&files), Some(2));
    assert_eq!(
        fs::metadata(files.image()).unwrap().modified().unwrap(),
        written
    );
}

/// What a program wrote to a file it still has open is in Windows' cache only: *Save now* and the
/// unmount put it in the image all the same.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn a_mode_2_disk_saves_what_open_files_were_written() {
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM open files", 64, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    let mut world = world(vec![saved]);
    let letter = world.mounted(id).await;
    let mut open =
        tokio::task::block_in_place(|| File::create(root(letter).join("open.txt")).unwrap());

    tokio::task::block_in_place(|| open.write_all(b"first").unwrap());
    world.manager.save_now(id).await.unwrap();
    assert_eq!(saved_file(&files, "/open.txt").await, b"first");

    tokio::task::block_in_place(|| open.write_all(b", then second").unwrap());
    world.unmounted(id).await;
    assert_eq!(saved_file(&files, "/open.txt").await, b"first, then second");
}

/// What the image has for a small file.
async fn saved_file(files: &ImageFiles, path: &str) -> Vec<u8> {
    let loaded = files
        .load(64 * MIB, |_| std::ops::ControlFlow::Continue(()))
        .unwrap()
        .unwrap();
    let path = RemotePath::new(path).unwrap();
    let handle = loaded.fs.open(&path, OpenMode::read()).await.unwrap();
    loaded.fs.read(&handle, 0, 4096).await.unwrap().to_vec()
}

/// FR-APP-05, OD-9 through a drive: the session's end saves a mode 2 disk however long it takes,
/// and the image has what was written just before.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs WinFsp"]
async fn the_session_end_saves_a_mode_2_disk() {
    let images = TempDir::new().unwrap();
    let saved = kept_disk("RAM session M5-08", 256, images.path());
    let id = saved.id;
    let files = ImageFiles::new(images.path().to_owned(), false, id);
    let mut world = world(vec![saved]);

    let letter = world.mounted(id).await;
    tokio::task::block_in_place(|| {
        fs::write(root(letter).join("last"), vec![3; 128 * MIB as usize]).unwrap();
    });
    // A limit no save of 128 MiB keeps to, which the save is not held to.
    let all_gone = world
        .manager
        .shutdown_within(Duration::from_millis(1), &[id])
        .await;
    assert!(all_gone);
    assert!(is_letter_free(letter).unwrap(), "the drive is gone");
    let loaded = files
        .load(256 * MIB, |_| std::ops::ControlFlow::Continue(()))
        .unwrap()
        .unwrap();
    assert_eq!(loaded.header.generation, 1);
    assert_eq!(loaded.header.data_bytes, 128 * MIB);
}
