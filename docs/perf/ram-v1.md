# Performance, RAM disks v1 (M5-09)

| | |
|---|---|
| Asked for | [SPECIFICATION.md](../SPECIFICATION.md) §10 (M5): a RAM drive against an NVMe folder for sequential 1 MiB, random 4 KiB and creating 100,000 small files; image save and load times for 1, 4 and 8 GiB. Plan risk: what Defender's scanning costs |
| Machine | Windows 10 Home 22H2 (10.0.19045), Ryzen 9 5900X (12 cores, 24 threads), 64 GiB. C: Samsung 990 PRO 2 TB (NVMe). WinFsp 2.2.26286. Microsoft Defender on, real-time protection on. Unelevated |
| Code | `apps/drivemount/tests/perf_ram.rs` (the drive), `crates/drivemount-ram/examples/image.rs` (images), release builds |
| Date | 2026-12-20 |
| Result | **Reads are as fast as the NVMe folder's, or faster; writes and random reads are slower; small files as fast, and faster on 8 threads as a network drive; writes each flushed to the disk are 10 to 18 times faster.** Images save at the disk's rate, 8 GiB in 5 s. Defender costs about one CPU-second over 13 GiB of images and does not slow saving. |

A RAM disk is not a faster disk on every row, as spike M5-01 found: NTFS on C: works in Windows' file cache, which is RAM as well, and only a flush waits for the disk. Where programs flush often, the RAM disk wins clearly (§1, *Flushed writes*). Its other advantage is that nothing is ever written to an SSD and that what it holds goes away with it.

## 1. The drive against an NVMe folder

`cargo test --release -p drivemount --test perf_ram -- --ignored --nocapture --test-threads=1`. The RAM disk is mounted as the app mounts it (the manager and the real factory, mode *None*, 6.5 GiB), once as a local disk (the default, OD-7) and once with *Show as network drive*, and served by the test's own process. The folder is a new one in `%TEMP%` on C:. Each figure is one run.

- **Sequential:** a 4 GiB file in 1 MiB writes, flushed, then read in 1 MiB reads; then 8 threads, each with a 512 MiB file of its own.
- **Random:** 200,000 reads, then writes, of 4 KiB at random aligned offsets in a 512 MiB file; then 8 threads, 25,000 each in a 512 MiB file of their own. The files are written and closed first.
- **Small files:** 100,000 files of 1 KiB created with `fs::write` in one folder by one thread, listed, deleted; then 8 threads with 12,500 each in 8 folders, created and deleted.

| | RAM disk, local disk | RAM disk, network drive | NVMe folder (C:) |
|---|---|---|---|
| Seq write 1 MiB, 1 thread | 582 MiB/s | 574 MiB/s | 1,525 MiB/s |
| Seq read 1 MiB, 1 thread | 4,864 MiB/s | 4,601 MiB/s | 4,260 MiB/s |
| Seq write 1 MiB, 8 threads, own files | 1,047 MiB/s | 752 MiB/s | 3,898 MiB/s |
| Seq read 1 MiB, 8 threads, own files | 12,192 MiB/s | 11,878 MiB/s | 11,571 MiB/s |
| Rand read 4 KiB, 1 thread | 32,159 IOPS | 30,671 IOPS | 118,797 IOPS |
| Rand write 4 KiB, 1 thread | 101,807 IOPS | 93,061 IOPS | 108,472 IOPS |
| Rand read 4 KiB, 8 threads, own files | 98,669 IOPS | 101,015 IOPS | 561,844 IOPS |
| Rand write 4 KiB, 8 threads, own files | 330,775 IOPS | 503,046 IOPS | 533,468 IOPS |
| **Create 100,000 1 KiB files, 1 thread, one folder** | **660 files/s** (151 s) | **1,523 files/s** (66 s) | **1,524 files/s** (66 s) |
| List them | 296,378 files/s | 232,020 files/s | 1,077,173 files/s |
| Delete them | 3,697 files/s | 3,525 files/s | 3,866 files/s |
| Create 1 KiB files, 8 threads, 8 folders | 5,185 files/s | 8,245 files/s | 4,192 files/s |
| Delete them, 8 threads | 30,468 files/s | 14,586 files/s | 6,554 files/s |

What the rows say:

- **Reads that stay in Windows' cache match NTFS** (sequential reads, 4.6–4.9 GiB/s on one thread, about 12 GiB/s on 8): WinFsp's kernel cache keeps the file while it is open (`FileInfoTimeout` infinite, spec §5.11).
- **Writes are 2.6 to 3.7 times slower than NTFS's.** NTFS finishes a write in the cache and its flush at 1.5 GiB/s to the SSD; the RAM disk's cache writes back through user mode, where every page is new memory to the process (M5-07 measured those page faults at 2.2 s per 4 GiB). Spike M5-01 had 1,268 MiB/s with the kernel cache on, over `MemFs` without `FlushAndPurgeOnCleanup`. M5-09's own change to writes, the room check on a file's growth (§4), is not the cause: with it switched off the same run gave 666 and 1,016 MiB/s against 582 and 1,047. Not looked into further here; a candidate for 0.4.x.
- **Random reads are 3.7 (one thread) to 5.7 (8 threads) times slower than NTFS's.** The files were written and closed before, and a RAM disk lets go of a closed file's cache (`FlushAndPurgeOnCleanup`, M5-05: without it closed files stayed open in the kernel and Windows grew unstable), so every read goes to the drive. Spike M5-01 measured 13,021 IOPS with no kernel cache and 82,788 with it; 32,159 is in between. Random writes are within 10% of NTFS on one thread.
- **Small files: as a local disk, half the rate of a network drive**, as spike M5-01 found (663 against 2,123 files/s), most likely Defender scanning each written file on close on local volumes. As a network drive the RAM disk creates files as fast as NTFS on one thread and twice as fast on 8, and deletes up to 4.6 times faster. The rate holds across all 100,000 in one folder (M5-05's `a_hundred_thousand_small_files_go_into_one_folder_at_a_steady_rate`; M5-01's drive never finished).
- **Listing** is 3.6 to 4.6 times slower than NTFS, at 230,000–300,000 entries a second: 100,000 files list in 0.34–0.43 s.

