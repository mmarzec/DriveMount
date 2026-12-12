// SPDX-License-Identifier: GPL-3.0-or-later

//! Spike M5-01: RAM disk questions (throw-away). See docs/spikes/m5-01-ram.md.
//!
//! - `mount R: [--lock global|file] [--prefix slug]`: a RAM disk on R:, through the real WinFsp
//!   adapter, as a local disk unless a prefix is given. Stays until `quit` on stdin, or a kill.
//! - `bench --path DIR [--mount R: --lock global|file] [...]`: sequential, random and small-file
//!   speed through Win32 calls, on a drive the command mounts itself or on any folder.
//! - `lock-test --gib N`: whether `SetProcessWorkingSetSize` and `VirtualLock` work unelevated.
//! - `hold --gib N [--lock] [--seconds S]`: N GiB of "RAM disk" memory, reporting how much of it
//!   stays resident while `pressure` runs in another process.
//! - `pressure --gib N [--seconds S]`: takes N GiB and keeps touching it.
//! - `save --gib 1,4,8 --dir DIR`: writes an image, flushes, replaces atomically and reads back.

mod mem;
mod shardfs;

use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, Read, Write};
use std::os::windows::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow, bail};
use drivemount_vfs::{Capabilities, DriveLetter, MemFs, RemoteFs};
use drivemount_win::shell;
use drivemount_winfsp::{Volume, VolumeConfig};

const MIB: u64 = 1 << 20;
const GIB: u64 = 1 << 30;
/// No `max_write` limit for a RAM disk (plan M5-03), within what `Capabilities` holds.
const MAX_IO: u32 = 64 << 20;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let (command, rest) = args.split_first().ok_or_else(|| anyhow!("no command"))?;
    let options = Options::parse(rest)?;
    println!("elevated: {}", mem::is_elevated()?);
    match command.as_str() {
        "mount" => mount_command(&options),
        "bench" => bench_command(&options),
        "lock-test" => mem::lock_test(options.gib()?),
        "hold" => mem::hold(
            options.gib()?,
            options.flag("lock"),
            options.number("seconds", 180)?,
        ),
        "pressure" => mem::pressure(options.gib()?, options.number("seconds", 120)?),
        "save" => save_command(&options),
        "final-path" => {
            let path = options.positional.as_deref().unwrap_or(r"R:\");
            println!("canonicalize({path}) = {:?}", fs::canonicalize(path));
            Ok(())
        }
        other => bail!("unknown command {other}"),
    }
}

/// `--name value` pairs, `--flag`s and one positional argument.
struct Options {
    positional: Option<String>,
    named: HashMap<String, String>,
}

impl Options {
    fn parse(args: &[String]) -> Result<Self> {
        let mut positional = None;
        let mut named = HashMap::new();
        let mut args = args.iter().peekable();
        while let Some(arg) = args.next() {
            if let Some(name) = arg.strip_prefix("--") {
                let value = match args.peek() {
                    Some(next) if !next.starts_with("--") => args.next().cloned(),
                    _ => None,
                };
                named.insert(name.to_owned(), value.unwrap_or_default());
            } else {
                positional = Some(arg.clone());
            }
        }
        Ok(Self { positional, named })
    }

    fn get(&self, name: &str) -> Option<&str> {
        self.named.get(name).map(String::as_str)
    }

    fn flag(&self, name: &str) -> bool {
        self.named.contains_key(name)
    }

    fn number(&self, name: &str, default: u64) -> Result<u64> {
        self.get(name)
            .map_or(Ok(default), |value| value.parse().context(name.to_owned()))
    }

    fn gib(&self) -> Result<u64> {
        self.get("gib")
            .ok_or_else(|| anyhow!("--gib is needed"))?
            .parse()
            .context("--gib")
    }
}

fn letter(text: &str) -> Result<DriveLetter> {
    text.chars()
        .next()
        .and_then(DriveLetter::new)
        .ok_or_else(|| anyhow!("not a drive letter: {text}"))
}

