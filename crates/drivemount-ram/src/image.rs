// SPDX-License-Identifier: GPL-3.0-or-later

//! RAM disk images, format version 1 ([ADR-0006](../../../docs/adr/0006-ram-disk-persistence.md)):
//! a header, the tree, the file data and a trailer, each checked with a CRC32C. Written from a
//! [`Snapshot`] and read back into a [`RamFs`], over any [`Write`] and [`Read`], so all of it tests
//! without a disk.
//!
//! | Part | Content |
//! |---|---|
//! | Header, 64 bytes | `DMRAMIMG`, version `u32`, flags `u32`, size limit `u64`, generation `u64`, saved at `i64` (ms since 1970), entries `u64`, data bytes `u64`, 4 reserved bytes, CRC32C of the 60 bytes before it |
//! | Tree | per entry, the root first and a parent before its children: id `u64`, parent `u64`, kind `u8` (1 directory, 2 file), permissions `u32`, modified and accessed `i64` (100 ns since 1601), size `u64`, name length `u16`, the name in UTF-8 |
//! | Data | per file with data, in tree order: id `u64`, runs `u32`, then per run offset `u64`, length `u32` and the bytes |
//! | Trailer, 24 bytes | `DMRAMEND`, the file's length `u64`, CRC32C of everything before the trailer `u32`, 4 reserved bytes |
//!
//! Little-endian throughout. A run is one page: it starts on a [`PAGE_SIZE`] boundary, holds 1 to
//! [`PAGE_SIZE`] bytes and ends within the file's size. Pages of zeros are left out; what no run
//! holds reads as zeros. "Data bytes" is the sum of the runs' lengths.

use std::io::{self, ErrorKind, Read, Write};
use std::ops::ControlFlow;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, mpsc};
use std::thread;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use drivemount_vfs::{Attr, FileKind, FsError};

use crate::RamFs;
use crate::fs::entry_cost;
use crate::pages::{PAGE_SIZE, Page, Pages, page_of};
use crate::snapshot::{Snapshot, SnapshotEntry};

/// The format version this DriveMount writes, and the newest it reads.
pub const IMAGE_VERSION: u32 = 1;

const MAGIC: &[u8; 8] = b"DMRAMIMG";
const END_MAGIC: &[u8; 8] = b"DMRAMEND";
const HEADER_LEN: usize = 64;
const TRAILER_LEN: usize = 24;
/// An entry's fixed part, before its name.
const ENTRY_LEN: usize = 8 + 8 + 1 + 4 + 8 + 8 + 8 + 2;
const KIND_DIR: u8 = 1;
const KIND_FILE: u8 = 2;
/// Seconds from 1601 to 1970, both UTC: where Windows' file times start against Unix's.
const FROM_1601: u64 = 11_644_473_600;

/// What an image's header says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageHeader {
    /// Its format version.
    pub version: u32,
    /// The disk's size limit when it was saved, in bytes.
    pub capacity: u64,
    /// One more than the image it replaced, 1 for a disk's first.
    pub generation: u64,
    /// When it was saved, to the millisecond.
    pub saved_at: SystemTime,
    /// How many directories and files it holds, the root included.
    pub entries: u64,
    /// The bytes of file data in it: what the disk holds, less pages of zeros.
    pub data_bytes: u64,
}

/// What an image holds, read from its header and tree without its data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageInfo {
    /// Its header.
    pub header: ImageHeader,
    /// What it takes on a disk once loaded, counted as [`RamFs::used`] counts: the data and the
    /// entries. A disk smaller than this cannot load it (FR-RAM-07, FR-RAM-11).
    pub used: u64,
}

/// An image read back.
pub struct Loaded {
    /// A file system holding it, with no change counted yet.
    pub fs: RamFs,
    /// Its header.
    pub header: ImageHeader,
}

/// How far writing or reading an image has got, in bytes of file data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Progress {
    /// The bytes written or read so far.
    pub done: u64,
    /// The bytes there are.
    pub total: u64,
}

