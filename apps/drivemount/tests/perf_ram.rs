// SPDX-License-Identifier: GPL-3.0-or-later

//! A RAM disk's speed against a folder on an NVMe disk, for `docs/perf/ram-v1.md` (M5-09):
//! sequential 1 MiB, random 4 KiB, creating 100,000 small files, and writes that are each flushed
//! to the disk before the next (as databases, git and package managers do), on a RAM disk as the
//! app makes it (through the manager and the real factory), as a local disk and as a network drive.
//!
//! These are measurements, not checks: they assert only that what was written reads back. They
//! need WinFsp, about 6 GiB of memory and of the folder's disk, and several minutes, so they are
//! never run by CI. Run them in release, by themselves:
//!
//! ```text
//! cargo test --release -p drivemount --test perf_ram -- --ignored --nocapture --test-threads=1
//! ```
//!
//! `PERF_FOLDER` names the folder to compare with (by default a new one in `%TEMP%`).
//! `PERF_SEQ_MIB`, `PERF_RANDOM_OPS`, `PERF_SMALL_FILES`, `PERF_FLUSH_OPS` and `PERF_FLUSH_FILES`
//! make the runs smaller, for trying the harness out. The drive is served by this same process, as in `ram_drive.rs`.

#![cfg(windows)]
#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::env;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::windows::fs::FileExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::thread;
use std::time::{Duration, Instant};

use drivemount_app::backend::{DriveFactory, SystemDriveLetters, SystemRamDisks};
use drivemount_core::config::{Config, ConfigStore};
use drivemount_core::manager::{ManagerParts, MountEvent, MountManager, MountState};
use drivemount_core::profile::{Profile, Protocol, RamProfile};
use drivemount_vfs::{
    DriveLetter, HostKeyDecision, HostKeyRequest, KbdIntRequest, LoginAnswer, LoginRequest,
    MemorySecretStore, Prompter, Remember, Secret, SecretRequest, SecretStore, async_trait,
};
use tempfile::TempDir;
use tokio::sync::broadcast;
use tokio::time::timeout;

const PATIENCE: Duration = Duration::from_secs(60);
const MIB: u64 = 1024 * 1024;
const THREADS: u64 = 8;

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

fn number(name: &str, default: u64) -> u64 {
    env::var(name).map_or(default, |text| {
        text.parse().unwrap_or_else(|_| panic!("{name}: {text}"))
    })
}

/// How big each run is.
#[derive(Clone, Copy)]
struct Sizes {
    /// The sequential file, and the 8 files of the 8-thread run together.
    seq_mib: u64,
    random_ops: u64,
    small_files: u64,
    /// 4 KiB appends, each flushed, on one thread and over all 8.
    flush_ops: u64,
    /// Small files, each flushed before it is closed.
    flush_files: u64,
}

impl Sizes {
    fn from_env() -> Self {
        Self {
            seq_mib: number("PERF_SEQ_MIB", 4096),
            random_ops: number("PERF_RANDOM_OPS", 200_000),
            small_files: number("PERF_SMALL_FILES", 100_000),
            flush_ops: number("PERF_FLUSH_OPS", 20_000),
            flush_files: number("PERF_FLUSH_FILES", 10_000),
        }
    }

    /// The file the random runs work in, and each of the 8 threads' own: together as big as the
    /// sequential file.
    fn random_file(self) -> u64 {
        (self.seq_mib / THREADS).max(1) * MIB
    }

    /// A RAM disk that holds the largest run, with room to spare.
    fn ram_disk_mib(self) -> u64 {
        self.seq_mib * 3 / 2 + 512
    }
}

/// xorshift64*, the same on every run.
struct Random(u64);

impl Random {
    fn below(&mut self, limit: u64) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) % limit.max(1)
    }
}

/// One result, with its unit.
struct Row {
    what: &'static str,
    value: f64,
    unit: &'static str,
}

fn rate(what: &'static str, amount: f64, took: Duration, unit: &'static str) -> Row {
    let row = Row {
        what,
        value: amount / took.as_secs_f64(),
        unit,
    };
    eprintln!("  {what}: {:.0} {unit} ({took:.2?})", row.value);
    row
}

