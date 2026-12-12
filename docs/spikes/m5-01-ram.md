# Spike M5-01: RAM disk as a local disk, speed, paging and saving

| | |
|---|---|
| Risk | Whether an unelevated process can show a RAM disk as a local disk (OD-7) and whether its memory can be kept out of the page file (OD-10); how fast `MemFs` is behind WinFsp, with one lock or per-file locks; how long a mode 2 image takes to save |
| Code | `spikes/m5-01-ram/` (throw-away). `src/main.rs`: `mount`, `bench`, `lock-test`, `hold`, `pressure`, `save`, `final-path`. `src/shardfs.rs`: `MemFs` with per-file locks (passes `contract::run_all`). `winfsp-disk/`: a copy of `crates/drivemount-winfsp` at d0ebc05 whose volume prefix is optional, plus two environment switches for the spike (`SPIKE_MOUNT_POINT`, `SPIKE_FILE_INFO_TIMEOUT`). `checks.ps1`: the local-disk checks. `bench.sh`: mounts Q: in one process and benchmarks it from another |
| Machine | Windows 10 Home 22H2 (10.0.19045), Polish UI, Ryzen 9 5900X (12 cores / 24 threads), 64 GiB RAM, 20 GiB page file on C:. C: Samsung 990 PRO 2 TB (NVMe), D: Samsung 870 EVO 4 TB (SATA). Microsoft Defender running. WinFsp 2.1, Rust 1.99.1, `winfsp` 0.13.2. Every run unelevated |
| Date | 2026-12-12 |
| Result | **Local disk: works unelevated, but behaves differently from the network drives, so OD-7 goes back to the owner (§2, §7).** **Locking: no difference; keep one lock (§3).** **The drive stack, not `MemFs`, sets the speed: name lookups through `CachedFs` go quadratic past 20,000 names, and without WinFsp's kernel cache the RAM disk is slower than the NVMe disk (§3).** **Paging: under heavy memory pressure Windows kept an idle 16 GiB RAM disk fully resident without locking; `VirtualLock` also works unelevated. Recommendation: do not lock (§4).** **Saving: 8 GiB in ~4 s on NVMe, ~390 MiB/s on SATA (§5).** |

## 1. What was tried