impl Progress {
    /// Done as a whole percentage, 100 when there is nothing to do.
    #[must_use]
    pub fn percent(self) -> u8 {
        if self.total == 0 {
            return 100;
        }
        // At most 100, so it fits.
        u8::try_from(u128::from(self.done.min(self.total)) * 100 / u128::from(self.total))
            .unwrap_or(100)
    }
}

/// Why an image could not be read.
#[derive(Debug, thiserror::Error)]
pub enum ImageError {
    /// It failed a check: not an image, cut short, a CRC that does not match, or a tree that does
    /// not hold together. The reason is for the log (E-RAM-IMAGE).
    #[error("the image is damaged: {0}")]
    Damaged(String),
    /// A newer DriveMount wrote it, in a version or with flags this one does not know (E-RAM-IMAGE).
    #[error(
        "the image was made by a newer DriveMount (format version {version}, flags {flags:#x})"
    )]
    Newer {
        /// Its format version.
        version: u32,
        /// Its flags.
        flags: u32,
    },
    /// It holds more than the disk's size (E-RAM-FULL).
    #[error("the image needs {needs} bytes, more than the disk's {capacity}")]
    TooBig {
        /// What it takes once loaded, as [`ImageInfo::used`].
        needs: u64,
        /// The disk's size limit.
        capacity: u64,
    },
    /// The chosen image folder is not there, as on a removed USB disk (E-RAM-IMAGE). The disk does
    /// not mount: an empty one would replace the image at its next save (FR-RAM-07).
    #[error("the image folder {} is not available", .0.display())]
    FolderMissing(std::path::PathBuf),
    /// The progress callback asked to stop.
    #[error("loading was cancelled")]
    Cancelled,
    /// Reading failed.
    #[error(transparent)]
    Io(io::Error),
}

fn damaged(reason: impl Into<String>) -> ImageError {
    ImageError::Damaged(reason.into())
}

/// A read that ran out of file means the image was cut short; any other failure is the disk's.
fn read_failed(error: io::Error) -> ImageError {
    if error.kind() == ErrorKind::UnexpectedEof {
        damaged("it ends early")
    } else {
        ImageError::Io(error)
    }
}

/// The time as Windows keeps it: 100 ns units since 1601, UTC. Times outside `i64` are clamped.
fn to_file_time(time: SystemTime) -> i64 {
    let since_1601 = |since_1970: i128| since_1970 + i128::from(FROM_1601) * 10_000_000;
    let units = match time.duration_since(UNIX_EPOCH) {
        Ok(after) => since_1601((after.as_nanos() / 100) as i128),
        Err(before) => since_1601(-((before.duration().as_nanos() / 100) as i128)),
    };
    i64::try_from(units).unwrap_or(if units < 0 { i64::MIN } else { i64::MAX })
}

fn from_file_time(units: i64) -> SystemTime {
    let since_1970 = i128::from(units) - i128::from(FROM_1601) * 10_000_000;
    let units = since_1970.unsigned_abs();
    // Within `i64`'s range of 100 ns units, so the seconds fit a `u64`.
    let magnitude = Duration::new(
        u64::try_from(units / 10_000_000).unwrap_or(u64::MAX),
        // Under 10^9.
        (units % 10_000_000) as u32 * 100,
    );
    if since_1970 >= 0 {
        UNIX_EPOCH.checked_add(magnitude)
    } else {
        UNIX_EPOCH.checked_sub(magnitude)
    }
    .unwrap_or(UNIX_EPOCH)
}

fn to_millis(time: SystemTime) -> i64 {
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => i64::try_from(before.duration().as_millis()).map_or(i64::MIN, |ms| -ms),
    }
}

fn from_millis(ms: i64) -> SystemTime {
    let magnitude = Duration::from_millis(ms.unsigned_abs());
    if ms >= 0 {
        UNIX_EPOCH.checked_add(magnitude)
    } else {
        UNIX_EPOCH.checked_sub(magnitude)
    }
    .unwrap_or(UNIX_EPOCH)
}