#[derive(Clone, Copy, Debug)]
enum Lock {
    /// `MemFs` as it is: one `Mutex` over the tree and the handles.
    Global,
    /// `ShardFs`: the tree under a `RwLock`, data under each file's own lock.
    PerFile,
    /// `RamFs` from `crates/drivemount-ram` (M5-03), with room for the benchmark's files.
    Ram,
}

impl Lock {
    fn parse(text: Option<&str>) -> Result<Self> {
        match text.unwrap_or("global") {
            "global" => Ok(Self::Global),
            "file" => Ok(Self::PerFile),
            "ram" => Ok(Self::Ram),
            other => bail!("--lock global|file|ram, not {other}"),
        }
    }

    fn file_system(self) -> Arc<dyn RemoteFs> {
        let capabilities = Capabilities {
            posix_rename: true,
            fsync: true,
            statvfs: true,
            max_read: MAX_IO,
            max_write: MAX_IO,
        };
        match self {
            Self::Global => Arc::new(MemFs::with_capabilities(capabilities)),
            Self::PerFile => Arc::new(shardfs::ShardFs::with_capabilities(capabilities)),
            Self::Ram => Arc::new(drivemount_ram::RamFs::new(32 << 30)),
        }
    }
}

/// A RAM disk on a letter, through the adapter the app ships (8 dispatcher threads).
struct RamDrive {
    volume: Volume,
    letter: DriveLetter,
    _runtime: tokio::runtime::Runtime,
}

impl RamDrive {
    fn mount(letter: DriveLetter, lock: Lock, prefix: Option<&str>, ttl: u64) -> Result<Self> {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()?;
        let config = VolumeConfig {
            slug: prefix.unwrap_or_default().to_owned(),
            label: "RAM spike".to_owned(),
            file_system_name: "DM-RAM".to_owned(),
            op_timeout: Duration::from_secs(30),
            cache_ttl: Duration::from_secs(ttl),
            threads: 8,
            read_only: false,
        };
        let volume = Volume::new(lock.file_system(), config, runtime.handle().clone());
        let started = Instant::now();
        volume
            .start(letter)
            .map_err(|error| anyhow!("mount: {error}"))?;
        let mounted = started.elapsed();
        shell::notify_drive_added(letter);
        println!(
            "mounted {letter} ({lock:?} lock, {}, cache TTL {ttl} s) in {} ms",
            prefix.map_or("local disk".to_owned(), |p| format!(r"prefix \drivemount\{p}")),
            mounted.as_millis()
        );
        Ok(Self {
            volume,
            letter,
            _runtime: runtime,
        })
    }
}

impl Drop for RamDrive {
    fn drop(&mut self) {
        let started = Instant::now();
        self.volume.stop();
        shell::notify_drive_removed(self.letter);
        println!(
            "unmounted {} in {} ms",
            self.letter,
            started.elapsed().as_millis()
        );
    }
}