/// A block that differs from file to file and from block to block, so nothing is all zeros.
fn block(seed: u64, len: usize) -> Vec<u8> {
    let mut random = Random(seed | 1);
    (0..len / 8)
        .flat_map(|_| random.below(u64::MAX).to_le_bytes())
        .collect()
}

/// Writes `mib` MiB to `path` in 1 MiB calls, and flushes it.
fn write_file(path: &Path, mib: u64, seed: u64) {
    let data = block(seed, MIB as usize);
    let mut file = File::create(path).unwrap();
    for _ in 0..mib {
        file.write_all(&data).unwrap();
    }
    file.sync_all().unwrap();
}

/// Reads `path` in 1 MiB calls, and returns how much it read.
fn read_file(path: &Path) -> u64 {
    let mut file = File::open(path).unwrap();
    let mut buffer = vec![0; MIB as usize];
    let mut total = 0;
    loop {
        let read = file.read(&mut buffer).unwrap();
        if read == 0 {
            return total;
        }
        total += read as u64;
    }
}

/// Runs `work` on `THREADS` threads at once, each with its number, and times them all.
fn on_threads(work: impl Fn(u64) + Sync) -> Duration {
    let start = Instant::now();
    thread::scope(|scope| {
        for index in 0..THREADS {
            let work = &work;
            scope.spawn(move || work(index));
        }
    });
    start.elapsed()
}

fn sequential(root: &Path, sizes: Sizes, rows: &mut Vec<Row>) {
    let mib = sizes.seq_mib;
    let file = root.join("seq.bin");
    let start = Instant::now();
    write_file(&file, mib, 1);
    rows.push(rate(
        "Seq write 1 MiB, 1 thread",
        mib as f64,
        start.elapsed(),
        "MiB/s",
    ));
    let start = Instant::now();
    assert_eq!(read_file(&file), mib * MIB);
    rows.push(rate(
        "Seq read 1 MiB, 1 thread",
        mib as f64,
        start.elapsed(),
        "MiB/s",
    ));
    fs::remove_file(&file).unwrap();

    let each = (mib / THREADS).max(1);
    let path = |index: u64| root.join(format!("seq-{index}.bin"));
    let took = on_threads(|index| write_file(&path(index), each, 10 + index));
    rows.push(rate(
        "Seq write 1 MiB, 8 threads, own files",
        (each * THREADS) as f64,
        took,
        "MiB/s",
    ));
    let took = on_threads(|index| assert_eq!(read_file(&path(index)), each * MIB));
    rows.push(rate(
        "Seq read 1 MiB, 8 threads, own files",
        (each * THREADS) as f64,
        took,
        "MiB/s",
    ));
    for index in 0..THREADS {
        fs::remove_file(path(index)).unwrap();
    }
}

/// `ops` reads or writes of 4 KiB at random aligned offsets in `file`.
fn random_io(file: &File, len: u64, ops: u64, seed: u64, writing: bool) {
    let mut random = Random(seed | 1);
    let mut buffer = block(seed, 4096);
    let pages = len / 4096;
    for _ in 0..ops {
        let offset = random.below(pages) * 4096;
        if writing {
            file.seek_write(&buffer, offset).unwrap();
        } else {
            let read = file.seek_read(&mut buffer, offset).unwrap();
            assert_eq!(read, 4096);
        }
    }
}

fn open_rw(path: &Path) -> File {
    OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .unwrap()
}

fn random(root: &Path, sizes: Sizes, rows: &mut Vec<Row>) {
    let len = sizes.random_file();
    let ops = sizes.random_ops;
    let path = |index: u64| root.join(format!("random-{index}.bin"));
    for index in 0..THREADS {
        write_file(&path(index), len / MIB, 20 + index);
    }

    let one = open_rw(&path(0));
    for (what, writing) in [
        ("Rand read 4 KiB, 1 thread", false),
        ("Rand write 4 KiB, 1 thread", true),
    ] {
        let start = Instant::now();
        random_io(&one, len, ops, 30, writing);
        rows.push(rate(what, ops as f64, start.elapsed(), "IOPS"));
    }
    drop(one);

    let each = ops / THREADS;
    for (what, writing) in [
        ("Rand read 4 KiB, 8 threads, own files", false),
        ("Rand write 4 KiB, 8 threads, own files", true),
    ] {
        let files: Vec<File> = (0..THREADS).map(|index| open_rw(&path(index))).collect();
        let took = on_threads(|index| {
            random_io(&files[index as usize], len, each, 40 + index, writing);
        });
        rows.push(rate(what, (each * THREADS) as f64, took, "IOPS"));
    }
    for index in 0..THREADS {
        fs::remove_file(path(index)).unwrap();
    }
}