/// Whether every byte is zero. Checked 64 bytes at a time, which the compiler vectorises, and
/// stopping at the first block that is not: real data stops at once.
fn all_zeros(bytes: &[u8]) -> bool {
    bytes
        .chunks(64)
        .all(|block| block.iter().fold(0, |any, &byte| any | byte) == 0)
}

/// The runs of a file that go into an image: its pages, less those of zeros.
fn kept_runs(entry: &SnapshotEntry) -> impl Iterator<Item = (u64, &[u8])> {
    entry.runs().filter(|(_, run)| !all_zeros(run))
}

/// What goes into the header besides the snapshot itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageMeta {
    /// The disk's size limit.
    pub capacity: u64,
    /// One more than the image this one replaces, 1 for the first.
    pub generation: u64,
    /// When the snapshot was taken.
    pub saved_at: SystemTime,
}

/// Counts and checksums what goes through it.
struct Summing<W> {
    inner: W,
    crc: u32,
    len: u64,
}

impl<W: Write> Write for Summing<W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let written = self.inner.write(buf)?;
        self.crc = crc32c::crc32c_append(self.crc, &buf[..written]);
        self.len += written as u64;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.inner.flush()
    }
}

/// Bytes are gathered into blocks this size before they are written and checksummed.
const BUFFER: usize = 4 << 20;

/// Writes `snapshot` as an image to `out`, which should be unbuffered: the writer keeps its own
/// 4 MiB buffer. `progress` hears how far the file data has got, after each run. Returns the
/// image's length in bytes.
///
/// It reads the snapshot twice, once to count what to write and once to write it: a snapshot does
/// not change, so the two agree.
///
/// # Errors
///
/// What `out` gives, and [`ErrorKind::InvalidData`] for a name longer than 65,535 bytes, which no
/// Windows program can make.
pub fn write_image<W: Write>(
    snapshot: &Snapshot,
    meta: ImageMeta,
    out: W,
    mut progress: impl FnMut(Progress),
) -> io::Result<u64> {
    let entries = snapshot.entries();
    // The runs each file keeps, and their bytes, for the header and the data part's counts.
    let runs: Vec<u32> = entries
        .iter()
        .map(|entry| u32::try_from(kept_runs(entry).count()).unwrap_or(u32::MAX))
        .collect();
    let total: u64 = entries
        .iter()
        .flat_map(kept_runs)
        .map(|(_, run)| run.len() as u64)
        .sum();

    let mut out = io::BufWriter::with_capacity(
        BUFFER,
        Summing {
            inner: out,
            crc: 0,
            len: 0,
        },
    );

    let mut header = [0u8; HEADER_LEN];
    header[0..8].copy_from_slice(MAGIC);
    header[8..12].copy_from_slice(&IMAGE_VERSION.to_le_bytes());
    header[12..16].copy_from_slice(&0u32.to_le_bytes());
    header[16..24].copy_from_slice(&meta.capacity.to_le_bytes());
    header[24..32].copy_from_slice(&meta.generation.to_le_bytes());
    header[32..40].copy_from_slice(&to_millis(meta.saved_at).to_le_bytes());
    header[40..48].copy_from_slice(&(entries.len() as u64).to_le_bytes());
    header[48..56].copy_from_slice(&total.to_le_bytes());
    let header_crc = crc32c::crc32c(&header[..60]);
    header[60..64].copy_from_slice(&header_crc.to_le_bytes());
    out.write_all(&header)?;

    for (id, entry) in entries.iter().enumerate() {
        let attr = entry.attr();
        let name = entry.name().as_bytes();
        let name_len = u16::try_from(name.len()).map_err(|_| {
            io::Error::new(ErrorKind::InvalidData, "a name longer than 65,535 bytes")
        })?;
        let mut fixed = [0u8; ENTRY_LEN];
        fixed[0..8].copy_from_slice(&(id as u64).to_le_bytes());
        fixed[8..16].copy_from_slice(&(entry.parent() as u64).to_le_bytes());
        fixed[16] = if attr.is_dir() { KIND_DIR } else { KIND_FILE };
        fixed[17..21].copy_from_slice(&attr.perm.unwrap_or(0).to_le_bytes());
        let now = meta.saved_at;
        fixed[21..29].copy_from_slice(&to_file_time(attr.mtime.unwrap_or(now)).to_le_bytes());
        fixed[29..37].copy_from_slice(&to_file_time(attr.atime.unwrap_or(now)).to_le_bytes());
        let size = if attr.is_dir() { 0 } else { attr.size };
        fixed[37..45].copy_from_slice(&size.to_le_bytes());
        fixed[45..47].copy_from_slice(&name_len.to_le_bytes());
        out.write_all(&fixed)?;
        out.write_all(name)?;
    }

    let mut done = 0;
    progress(Progress { done, total });
    for (id, (entry, &count)) in entries.iter().zip(&runs).enumerate() {
        if count == 0 {
            continue;
        }
        out.write_all(&(id as u64).to_le_bytes())?;
        out.write_all(&count.to_le_bytes())?;
        for (offset, run) in kept_runs(entry) {
            out.write_all(&offset.to_le_bytes())?;
            // A run is at most a page.
            out.write_all(&(run.len() as u32).to_le_bytes())?;
            out.write_all(run)?;
            done += run.len() as u64;
            progress(Progress { done, total });
        }
    }

    let mut summing = out.into_inner().map_err(io::IntoInnerError::into_error)?;
    let mut trailer = [0u8; TRAILER_LEN];
    trailer[0..8].copy_from_slice(END_MAGIC);
    let length = summing.len + TRAILER_LEN as u64;
    trailer[8..16].copy_from_slice(&length.to_le_bytes());
    trailer[16..20].copy_from_slice(&summing.crc.to_le_bytes());
    summing.inner.write_all(&trailer)?;
    summing.inner.flush()?;
    Ok(length)
}