fn mount_command(options: &Options) -> Result<()> {
    let letter = letter(options.positional.as_deref().unwrap_or("R:"))?;
    let drive = RamDrive::mount(
        letter,
        Lock::parse(options.get("lock"))?,
        options.get("prefix"),
        options.number("ttl", 5)?,
    )?;
    if let Some(marker) = options.get("until") {
        // Unmounts once `marker` exists: for scripts that cannot keep stdin open.
        let marker = Path::new(marker);
        while !marker.exists() {
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("{}", mem::process_memory()?);
        fs::remove_file(marker).ok();
        drop(drive);
        return Ok(());
    }
    println!("type 'mem' for memory use, 'quit' to unmount");
    for line in std::io::stdin().lock().lines() {
        // Windows PowerShell 5.1 starts redirected stdin with a BOM (spike M0-1).
        match line?.trim_start_matches('\u{feff}').trim() {
            "quit" => break,
            "mem" => println!("{}", mem::process_memory()?),
            "" => {}
            other => println!("unknown: {other}"),
        }
    }
    drop(drive);
    Ok(())
}

fn bench_command(options: &Options) -> Result<()> {
    let drive = match options.get("mount") {
        Some(text) => Some(RamDrive::mount(
            letter(text)?,
            Lock::parse(options.get("lock"))?,
            None,
            options.number("ttl", 5)?,
        )?),
        None => None,
    };
    let root = PathBuf::from(
        options
            .get("path")
            .ok_or_else(|| anyhow!("--path is needed"))?,
    )
    .join("m5-01-bench");
    if root.exists() {
        fs::remove_dir_all(&root)?;
    }
    fs::create_dir_all(&root)?;
    let bench = Bench {
        root,
        seq_mib: options.number("seq-mib", 4096)?,
        rand_ops: options.number("rand-ops", 200_000)?,
        small: options.number("small", 100_000)?,
        threads: options.number("threads", 8)? as usize,
        small_threads: options.number("small-threads", 0)? as usize,
        skip_data: options.flag("small-only"),
    };
    let result = bench.run();
    if drive.is_some() {
        println!("memory before unmount: {}", mem::process_memory()?);
    }
    fs::remove_dir_all(&bench.root).ok();
    drop(drive);
    result
}

struct Bench {
    root: PathBuf,
    seq_mib: u64,
    rand_ops: u64,
    small: u64,
    threads: usize,
    small_threads: usize,
    skip_data: bool,
}

impl Bench {
    fn run(&self) -> Result<()> {
        if !self.skip_data {
            self.data()?;
        }
        self.small_files()
    }

    fn data(&self) -> Result<()> {
        let chunk = random_bytes(MIB as usize);
        let one = self.root.join("seq.bin");
        let parts: Vec<PathBuf> = (0..self.threads)
            .map(|t| self.root.join(format!("part{t}.bin")))
            .collect();
        let part_mib = self.seq_mib / self.threads as u64;

        let secs = timed(|| write_file(&one, self.seq_mib, &chunk))?;
        report("seq write 1 MiB, 1 thread", self.seq_mib as f64 / secs, "MiB/s");
        let secs = timed(|| read_file(&one, self.seq_mib))?;
        report("seq read 1 MiB, 1 thread", self.seq_mib as f64 / secs, "MiB/s");
        let secs = timed(|| parallel(&parts, |p| write_file(p, part_mib, &chunk)))?;
        report(
            &format!("seq write 1 MiB, {} threads", self.threads),
            self.seq_mib as f64 / secs,
            "MiB/s",
        );
        let secs = timed(|| parallel(&parts, |p| read_file(p, part_mib)))?;
        report(
            &format!("seq read 1 MiB, {} threads", self.threads),
            self.seq_mib as f64 / secs,
            "MiB/s",
        );

        let ops = self.rand_ops;
        let per_thread = ops / self.threads as u64;
        for write in [false, true] {
            let kind = if write { "write" } else { "read" };
            let secs = timed(|| random_io(&one, self.seq_mib * MIB, ops, write))?;
            report(&format!("rand {kind} 4 KiB, 1 thread"), ops as f64 / secs, "IOPS");
            let secs = timed(|| {
                parallel(&parts, |p| random_io(p, part_mib * MIB, per_thread, write))
            })?;
            report(
                &format!("rand {kind} 4 KiB, {} threads, own files", self.threads),
                ops as f64 / secs,
                "IOPS",
            );
            let same: Vec<PathBuf> = vec![one.clone(); self.threads];
            let secs = timed(|| {
                parallel(&same, |p| random_io(p, self.seq_mib * MIB, per_thread, write))
            })?;
            report(
                &format!("rand {kind} 4 KiB, {} threads, one file", self.threads),
                ops as f64 / secs,
                "IOPS",
            );
        }
        fs::remove_file(&one)?;
        for part in &parts {
            fs::remove_file(part)?;
        }

        Ok(())
    }

    fn small_files(&self) -> Result<()> {
        let small = random_bytes(1024);
        // Where a create's time goes: CreateFile, WriteFile, CloseHandle, one thread.
        let dir = self.root.join("phases");
        fs::create_dir(&dir)?;
        let (mut open, mut write, mut close) = (Duration::ZERO, Duration::ZERO, Duration::ZERO);
        let count = 1000u32;
        for i in 0..count {
            let t = Instant::now();
            let mut file = File::create(dir.join(format!("p{i}.txt")))?;
            let t1 = Instant::now();
            file.write_all(&small)?;
            let t2 = Instant::now();
            drop(file);
            let t3 = Instant::now();
            open += t1 - t;
            write += t2 - t1;
            close += t3 - t2;
        }
        println!(
            "| create phases, mean of {count} | CreateFile {} µs, WriteFile {} µs, CloseHandle {} µs |",
            (open / count).as_micros(),
            (write / count).as_micros(),
            (close / count).as_micros()
        );
        fs::remove_dir_all(&dir)?;
        let counts = if self.small_threads == 0 { vec![1, self.threads] } else { vec![self.small_threads] };
        for threads in counts {
            let dirs: Vec<PathBuf> = (0..threads)
                .map(|t| self.root.join(format!("small{threads}-{t}")))
                .collect();
            let per_dir = self.small / threads as u64;
            let secs = timed(|| {
                parallel(&dirs, |dir| {
                    fs::create_dir(dir)?;
                    for i in 0..per_dir {
                        fs::write(dir.join(format!("f{i:06}.txt")), &small)?;
                    }
                    Ok(())
                })
            })?;
            report(
                &format!("create {} 1 KiB files, {threads} threads", self.small),
                self.small as f64 / secs,
                "files/s",
            );
            let secs = timed(|| {
                parallel(&dirs, |dir| {
                    let count = fs::read_dir(dir)?.count() as u64;
                    if count != per_dir {
                        bail!("{} has {count} files, not {per_dir}", dir.display());
                    }
                    Ok(())
                })
            })?;
            report(
                &format!("list {} files, {threads} threads", self.small),
                self.small as f64 / secs,
                "files/s",
            );
            let secs = timed(|| {
                parallel(&dirs, |dir| {
                    for i in 0..per_dir {
                        fs::remove_file(dir.join(format!("f{i:06}.txt")))?;
                    }
                    fs::remove_dir(dir)?;
                    Ok(())
                })
            })?;
            report(
                &format!("delete {} files, {threads} threads", self.small),
                self.small as f64 / secs,
                "files/s",
            );
        }
        Ok(())
    }
}

fn timed(work: impl FnOnce() -> Result<()>) -> Result<f64> {
    let started = Instant::now();
    work()?;
    Ok(started.elapsed().as_secs_f64())
}

fn report(what: &str, value: f64, unit: &str) {
    println!("| {what} | {value:.0} {unit} |");
}

fn parallel(paths: &[PathBuf], work: impl Fn(&Path) -> Result<()> + Sync) -> Result<()> {
    std::thread::scope(|scope| {
        let workers: Vec<_> = paths
            .iter()
            .map(|path| scope.spawn(|| work(path)))
            .collect();
        workers
            .into_iter()
            .try_for_each(|worker| worker.join().map_err(|_| anyhow!("a worker panicked"))?)
    })
}

fn random_bytes(len: usize) -> Vec<u8> {
    let mut bytes = vec![0; len];
    fastrand::fill(&mut bytes);
    bytes
}

fn write_file(path: &Path, mib: u64, chunk: &[u8]) -> Result<()> {
    let mut file = File::create(path)?;
    for _ in 0..mib {
        file.write_all(chunk)?;
    }
    file.flush()?;
    Ok(())
}

fn read_file(path: &Path, mib: u64) -> Result<()> {
    let mut file = File::open(path)?;
    let mut buffer = vec![0; MIB as usize];
    let mut total = 0;
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        total += read as u64;
    }
    if total != mib * MIB {
        bail!("read {total} bytes of {}", mib * MIB);
    }
    Ok(())
}