fn small_files(root: &Path, sizes: Sizes, rows: &mut Vec<Row>) {
    let files = sizes.small_files;
    let data = [0x5A_u8; 1024];
    let folder = root.join("small");
    fs::create_dir(&folder).unwrap();
    let start = Instant::now();
    for index in 0..files {
        fs::write(folder.join(format!("file-{index:06}.txt")), data).unwrap();
    }
    rows.push(rate(
        "Create 1 KiB files, 1 thread, one folder",
        files as f64,
        start.elapsed(),
        "files/s",
    ));
    let start = Instant::now();
    let listed = fs::read_dir(&folder).unwrap().count();
    rows.push(rate("List them", listed as f64, start.elapsed(), "files/s"));
    assert_eq!(listed as u64, files);
    let start = Instant::now();
    fs::remove_dir_all(&folder).unwrap();
    rows.push(rate(
        "Delete them",
        files as f64,
        start.elapsed(),
        "files/s",
    ));

    let each = files / THREADS;
    let folder = |index: u64| root.join(format!("small-{index}"));
    let took = on_threads(|index| {
        fs::create_dir(folder(index)).unwrap();
        for file in 0..each {
            fs::write(folder(index).join(format!("file-{file:06}.txt")), data).unwrap();
        }
    });
    rows.push(rate(
        "Create 1 KiB files, 8 threads, 8 folders",
        (each * THREADS) as f64,
        took,
        "files/s",
    ));
    let took = on_threads(|index| fs::remove_dir_all(folder(index)).unwrap());
    rows.push(rate(
        "Delete them, 8 threads",
        (each * THREADS) as f64,
        took,
        "files/s",
    ));
}

/// `ops` appends of 4 KiB to `path`, each followed by `FlushFileBuffers`, as a database's log is
/// written; then checks the file's length.
fn flushed_appends(path: &Path, ops: u64, seed: u64) {
    let data = block(seed, 4096);
    let mut file = File::create(path).unwrap();
    for _ in 0..ops {
        file.write_all(&data).unwrap();
        file.sync_data().unwrap();
    }
    drop(file);
    assert_eq!(fs::metadata(path).unwrap().len(), ops * 4096);
}

fn flushes(root: &Path, sizes: Sizes, rows: &mut Vec<Row>) {
    let ops = sizes.flush_ops;
    let log = root.join("log.bin");
    let start = Instant::now();
    flushed_appends(&log, ops, 50);
    rows.push(rate(
        "Append 4 KiB + flush, 1 thread",
        ops as f64,
        start.elapsed(),
        "flushes/s",
    ));
    fs::remove_file(&log).unwrap();

    let each = ops / THREADS;
    let path = |index: u64| root.join(format!("log-{index}.bin"));
    let took = on_threads(|index| flushed_appends(&path(index), each, 60 + index));
    rows.push(rate(
        "Append 4 KiB + flush, 8 threads, own files",
        (each * THREADS) as f64,
        took,
        "flushes/s",
    ));
    for index in 0..THREADS {
        fs::remove_file(path(index)).unwrap();
    }

    let files = sizes.flush_files;
    let data = [0xA5_u8; 1024];
    let folder = root.join("flushed");
    fs::create_dir(&folder).unwrap();
    let start = Instant::now();
    for index in 0..files {
        let mut file = File::create(folder.join(format!("file-{index:06}.txt"))).unwrap();
        file.write_all(&data).unwrap();
        file.sync_all().unwrap();
    }
    rows.push(rate(
        "Create 1 KiB file + flush, 1 thread",
        files as f64,
        start.elapsed(),
        "files/s",
    ));
    assert_eq!(fs::read_dir(&folder).unwrap().count() as u64, files);
    fs::remove_dir_all(&folder).unwrap();
}