/// Loads with at least this much data get [`Fresh`] pages from helpers.
const HELP_FROM: u64 = 64 << 20;
/// How many helpers make pages, and how many pages each may be ahead.
const HELPERS: usize = 2;
const AHEAD: usize = 128;

/// New pages for a load. A page new to the process costs its page faults, which on Windows made
/// four fifths of a 4 GiB load (2.2 s of 3.7 s, M5-07); for a big load, helper threads make and
/// touch full pages ahead, so the faults are paid while the reader reads and checks.
struct Fresh {
    made: Option<mpsc::Receiver<Page>>,
}

impl Fresh {
    /// Helpers for `total` bytes of data, which stop when they have made that many pages or this
    /// goes; none for a small load.
    fn start<'scope>(scope: &'scope thread::Scope<'scope, '_>, total: u64) -> Self {
        if total < HELP_FROM {
            return Self { made: None };
        }
        let (send, made) = mpsc::sync_channel(AHEAD * HELPERS);
        let left = Arc::new(AtomicU64::new(total / PAGE_SIZE));
        for _ in 0..HELPERS {
            let (send, left) = (send.clone(), Arc::clone(&left));
            scope.spawn(move || {
                while left
                    .try_update(Ordering::Relaxed, Ordering::Relaxed, |n| n.checked_sub(1))
                    .is_ok()
                {
                    // With no memory, the reader finds that out for itself.
                    let Ok(page) = page_of(&ZEROS) else {
                        break;
                    };
                    if send.send(page).is_err() {
                        break;
                    }
                }
            });
        }
        Self { made: Some(made) }
    }

    /// A page of `len` zeros with no other owner: a made one when it is a full page.
    fn page(&self, len: usize) -> io::Result<Page> {
        if len == PAGE_SIZE as usize
            && let Some(page) = self.made.as_ref().and_then(|made| made.recv().ok())
        {
            return Ok(page);
        }
        Ok(page_of(&ZEROS[..len])?)
    }
}

