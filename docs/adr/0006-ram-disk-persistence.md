# ADR-0006: RAM disk persistence: three modes, one image file, a log for continuous mode

| | |
|---|---|
| Status | **Accepted** by the owner on 2026-12-12 (M5-02, H-14). M6-01 adds the log's record format, commit, checkpoint and recovery rules as an addendum, approved at H-17 |
| Date | 2026-12-12 |
| Decided by | Owner: the modes, their names and what each may lose (IMPLEMENTATION_PLAN §8a.2, OD-6 to OD-12). AI agent: the image format, and why continuous mode adds a log (plan task M5-02) |
| Applies to | `drivemount-ram` (`RamFs`, the image writer and reader), the RAM branch of the backend factory, the mount manager's save triggers; spec §3.11 (FR-RAM), §5.11, §6.5 |

## Context

A RAM disk keeps its files in DriveMount's memory (spec §5.11). Some users want it empty at every start (a scratch disk, build output, a browser cache). Others want its speed and their files back after a restart. Keeping files means writing them to a real disk, and the question is when and how:

- Writing everything costs the disk's write rate: spike M5-01 saved 8 GiB in about 4 s on an NVMe disk and at about 390 MiB/s on a SATA SSD. That does not fit the 4 s that sign-out gives (spec §5.3) for large disks on slow ones.
- Writing every change as it happens makes the RAM disk as slow as the disk under it, which defeats it.
- Whatever is written must survive a crash or a power cut half-way through: a torn save must never cost the previous one.

## Decision

### Three modes, chosen per disk

| Mode | In the UI | What is written | Lost on a crash or power cut | When |
|---|---|---|---|---|
| 1 | **None** | Nothing | Everything | M5 (0.4.0) |
| 2 | **Save on unmount**, optionally **and every N minutes** (5–1440) | A full image: at unmount, *Unmount all*, Quit, sign-out and shutdown, *Save now*, and on the timer if anything changed | Every change since the last save | M5 (0.4.0) |
| 3b | **Continuous** | Every change, appended to a log within a set delay (1 s by default), with a full image now and then as a checkpoint | At most the last delay's worth | M6 (a later 0.4.x) |

The mode is a property of the profile, changed only while the disk is unmounted (spec FR-RAM-11). Creating a disk in mode 1, or in mode 2 without the timer, asks the user to acknowledge what it can lose (OD-9).

### One image file per disk

`<image folder>\<id>.dmram`, where `<id>` is the profile's UUID (spec §6.5). One file rather than a folder of files, because one file can be replaced atomically: the new image is written beside it as `<id>.dmram.tmp`, flushed with `FlushFileBuffers`, then moved over the old one with `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)`. Until that call returns, the previous image is the one on disk, whole. M5-01 timed the replace at 1–2 ms.

**Layout, version 1.** Little-endian throughout.