fn bench(root: &Path, sizes: Sizes) -> Vec<Row> {
    let mut rows = Vec::new();
    sequential(root, sizes, &mut rows);
    random(root, sizes, &mut rows);
    small_files(root, sizes, &mut rows);
    flushes(root, sizes, &mut rows);
    rows
}

/// A RAM disk mounted through the manager, as the app would.
struct Mounted {
    _folder: TempDir,
    manager: MountManager,
    events: broadcast::Receiver<MountEvent>,
    id: uuid::Uuid,
    letter: DriveLetter,
}

async fn next_event(events: &mut broadcast::Receiver<MountEvent>) -> MountEvent {
    timeout(PATIENCE, events.recv())
        .await
        .expect("no event came")
        .expect("the event channel broke")
}

async fn mount_ram_disk(size_mib: u64, network_drive: bool) -> Mounted {
    let folder = TempDir::new().unwrap();
    let mut ram = RamProfile::new(size_mib);
    ram.network_drive = network_drive;
    let profile = Profile::new("RAM perf M5-09", Protocol::Ram(ram));
    let id = profile.id;
    let mut store = ConfigStore::open(folder.path().join("config.toml"));
    store
        .save(&Config {
            profiles: vec![profile],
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
    let mut events = manager.subscribe();
    manager.mount(id).await.unwrap();
    assert_eq!(next_event(&mut events).await.state, MountState::Connecting);
    let mounted = next_event(&mut events).await;
    assert_eq!(mounted.state, MountState::Mounted, "{mounted:?}");
    let letter = mounted.detail.unwrap().letter;
    Mounted {
        _folder: folder,
        manager,
        events,
        id,
        letter,
    }
}

impl Mounted {
    fn root(&self) -> PathBuf {
        PathBuf::from(format!(r"{}\", self.letter))
    }

    async fn unmount(mut self) {
        self.manager.unmount(self.id).await;
        assert_eq!(
            next_event(&mut self.events).await.state,
            MountState::Unmounting
        );
        assert_eq!(
            next_event(&mut self.events).await.state,
            MountState::Disconnected
        );
    }
}

/// One run per place, then a table with a column for each.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement: needs WinFsp, ~6 GiB of memory and of disk, and minutes; never on CI"]
async fn ram_disk_against_an_nvme_folder() {
    let sizes = Sizes::from_env();
    let mut columns: Vec<(String, Vec<Row>)> = Vec::new();

    for network_drive in [false, true] {
        let what = if network_drive {
            "RAM disk, network drive"
        } else {
            "RAM disk, local disk"
        };
        eprintln!("{what}");
        let drive = mount_ram_disk(sizes.ram_disk_mib(), network_drive).await;
        let root = drive.root();
        let rows = tokio::task::block_in_place(|| bench(&root, sizes));
        drive.unmount().await;
        columns.push((what.to_owned(), rows));
    }

    let (_kept, folder) = match env::var_os("PERF_FOLDER") {
        Some(folder) => (None, PathBuf::from(folder)),
        None => {
            let temp = TempDir::new().unwrap();
            let path = temp.path().to_owned();
            (Some(temp), path)
        }
    };
    let place = format!("Folder {}", folder.display());
    eprintln!("{place}");
    let rows = tokio::task::block_in_place(|| bench(&folder, sizes));
    columns.push((place, rows));

    println!(
        "\n| | {} |",
        columns
            .iter()
            .map(|(name, _)| name.as_str())
            .collect::<Vec<_>>()
            .join(" | ")
    );
    println!("|---|{}", "---|".repeat(columns.len()));
    for (index, row) in columns[0].1.iter().enumerate() {
        let values: Vec<String> = columns
            .iter()
            .map(|(_, rows)| format!("{} {}", thousands(rows[index].value), rows[index].unit))
            .collect();
        println!("| {} | {} |", row.what, values.join(" | "));
    }
}

/// 1234567.8 as "1,234,568".
fn thousands(value: f64) -> String {
    let digits = format!("{:.0}", value);
    let mut out = String::new();
    for (index, digit) in digits.chars().enumerate() {
        if index > 0 && (digits.len() - index) % 3 == 0 {
            out.push(',');
        }
        out.push(digit);
    }
    out
}