### Flushed writes

Added on 2026-12-21, run on its own with the other measures made small (`PERF_SEQ_MIB=64 PERF_RANDOM_OPS=2000 PERF_SMALL_FILES=800`, so only these rows count), same machine and command. This is what databases, git and package managers do: each write waits for `FlushFileBuffers`, and on NTFS that waits for the SSD.

- **Append + flush:** 20,000 appends of 4 KiB to a new file, each followed by `FlushFileBuffers` (`sync_data`); then 8 threads, 2,500 each in a file of their own.
- **Create + flush:** 10,000 files of 1 KiB in one folder, each flushed (`sync_all`) before it is closed.

| | RAM disk, local disk | RAM disk, network drive | NVMe folder (C:) |
|---|---|---|---|
| **Append 4 KiB + flush, 1 thread** | **6,745 flushes/s** | **5,957 flushes/s** | **614 flushes/s** |
| Append 4 KiB + flush, 8 threads, own files | 27,656 flushes/s | 25,215 flushes/s | 1,539 flushes/s |
| Create 1 KiB file + flush, 1 thread | 705 files/s | 1,495 files/s | 445 files/s |

- **This is where a RAM disk is faster: 10 to 11 times on one thread, 16 to 18 times on 8.** A flush on C: waits about 1.6 ms for the SSD; on the RAM disk it is two trips to user mode (the write back, then the flush), about 150 µs.
- **Creating flushed files** is 1.6 (local disk) to 3.4 (network drive) times faster than NTFS. The local disk's rate is held down as in the unflushed run above, most likely by Defender.

## 2. Images (mode 2)

`cargo run --release -p drivemount-ram --example image -- <folder> 1 4 8`, the image folder in `%LOCALAPPDATA%\Temp` on C:. Data that is not zeros, in 256 MiB files. A save is timed from the snapshot to the replace, `FlushFileBuffers` included; the load reads a file Windows has just written, so mostly from its cache.

| Size | Save | Load | Reading the file alone |
|---|---|---|---|
| 1 GiB | 0.88 s (1,163 MiB/s) | 0.41 s | 0.23 s |
| 4 GiB | 3.13 s (1,310 MiB/s) | 1.81 s | 0.96 s |
| 8 GiB | 4.97 s (1,648 MiB/s) | 4.24 s | 1.73 s |

The same as M5-07's run (0.80, 2.78 and 5.01 s to save; 0.47, 1.74 and 4.35 s to load). A cold load adds what the disk takes to read the file (M5-01: 8 GiB in about 3.4 s). The tree lock is held for 200–300 ns here (33 entries); with 100,101 entries M5-07 measured 7.6 µs median.

## 3. Defender

DriveMount cannot exclude its image folder (that needs administrator rights), so the cost was measured as it is: MsMpEng's CPU, from the `Process` performance counter (readable unelevated; on this Polish Windows `\Proces(MsMpEng)\Czas procesora (%)`), sampled once a second for 10 s before and through the whole of the images run above.

| | MsMpEng, mean | Max | CPU time |
|---|---|---|---|
| Before, nothing running | 11.8% of one CPU | – | – |
| During the run (31 s: 13 GiB saved, then loaded) | 15.8% of one CPU | 110% | 4.9 CPU-seconds, about 1.2 more than idle |

- **Defender adds about one CPU-second over 13 GiB of images**, and the save times match M5-07's, so it does not slow saving at these sizes. Its busiest second (110%) came during the run; which file it was scanning the counter does not say.
- On the drive itself it is what slows creating small files on a local disk (§1). The user guide (M5-10) should say both, and how to exclude the image folder or use *Show as network drive* for many small files.

## 4. What M5-09 changed on the way

Two faults the tests found, fixed before these runs:

- **Explorer's free space on a RAM disk never changed after the mount.** The `winfsp` crate leaves the volume parameters' `Version` at 0, so WinFsp read only the first version's fields and kept volume information as long as file details: for ever, on a RAM disk. Every drive now sets `Version`, `VolumeInfoTimeoutValid` and a 1 s `VolumeInfoTimeout` (`crates/drivemount-winfsp/src/volume.rs`). This reached the app's *Used* line too.
- **A write past a full RAM disk was taken into Windows' cache**, and failed only when written back, as a "Delayed Write Failed". A RAM disk now refuses a file's growth that does not fit (`Adapter::check_room`), so the write fails when the program makes it.

## 5. Not measured

- A RAM disk on a slower machine or a SATA image folder: M5-01 has SATA save times (about 390 MiB/s).
- Mode 3 (continuous): `docs/perf/ram-continuous.md`, M6-08.
- None of this runs on CI: `perf_ram.rs` is `#[ignore]`d and no CI step names it; the image example is not run there either.