| Part | Content |
|---|---|
| Header, 64 bytes | magic `DMRAMIMG` (8 bytes); format version `u32` = 1; flags `u32` = 0; the disk's size limit in bytes `u64`; generation `u64`, one more than the image it replaces (1 for the first); saved at `i64`, milliseconds since 1970 UTC; number of entries `u64`; bytes of file data that follow `u64`; reserved, zero, 4 bytes; CRC32C of the 60 bytes before it `u32` |
| Tree | Every directory and file, a parent before its children, the root first and with no name. Per entry: id `u64` (the root is 0; ids are numbered in this order, from 0), parent id `u64`, kind `u8` (1 directory, 2 file), permission bits `u32` (only the owner-write bit means anything, spec §5.6), modification and access times as `i64` 100 ns units since 1601 UTC (Windows' own, so no rounding), logical size `u64` (0 for a directory), name length `u16`, then the name in UTF-8. Names are stored exactly, case included |
| Data | For each file with data, in tree order: its id `u64`, number of runs `u32`, then per run: offset `u64`, length `u32`, and the bytes. A run is at most 64 KiB, one `RamFs` page. **A page that is all zeros is left out**, and so is anything past a file's last run up to its logical size, which reads back as zeros |
| Trailer, 24 bytes | magic `DMRAMEND`; total length of the file `u64`; CRC32C of everything before it `u32`; reserved, zero, 4 bytes |

- **Taking it:** `RamFs` pages are `Arc<[u8]>`, changed by copy-on-write (spec §5.11). A snapshot holds the file system's lock only to copy the list of its node chunks, each an `Arc` of 256 nodes that a change copies before changing it, so the lock is held for microseconds (M5-07: 8 µs with 100,000 entries). The tree's order and the page pointers are then gathered outside the lock. The writes that follow copy a page, or a chunk, before changing it, so the snapshot stays as it was. The file is written from the snapshot on a blocking thread, outside the lock, through a 4 MiB buffer, with the CRC computed as it goes.
- **Reading it:** at mount, in the background, before the drive appears. The header is checked first, so a file that is not an image, or is from a newer DriveMount, is refused at once; then everything is read, and the trailer's length and CRC decide. Any mismatch refuses the mount with E-RAM-IMAGE and leaves the file as it is (OD-12). *Mount empty*, offered with the error, renames it `<id>.dmram.bad` (replacing an older `.bad`) and mounts an empty disk. An image larger than the profile's size refuses the mount with E-RAM-FULL.
- **Versions:** a reader accepts its own version and older ones. A newer version is refused as above, so an older DriveMount never half-reads a newer image; *Mount empty* still keeps the file, as `.bad`.
- **Not in it:** open files, handles and locks (an image is taken of closed and open files alike, as they are at that moment), Windows' hidden and system attributes (not stored, spec §5.6), security descriptors (fixed, spec §5.8), and anything about the drive letter or the mode, which are the profile's.

### Continuous mode adds a log beside the image

Mode 3b keeps the image of mode 2 as a **checkpoint** and writes every change since it to `<id>.dmlog`: records each with a sequence number and a CRC32C, ending in a commit record. A background task commits every delay (1 s by default, OD-11), writing the pages changed since the last commit as they are then, with the metadata changes (create, rename, remove, size, times), then `FlushFileBuffers`. When the log grows past twice the live data, or 1 GiB, a new image is written as above and the log starts again; the old log goes only once the new image is on disk. At mount the image is loaded and the log replayed up to its last complete commit. Unsaved data is limited (256 MiB by default, OD-11): at the limit, writes wait for a commit. The record format and the exact rules are M6-01's addendum.

## Why a log, rather than rewriting the image

- **Cost in proportion to the change, not to the disk.** Rewriting an 8 GiB image every second is impossible at any disk's speed, and would wear an SSD out for a 4 KiB change. A log writes what changed, and a page written a thousand times within a delay once.
- **Atomic without a second copy.** Updating the image in place cannot be atomic: a power cut in the middle leaves the only copy torn. A log is only appended to. A commit is whole when its commit record and CRC are, and a torn tail is dropped at recovery, leaving the state of the last complete commit.
- **The image code serves both.** A checkpoint is exactly a mode 2 save, written and replaced the same way, so mode 3b adds a log writer and a replay, not a second format for the files themselves.
- **Shutdown is quick.** Only the last delay's worth is left to write, which fits FR-APP-05's 5 s; mode 2 has to hold shutdown up instead (OD-9).

## What this gives up

- **Mode 2 can lose everything since its last save**, and a large disk can hold shutdown up for as long as its save takes. The creation warning says so, the timer narrows the window, and the user guide points users with large disks to mode 3b.
- **An image is as large as the data**, less zero pages: no compression, as saving is bound by the disk's write rate on NVMe and compression would cost CPU for data that is often already compressed (archives, media, build output).
- **A CRC32C finds damage, not tampering.** Anyone who can write the image folder can write the user's other files too; that is outside the threat model (spec §8). The images are not encrypted either, which the user guide says.
- **The previous image is kept only until the next save succeeds.** There is no history of images; a user who wants one copies the file.
- **Mode 3b writes twice what it changes, over time:** once to the log and once in the next checkpoint.

## Alternatives considered

- **A mirror folder on NTFS, one file per file.** Easy to inspect, but nothing makes a change of many files atomic, renames would have to be replayed in order, names the RAM disk allows NTFS does not (two names differing only by case, private-use characters from §5.6), and Defender scans every small file (M5-01: about 3× slower for small files on a local volume).
- **Backing the disk with a memory-mapped file.** Windows would write pages back on its own schedule, in no order, so a crash leaves a file no one can check. The disk would also be a cached file rather than memory, paged out like one.
- **An embedded database (SQLite or similar).** It brings its own log and atomicity, but also a C dependency, its own page cache beside the RAM disk's memory, and overhead for large files stored as blobs. The image plus log is a few hundred lines and does only what this needs.
- **Compressing the image (zstd).** See above; it can come later as a flag in the header if images on slow disks need it.