- **The drive** is the real adapter (`Volume`: `CachedFs<DeadlineFs<SessionFs>>`, 8 dispatcher threads, operation timeout 30 s) over `MemFs` with `max_read`/`max_write` of 64 MiB, mounted with no volume prefix: WinFsp then makes the letter with `DefineDosDevice`, as for spike M0-1's disk mode. Label "RAM spike", file system name `DM-RAM`.
- **Benchmarks** run through Win32 calls (`std::fs`) from a second process. Sequential: 4 GiB in 1 MiB calls, one file on one thread and 8 files of 512 MiB on 8 threads. Random: 200,000 4 KiB reads, then writes, at random aligned offsets: one thread; 8 threads, each on its own file; 8 threads on one file. Small files: 1 KiB each, created with `fs::write`, listed, deleted, by 1 thread in one folder and by 8 threads in 8 folders. "Create phases" times `CreateFile`, `WriteFile` and `CloseHandle` of 1,000 new files separately.
- Reference: the same benchmark on C: (NTFS on the NVMe disk, Windows' file cache on).

## 2. Local disk (OD-7)

`checks.ps1`, unelevated (`IsInRole(Administrator) = False`):

| Check | Result |
|---|---|
| Mount R: without a prefix | **OK**, 9–15 ms |
| `DriveInfo` | `Fixed`, format `DM-RAM`, label "RAM spike" |
| WMI `Win32_LogicalDisk` | `DriveType` 3 (local disk), no `ProviderName` |
| Explorer's "This PC" (`Shell.Application`) | **"RAM spike (R:)"**, type "Dysk lokalny" (Local Disk). The volume label is used directly, so no `_LabelFromReg` (FR-MNT-05) is needed |
| `net use` | Does not list it |
| Delete with `FOF_ALLOWUNDO` (Explorer's Delete) | **Deleted for good: no Recycle Bin**, no `$RECYCLE.BIN` on the drive. Same as the network drives (M0-1 H-04 #5) |
| `cargo build --release --offline` with `TEMP`, `TMP` and the target folder on R: | **Builds and runs (2.5 s)**, but cargo warns `could not canonicalize path R:\build` (below) |
| `msiexec /a` of DriveMount's MSI with `TEMP` on R: | OK, exit 0 |
| DriveMount's `setup.exe /layout` (WiX bundle, copies its engine to `%TEMP%`) with `TEMP` on R: | OK, exit 0 |
| `git init`, `add`, `commit`, `status`, `rev-parse --show-toplevel` | OK (`R:/tools`) |
| **Rust `std::fs::canonicalize`** | **Fails: error 1005** (`ERROR_UNRECOGNIZED_VOLUME`) |
| **Python 3.14 `os.path.realpath(strict=True)`** | **Fails: OSError 22 with the 1005 message.** Without `strict`, it falls back to the path as given |
| `quit`: unmount | Letter gone; 7–200 ms |
| **Kill** (`Stop-Process -Force`) with a file open (NFR-REL-04) | **Letter gone within 163 ms** |
| Mount + unmount ×10 | 316 ms per cycle, median, process start included |

Explorer's own window was not looked at: whether a running Explorer shows and hides the letter at once (the `Progman` message of spec §5.8 is sent) is for the owner to see, as in H-04.

**Why canonicalising fails.** A volume mounted on a bare letter has no volume GUID name: `GetVolumeNameForVolumeMountPointW(R:\)` fails with 1005, and so does `GetFinalPathNameByHandleW` with `VOLUME_NAME_DOS` (and `VOLUME_NAME_GUID`). Only `VOLUME_NAME_NT` (`\Device\Volume{…}\d\f.txt`) and `VOLUME_NAME_NONE` work. That call is what `std::fs::canonicalize`, Python's strict `realpath`, Node's `fs.realpath.native`, Java's `toRealPath` and others use to find a file's real path. In network mode the same call gives `\\?\UNC\drivemount\spike\d` and works.

The volume GUID comes from the mount manager. WinFsp uses it when the mount point is written `\\.\R:`: **unelevated, that mount fails with `STATUS_ACCESS_DENIED` (0xC0000022)**. So an unelevated local disk is always one without a volume GUID.

**A local disk is also slower for small files.** In local-disk mode, closing a file that was written costs about 1.1 ms; in network mode 85 µs (`CreateFile` is about the same: 205 and 294 µs). One thread creating 2,000 1 KiB files: **663 files/s as a local disk, 2,123 as a network drive.** The likely cause is Defender scanning each written file on close on local volumes, where by default it does not scan network files. That could not be confirmed: listing file-system filters (`fltmc`) and Defender's settings needs administrator rights.

**Verdict.** Mounting as a local disk needs no administrator rights, so the plan's trigger for sending OD-7 back (admin rights) did not fire. Its other trigger did: the local disk behaves differently from the network drives. Programs that canonicalise paths fail or warn on it, and creating small files is three times slower. See §7.

## 3. Speed

All in local-disk mode, cache TTL 5 s (the app's default), unless noted.

| | One lock (`MemFs`) | Per-file locks (`ShardFs`) | Kernel cache on (one lock) | C: NTFS, NVMe |
|---|---|---|---|---|
| Seq write 1 MiB, 1 thread | 1,396 MiB/s | 1,374 MiB/s | 1,268 MiB/s | 2,662 MiB/s |
| Seq read 1 MiB, 1 thread | 1,827 MiB/s | 1,766 MiB/s | 3,269 MiB/s | 4,162 MiB/s |
| Seq write 1 MiB, 8 threads | 1,741 MiB/s | 1,656 MiB/s | 3,513 MiB/s | 9,350 MiB/s |
| Seq read 1 MiB, 8 threads | 1,827 MiB/s | 1,984 MiB/s | 3,310 MiB/s | 7,088 MiB/s |
| Rand read 4 KiB, 1 thread | 13,021 IOPS | 13,094 IOPS | 82,788 IOPS | 126,746 IOPS |
| Rand read 4 KiB, 8 threads, own files | 69,141 IOPS | 74,713 IOPS | 425,620 IOPS | 634,591 IOPS |
| Rand read 4 KiB, 8 threads, one file | 11,016 IOPS | 9,945 IOPS | 128,000 IOPS | 154,172 IOPS |
| Rand write 4 KiB, 1 thread | 20,261 IOPS | 20,707 IOPS | 113,012 IOPS | 108,155 IOPS |
| Rand write 4 KiB, 8 threads, own files | 96,974 IOPS | 86,129 IOPS | 543,604 IOPS | 432,189 IOPS |
| Rand write 4 KiB, 8 threads, one file | 19,587 IOPS | 18,340 IOPS | 30,321 IOPS | 131,297 IOPS |
| Create 16,000 files, 1 thread, one folder | 549/s | 562/s | 259/s | 2,006/s |
| Create 16,000 files, 8 threads, 8 folders | 1,842/s | 1,900/s | 1,074/s | 4,833/s |
| List, 8 threads | 523,324/s | 484,100/s | 397,183/s | 5,322,688/s |
| Delete 16,000 files, 8 threads | 2,793/s | 2,894/s | 2,322/s | 15,187/s |

**One lock against per-file locks: no difference.** Every pair is within run-to-run noise (about ±10%). The tree lock is held for microseconds; the time goes to WinFsp's trips between kernel and user mode, the adapter, and on creates to the close-time scan (§2). **M5-03 can keep one lock**; the plan's risk "the single lock limits speed" does not show at these rates.

**Without WinFsp's kernel cache, the RAM disk is slower than the NVMe disk** on every row: NTFS reads and writes go to Windows' file cache, which is RAM too, while our drive (`FileInfoTimeout` 1 s) sends every read and write to user mode. With `FileInfoTimeout` = `INFINITE`, WinFsp lets the cache manager keep file data, and random I/O is 6× faster and close to NTFS. The network drives keep 1 s because the server can change underneath (spec §5.6); a RAM disk changes only through the drive, so infinite caching is safe for it. Two costs: data that is cached is in memory twice (the cache's copy is standby memory Windows can take back), and closed files stay open in the file system until the cache lets them go, so deleted files' memory came back late: the drive still held 3.9 GiB after the benchmark had deleted everything. Small-file creation also got slower with it (259/s). **M5-05 should mount RAM disks with the kernel cache on, and M5-03 should measure memory with it.**

**Many files in a folder: quadratic.** The adapter finds a Windows name through `CachedFs::find_name`, which keeps a name index per folder, up to `NAMES_CAPACITY` = 20,000 names in total across all folders. Past that, or with a TTL of 0, each create lists the whole folder again:

| One thread, one folder | Cache TTL 5 s | Cache TTL 0 |
|---|---|---|
| 2,000 files | 737 creates/s, 2,844 deletes/s | (not recorded) |
| 10,000 files | 588/s, 1,377/s | 221/s, 2,102/s |
| 30,000 files | did not finish in 4 min | did not finish in 4 min |

The plan's test of 100,000 files never finished: with 8 threads in 8 folders, creates fell to about 70/s at 54,000 files, the drive's process at full CPU. **The RAM disk cannot go through `CachedFs` as it is.** `RamFs` holds every name already, so it should resolve case-insensitive names itself (an index per directory), and the drive should skip `CachedFs`: there is nothing remote to cache. That is a change to the adapter (M5-05), and the M5-03 "100,000 1 KiB files" test should run through the drive, not only on `RamFs`. Over SFTP and NFS, folders of over 20,000 files are slow for the same reason; that is outside this plan.

## 4. Paging (OD-10)

`lock-test`, unelevated:

| Step | 2 GiB | 16 GiB |
|---|---|---|
| Default working set limits | min 200 KiB, max 1,380 KiB | same |
| `VirtualLock` without raising them | **Fails**, `0x800705AD` (quota) | same |
| `SetProcessWorkingSetSize(size + 512 MiB, size + 1 GiB)` | **OK** | **OK** |
| `VirtualLock` of the whole region | **OK in 1.7 s** | **OK in 14.1 s** |
| Resident after locking (`QueryWorkingSetEx`) | 100% | 100% |

- **Locking works without administrator rights**, as long as the minimum working set is raised first (`SeIncreaseWorkingSetPrivilege`, which every user has). Locked pages are not written to the page file.
- **Locking is slow, about 1.1 GiB/s.** `RamFs` would lock as it allocates, in chunks (an arena of `VirtualAlloc` blocks rather than the Rust heap, whose memory cannot be locked page by page), raising the working set each time. Freed memory must be unlocked and the minimum lowered again.
- **Locking time varies:** the same 16 GiB locked in 331 ms in the pressure run below, with more memory free.

**Under memory pressure** (owner's go-ahead, 2026-12-12). `hold --gib 16 [--lock] --seconds 170` fills 16 GiB with random data and checks every 5 s, with `QueryWorkingSetEx` on every 64th page, how much of it is in memory; it touches nothing in between, as a RAM disk nobody is using. `pressure --gib 34 --seconds 120` in another process takes 34 GiB and touches every page over and over. 34 GiB was the most that kept about 3.5 GiB of commit free (79.8 of 83.5 GiB): going further would have needed the page file to grow, with other programs' allocations failing meanwhile, so the test stopped there.

| | Unlocked | Locked |
|---|---|---|
| Available memory during pressure | 0.6 GiB, for 2 minutes | 0.7 GiB, for 2 minutes |
| RAM disk resident, every sample from 5 s to 170 s | **100%** | **100%** |
| Its working set | 16.00 GiB throughout | 16.01 GiB throughout |
| Read pass over all 16 GiB at the end | – (timing lost to a spike bug, since fixed) | 42 ms |

- **Windows took the memory from other processes, not from the idle RAM disk**, even unlocked: the pressure process itself ran about 70 MB short of its 34 GiB. At this level, the risk of the RAM disk being paged out did not show.
- Harder pressure, past the commit limit, was not tried. A machine that runs out of commit has bigger problems, and the 80% limit (OD-10) keeps a RAM disk well clear of it.
- **Locking has costs of its own:** memory a RAM disk locks is memory Windows can never take back, so under pressure everything else pages harder, and a large locked disk can make the PC unusable. `RamFs` would also need its own `VirtualAlloc` arenas.

**Recommendation for OD-10: do not lock.** Use the Rust heap, keep the 50% warning and 80% limit, and document that Windows may page a RAM disk out when memory runs short. Locking could come later as an *Advanced* option if users ask for it.

## 5. Saving (mode 2)

`save`: random data written in 4 MiB calls to `image.tmp`, `FlushFileBuffers`, `MoveFileExW(MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH)` onto `image.bin`, then read back and compared, through the file cache and with `FILE_FLAG_NO_BUFFERING` (a cold read, as at sign-in). "Replace" is the second save over an existing image.

| Disk | Size | Round | Write | Flush | Replace | **Save** | Read, cached | Read, unbuffered |
|---|---|---|---|---|---|---|---|---|
| C: NVMe, `%LOCALAPPDATA%` | 1 GiB | new | 0.36 s | 0.32 s | 1 ms | **0.68 s** | 0.29 s | 0.43 s |
| | 1 GiB | replace | 0.35 s | 0.30 s | 1 ms | **0.64 s** | 0.31 s | 0.50 s |
| | 4 GiB | new | 1.46 s | 0.97 s | 1 ms | **2.43 s** | 1.16 s | 2.09 s |
| | 4 GiB | replace | 1.38 s | 1.10 s | 2 ms | **2.48 s** | 1.24 s | 2.15 s |
| | 8 GiB | new | 3.02 s | 1.10 s | 1 ms | **4.12 s** | 2.38 s | 3.36 s |
| | 8 GiB | replace | 3.00 s | 0.65 s | 2 ms | **3.66 s** | 2.61 s | 3.30 s |
| D: SATA SSD | 1 GiB | new | 0.32 s | 2.36 s | 1 ms | **2.69 s** | 0.36 s | 2.21 s |
| | 1 GiB | replace | 0.38 s | 2.24 s | 1 ms | **2.62 s** | 0.32 s | 2.19 s |
| | 4 GiB | new | 1.42 s | 9.39 s | 1 ms | **10.80 s** | 1.23 s | 8.91 s |
| | 4 GiB | replace | 1.48 s | 8.74 s | 1 ms | **10.22 s** | 1.29 s | 8.72 s |

- **Save rate is the disk's write rate**: 1.5–2.2 GiB/s on the NVMe disk, about 390 MiB/s on SATA. The atomic replace costs 1–2 ms. Every image read back equal.
- **In the 4 s the session's end gives (spec §5.5), about 8 GiB fits on this NVMe disk and 1.5 GiB on SATA**, if nothing else is writing. OD-9 holds shutdown up for the rest; the warning when creating a RAM disk can show an estimate from the image folder's disk.
- Writing is quick and `FlushFileBuffers` waits for the disk: a save should be counted as done only after the flush and the replace.
- Defender did not visibly slow these writes; scanning images is M5-09's measurement.

## 6. Found on the way

- **A process that does I/O on its own drive cannot be killed.** The first benchmark mounted R: and wrote to it from the same process; after `Stop-Process -Force` (and `taskkill /F`), the process stayed, terminating, with R: still registered (`fsptool lsvol`); it was still there when this report was written, over an hour later. Its own thread waits for a request only its own, already killed, dispatcher could answer. While R: is in that state, programs that list the drives wait on it: every new Windows PowerShell stops at "InitializeDefaultDrives" for minutes. NFR-REL-04 (kill removes the letter) therefore holds only while DriveMount never touches its own drives. For RAM disks, **an image folder (OD-8) must not be on any drive DriveMount itself serves**, including the RAM disk being saved; M5-06 should refuse such a folder.
- **`MemFs` keeps written pages after the files are gone while handles are open:** see the kernel-cache note in §3.

## 7. Decision

| Item | Go / no-go |
|---|---|
| Local disk, unelevated | **Mounts: go.** Behaves differently from the network drives: **back to the owner (OD-7)**, with the options below |
| Speed, locking | **Go with one lock** (no gain from per-file locks) |
| Speed, the stack | **Go with changes:** `RamFs` resolves names itself and the RAM drive skips `CachedFs`; kernel cache on (`FileInfoTimeout` = `INFINITE`) |
| Paging | **Go without locking**: an unlocked 16 GiB stayed resident under heavy pressure; locking works unelevated if ever wanted |
| Saving | **Go.** Timings in §5 |

**Options for OD-7**, both possible unelevated, and one volume parameter apart:

1. **Local disk** (as decided). Shows as "RAM spike (R:)", Local Disk; programs that want a local drive accept it. But programs that canonicalise paths fail or warn (Rust's `canonicalize`, cargo's warning, strict `realpath`, likely Node's `realpath.native`), there is no Recycle Bin, and creating small files is about 3× slower (likely Defender).
2. **Network drive**, like the others. Canonical paths work (`\\?\UNC\drivemount\…`) and small files are faster; Explorer names it from `_LabelFromReg` as for SFTP. Programs that refuse network drives refuse it, which was the reason for OD-7.

Recommendation: keep the local disk as the default, document the canonicalisation limit, and offer *Show as network drive* under *Advanced*, since the code is the same apart from the prefix.

**Owner's decisions, 2026-12-12:** OD-7 as recommended (local disk by default, *Show as network drive* under *Advanced*); OD-10 confirmed (no page locking). The plan's M5-02 to M5-06 and M5-10 carry them.

## 8. Consequences for the plan and the spec

- **M5-02 (spec):** OD-7's outcome; FR for the image folder not being on a DriveMount drive; FileInfoTimeout for RAM disks differs from §5.8's 1 s; the 4 s sign-out budget against §5's save rates.
- **M5-03 (`RamFs`):** one lock; case-insensitive lookup in `RamFs` itself; pages from the Rust heap (no locking); the 100,000-file test through the drive.
- **M5-05 (backend):** no `CachedFs` for RAM disks (the adapter asks the file system for a name); kernel cache on; prefix per OD-7.
- **OD-10:** no locking (§4), confirmed by the owner.

## 9. Data

Raw outputs are the tables above; they come from `checks.ps1`, `bench.sh` and the `lock-test` and `save` commands as described. Run-to-run variation on the benchmark rows is about ±10%, and the create-phase times varied from 1 to 3.6 ms per close between runs with the machine otherwise busy.