/// What new pages are copied from: a `memcpy`, fast in every build, where filling with zeros
/// byte by byte is not in a debug one.
static ZEROS: [u8; PAGE_SIZE as usize] = [0; PAGE_SIZE as usize];

/// Checksums what is read through it.
struct Checking<R> {
    inner: R,
    crc: u32,
    /// The bytes read.
    len: u64,
}

impl<R: Read> Checking<R> {
    fn bytes<const N: usize>(&mut self) -> Result<[u8; N], ImageError> {
        let mut bytes = [0u8; N];
        self.fill(&mut bytes)?;
        Ok(bytes)
    }

    fn fill(&mut self, out: &mut [u8]) -> Result<(), ImageError> {
        self.inner.read_exact(out).map_err(read_failed)?;
        self.crc = crc32c::crc32c_append(self.crc, out);
        self.len += out.len() as u64;
        Ok(())
    }

    fn u64(&mut self) -> Result<u64, ImageError> {
        Ok(u64::from_le_bytes(self.bytes()?))
    }

    fn u32(&mut self) -> Result<u32, ImageError> {
        Ok(u32::from_le_bytes(self.bytes()?))
    }
}

fn le_u32(bytes: &[u8]) -> u32 {
    let mut out = [0; 4];
    out.copy_from_slice(&bytes[..4]);
    u32::from_le_bytes(out)
}

fn le_u64(bytes: &[u8]) -> u64 {
    let mut out = [0; 8];
    out.copy_from_slice(&bytes[..8]);
    u64::from_le_bytes(out)
}

/// Reads and checks the header.
fn read_header<R: Read>(input: &mut Checking<R>) -> Result<ImageHeader, ImageError> {
    let mut header = [0u8; HEADER_LEN];
    match input.inner.read_exact(&mut header) {
        Ok(()) => {}
        // Shorter than a header: not an image at all.
        Err(error) if error.kind() == ErrorKind::UnexpectedEof => {
            return Err(damaged("it is not a DriveMount image"));
        }
        Err(error) => return Err(ImageError::Io(error)),
    }
    input.crc = crc32c::crc32c(&header);
    input.len = HEADER_LEN as u64;
    if &header[0..8] != MAGIC {
        return Err(damaged("it is not a DriveMount image"));
    }
    if crc32c::crc32c(&header[..60]) != le_u32(&header[60..]) {
        return Err(damaged("its header fails its check"));
    }
    let version = le_u32(&header[8..]);
    let flags = le_u32(&header[12..]);
    if version > IMAGE_VERSION || flags != 0 {
        return Err(ImageError::Newer { version, flags });
    }
    if version == 0 {
        return Err(damaged("its version is 0"));
    }
    let mut saved_at = [0; 8];
    saved_at.copy_from_slice(&header[32..40]);
    Ok(ImageHeader {
        version,
        capacity: le_u64(&header[16..]),
        generation: le_u64(&header[24..]),
        saved_at: from_millis(i64::from_le_bytes(saved_at)),
        entries: le_u64(&header[40..]),
        data_bytes: le_u64(&header[48..]),
    })
}

/// One entry of the tree, as read.
struct TreeEntry {
    parent: usize,
    name: Arc<str>,
    attr: Attr,
}