fn random_io(path: &Path, size: u64, ops: u64, write: bool) -> Result<()> {
    let file = OpenOptions::new().read(true).write(write).open(path)?;
    let blocks = size / 4096;
    let mut buffer = random_bytes(4096);
    let mut rng = fastrand::Rng::new();
    for _ in 0..ops {
        let offset = rng.u64(0..blocks) * 4096;
        if write {
            file.seek_write(&buffer, offset)?;
        } else if file.seek_read(&mut buffer, offset)? != 4096 {
            bail!("short read");
        }
    }
    Ok(())
}

fn save_command(options: &Options) -> Result<()> {
    let dir = PathBuf::from(options.get("dir").ok_or_else(|| anyhow!("--dir is needed"))?);
    fs::create_dir_all(&dir)?;
    let sizes: Vec<u64> = options
        .get("gib")
        .unwrap_or("1,4,8")
        .split(',')
        .map(str::parse)
        .collect::<Result<_, _>>()?;
    let image = dir.join("image.bin");
    let temporary = dir.join("image.tmp");
    println!("| Size | Round | Write | Flush | Replace | Save total | Read (cached) | Read (unbuffered) |");
    println!("|---|---|---|---|---|---|---|---|");
    for gib in sizes {
        // The RAM disk's contents: random, so nothing on the way can compress it.
        let data = mem::Region::new(gib * GIB)?;
        data.fill_random();
        for round in ["new", "replace"] {
            let started = Instant::now();
            let mut file = File::create(&temporary)?;
            for chunk in data.as_slice().chunks(4 * MIB as usize) {
                file.write_all(chunk)?;
            }
            let written = started.elapsed();
            file.sync_all()?; // FlushFileBuffers
            let flushed = started.elapsed();
            drop(file);
            mem::replace_file(&temporary, &image)?;
            let saved = started.elapsed();

            let started = Instant::now();
            compare(File::open(&image)?, data.as_slice(), None)?;
            let cached = started.elapsed();
            let started = Instant::now();
            let unbuffered = OpenOptions::new()
                .read(true)
                .custom_flags(mem::FILE_FLAG_NO_BUFFERING)
                .open(&image)?;
            let buffer = mem::Region::new(4 * MIB)?;
            compare(unbuffered, data.as_slice(), Some(buffer))?;
            let uncached = started.elapsed();

            let rate = |d: Duration| gib as f64 * 1024.0 / d.as_secs_f64();
            println!(
                "| {gib} GiB | {round} | {:.2} s | {:.2} s | {:.0} ms | **{:.2} s** ({:.0} MiB/s) | {:.2} s ({:.0} MiB/s) | {:.2} s ({:.0} MiB/s) |",
                written.as_secs_f64(),
                (flushed - written).as_secs_f64(),
                (saved - flushed).as_secs_f64() * 1000.0,
                saved.as_secs_f64(),
                rate(saved),
                cached.as_secs_f64(),
                rate(cached),
                uncached.as_secs_f64(),
                rate(uncached),
            );
        }
        fs::remove_file(&image)?;
    }
    Ok(())
}

/// Reads the whole file in 4 MiB pieces and checks it against `expected`.
fn compare(mut file: File, expected: &[u8], aligned: Option<mem::Region>) -> Result<()> {
    let mut own = Vec::new();
    let buffer: &mut [u8] = match &aligned {
        Some(region) => region.as_mut_slice(),
        None => {
            own.resize(4 * MIB as usize, 0);
            &mut own
        }
    };
    let mut position = 0;
    loop {
        let read = file.read(buffer)?;
        if read == 0 {
            break;
        }
        if buffer[..read] != expected[position..position + read] {
            bail!("the image differs at {position}");
        }
        position += read;
    }
    if position != expected.len() {
        bail!("the image has {position} bytes, not {}", expected.len());
    }
    Ok(())
}