/// Reads and checks the tree: ids in order, each parent an earlier directory, the root first and
/// unnamed, every other name a valid one.
fn read_tree<R: Read>(
    input: &mut Checking<R>,
    header: &ImageHeader,
) -> Result<Vec<TreeEntry>, ImageError> {
    if header.entries == 0 {
        return Err(damaged("it has no root"));
    }
    let mut tree: Vec<TreeEntry> = Vec::new();
    let mut name = Vec::new();
    for id in 0..header.entries {
        let fixed: [u8; ENTRY_LEN] = input.bytes()?;
        if le_u64(&fixed[0..]) != id {
            return Err(damaged(format!(
                "entry {id} has id {}",
                le_u64(&fixed[0..])
            )));
        }
        let parent = le_u64(&fixed[8..]);
        let kind = match fixed[16] {
            KIND_DIR => FileKind::Dir,
            KIND_FILE => FileKind::File,
            other => return Err(damaged(format!("entry {id} is of kind {other}"))),
        };
        let mut times = [0; 8];
        times.copy_from_slice(&fixed[21..29]);
        let mtime = from_file_time(i64::from_le_bytes(times));
        times.copy_from_slice(&fixed[29..37]);
        let atime = from_file_time(i64::from_le_bytes(times));
        let size = le_u64(&fixed[37..]);
        let name_len = usize::from(u16::from_le_bytes([fixed[45], fixed[46]]));
        name.resize(name_len, 0);
        input.fill(&mut name)?;
        let name = std::str::from_utf8(&name)
            .map_err(|_| damaged(format!("entry {id}'s name is not UTF-8")))?;

        if id == 0 {
            if parent != 0 || kind != FileKind::Dir || !name.is_empty() {
                return Err(damaged("its first entry is not the root"));
            }
        } else {
            let parent_is_dir = usize::try_from(parent)
                .ok()
                .filter(|_| parent < id)
                .and_then(|parent| tree.get(parent))
                .is_some_and(|parent| parent.attr.is_dir());
            if !parent_is_dir {
                return Err(damaged(format!(
                    "entry {id}'s parent {parent} is not a folder before it"
                )));
            }
            if name.is_empty() || name.contains(['/', '\0']) || name == "." || name == ".." {
                return Err(damaged(format!("entry {id} has the name {name:?}")));
            }
            if kind == FileKind::Dir && size != 0 {
                return Err(damaged(format!("folder {id} has a size")));
            }
        }
        tree.push(TreeEntry {
            // Checked above: an earlier index.
            parent: usize::try_from(parent).unwrap_or(0),
            name: Arc::from(name),
            attr: Attr {
                kind,
                size,
                perm: Some(le_u32(&fixed[17..])),
                mtime: Some(mtime),
                atime: Some(atime),
            },
        });
    }
    Ok(tree)
}

/// What the tree and `data_bytes` take once loaded, counted as [`RamFs::used`] counts.
fn used(tree: &[TreeEntry], data_bytes: u64) -> u64 {
    tree.iter()
        .skip(1)
        .map(|entry| entry_cost(&entry.name))
        .fold(data_bytes, u64::saturating_add)
}

/// Reads an image's header and tree, which say what it holds, without its data. Only the header's
/// CRC is checked: the rest needs the whole file, which [`read_image`] reads.
///
/// # Errors
///
/// [`ImageError::Damaged`] for a header that fails its check or a tree that does not hold together,
/// [`ImageError::Newer`] for a newer image, and [`ImageError::Io`].
pub fn read_image_info<R: Read>(input: R) -> Result<ImageInfo, ImageError> {
    let mut input = Checking {
        inner: input,
        crc: 0,
        len: 0,
    };
    let header = read_header(&mut input)?;
    let tree = read_tree(&mut input, &header)?;
    Ok(ImageInfo {
        header,
        used: used(&tree, header.data_bytes),
    })
}

/// Reads an image into a file system of `capacity` bytes, checking all of it. `input` should be
/// buffered, as small fields are read one by one. `progress` hears how far the file data has got
/// after each run, and stops the reading by breaking.
///
/// # Errors
///
/// [`ImageError::Damaged`] for any check that fails, including an image cut short or with bytes
/// after its trailer; [`ImageError::Newer`]; [`ImageError::TooBig`] when it holds more than
/// `capacity`, found from the tree before the data is read; [`ImageError::Cancelled`]; and
/// [`ImageError::Io`].
pub fn read_image<R: Read>(
    input: R,
    capacity: u64,
    mut progress: impl FnMut(Progress) -> ControlFlow<()>,
) -> Result<Loaded, ImageError> {
    let mut input = Checking {
        inner: input,
        crc: 0,
        len: 0,
    };
    let header = read_header(&mut input)?;
    let tree = read_tree(&mut input, &header)?;
    let needs = used(&tree, header.data_bytes);
    if needs > capacity {
        return Err(ImageError::TooBig { needs, capacity });
    }

    let mut pages: Vec<Option<Pages>> = tree
        .iter()
        .map(|entry| (!entry.attr.is_dir()).then(Pages::default))
        .collect();
    let total = header.data_bytes;
    let mut done = 0u64;
    let mut next_file = 0u64;
    if progress(Progress { done, total }).is_break() {
        return Err(ImageError::Cancelled);
    }
    thread::scope(|scope| {
        let fresh = Fresh::start(scope, total);
        while done < total {
            let id = input.u64()?;
            if id < next_file {
                return Err(damaged(format!("file {id}'s data is out of order")));
            }
            next_file = id + 1;
            let entry = usize::try_from(id).ok().and_then(|id| tree.get(id));
            let (Some(entry), Some(Some(file))) = (
                entry,
                usize::try_from(id).ok().and_then(|id| pages.get_mut(id)),
            ) else {
                return Err(damaged(format!("data for {id}, which is not a file")));
            };
            let runs = input.u32()?;
            let mut next_page = 0u64;
            for _ in 0..runs {
                let offset = input.u64()?;
                let len = u64::from(input.u32()?);
                let index = offset / PAGE_SIZE;
                let fits = offset % PAGE_SIZE == 0
                    && (1..=PAGE_SIZE).contains(&len)
                    && index >= next_page
                    && offset + len <= entry.attr.size
                    && done + len <= total;
                if !fits {
                    return Err(damaged(format!(
                        "file {id} has a run of {len} bytes at {offset}"
                    )));
                }
                next_page = index + 1;
                // At most a page, read where it stays: one copy.
                let mut page = fresh.page(len as usize).map_err(ImageError::Io)?;
                let Some(bytes) = Arc::get_mut(&mut page) else {
                    unreachable!("a page just made has no other owner");
                };
                input.fill(bytes)?;
                file.push(index, page);
                done += len;
                if progress(Progress { done, total }).is_break() {
                    return Err(ImageError::Cancelled);
                }
            }
        }
        Ok(())
    })?;

    let (crc, length) = (input.crc, input.len + TRAILER_LEN as u64);
    let mut trailer = [0u8; TRAILER_LEN];
    input.inner.read_exact(&mut trailer).map_err(read_failed)?;
    if &trailer[0..8] != END_MAGIC {
        return Err(damaged("its trailer is missing"));
    }
    if le_u64(&trailer[8..]) != length {
        return Err(damaged(format!(
            "its trailer gives a length of {}, not {length}",
            le_u64(&trailer[8..])
        )));
    }
    if le_u32(&trailer[16..]) != crc {
        return Err(damaged("it fails its check"));
    }
    let mut extra = [0u8; 1];
    match input.inner.read(&mut extra) {
        Ok(0) => {}
        Ok(_) => return Err(damaged("there is more after its end")),
        Err(error) => return Err(ImageError::Io(error)),
    }

    let entries = tree
        .into_iter()
        .zip(pages)
        .map(|(entry, pages)| SnapshotEntry::new(entry.parent, entry.name, entry.attr, pages))
        .collect();
    let fs = RamFs::from_snapshot(&Snapshot::new(0, entries, Duration::ZERO), capacity).map_err(
        |error| match error {
            FsError::NoSpace => ImageError::TooBig { needs, capacity },
            FsError::Exists => damaged("a folder holds two entries of one name"),
            other => damaged(other.to_string()),
        },
    )?;
    Ok(Loaded { fs, header })
}
