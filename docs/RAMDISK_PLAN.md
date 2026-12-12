# DriveMount: RAM disk plan (M5 and M6)

| | |
|---|---|
| Document | Implementation plan for RAM disks, proposed |
| Status | Draft 3: the owner decided OD-6 to OD-12 on 2026-12-11, and OD-7 again and OD-10's paging after spike M5-01 on 2026-12-12. M5-01 and M5-02 are done: the owner approved the spec changes and ADR-0006 on 2026-12-12 (H-14) |
| Date | 2026-12-11 |
| Inputs | [IMPLEMENTATION_PLAN.md](IMPLEMENTATION_PLAN.md) (working model, conventions, definition of done), [SPECIFICATION.md](SPECIFICATION.md) |

This plan adds RAM disks: drives whose contents live in DriveMount's memory, mounted through WinFsp like SFTP and NFS. Each RAM disk has one of three **persistence modes**, chosen when it is created:

| Mode | Name in the UI | What is saved | Lost on a crash or power cut | Milestone |
|---|---|---|---|---|
| 1 | **None** | Nothing | Everything | M5 (0.4.0) |
| 2 | **Save on unmount** (+ optionally every N minutes) | A full image, at unmount, quit, sign-out and on the timer | Everything since the last save | M5 (0.4.0) |
| 3b | **Continuous** | Every change, written in the background within a set delay (default 1 s) | At most the last delay's worth | M6 (a later 0.4.x) |

The work starts now, before v1.0.0 (OD-6), so RAM disks ship in the unsigned 0.4.x releases and become part of v1.0.0's scope. M4-07 (v1.0.0) is unchanged apart from that, and still waits on H-10.

Once the spec changes of M5-02 are approved, this plan folds into IMPLEMENTATION_PLAN.md as §8a, with the same task tables, checkpoints and gates. It works the same way: every task has an ID, a "done when" check, a **You** column and a status box, and follows the definition of done (IMPLEMENTATION_PLAN §11).

---

## 1. What already exists

- **`MemFs`** ([memfs.rs](../crates/drivemount-vfs/src/memfs.rs)) is a complete in-memory `RemoteFs`, used only by tests (feature `testing`). It passes the shared contract suite. It is not fit to ship as it is:
  - Every file takes whole 64 KiB pages, so a 1-byte file costs 64 KiB. 100,000 small files would use about 6 GiB.
  - It claims 1 TiB and never runs out. Nothing enforces a size.
  - One `Mutex` guards the whole file system, so WinFsp's 8 dispatcher threads take turns.
  - Pages are `Box<[u8]>`, so taking a consistent snapshot while writes go on would mean copying everything.
  - Writes above `max_write` fail on purpose, to catch test bugs.
- **`WinFspBackend`** mounts any `Connector`. The NFS branch of the factory ([backend.rs](../apps/drivemount/src/backend.rs)) already uses one connector that returns the same file system on every connect. A RAM connector does the same, so a "reconnect" never empties the drive.
- **The WinFsp adapter** already handles case-insensitive Windows names over a case-sensitive file system.
- **The free-space bar** reads `statfs`, which needs no new work.
- **Session end** ([system.rs](../apps/drivemount/src/app/system.rs)) already blocks shutdown with `ShutdownBlockReasonCreate` and gives the unmount **4 s** (`SIGNING_OUT`). FR-APP-05 promises it fits in 5 s. Mode 2 cannot save a large disk in that time. See OD-9 and M5-08.

---

## 2. Owner's decisions (2026-12-11)

| ID | Question | Decided | Applies in |
|---|---|---|---|
| OD-6 | When does this work start? | **Now, before v1.0.0.** M5 ships as 0.4.0 and M6 in a later 0.4.x, both unsigned pre-releases like 0.2.0 and 0.3.0. RAM disks join v1.0.0's scope | M5-02, M5-10, M6-09 |
| OD-7 | How do RAM disks show in Explorer? | **As a local disk by default**, with no network prefix, **and *Show as network drive* under *Advanced***, per disk. Decided again on 2026-12-12 after M5-01: a local disk mounts unelevated, but without a volume GUID, so programs that canonicalise paths fail or warn on it (Rust's `canonicalize`, strict `realpath`), and creating small files is about 3× slower (likely Defender). The user guide says so and when to switch | M5-02, M5-04, M5-05, M5-06, M5-10 |
| OD-8 | Where do images and logs go? | **Chosen per disk**, with the default `%LOCALAPPDATA%\DriveMount\ramdisks\<id>\` | M5-04, M5-06 |
| OD-9 | What happens at sign-out or shutdown when a mode 2 save will not fit in the time? | **(a):** save anyway and hold shutdown up with "Saving RAM disk R:". If the user forces it, the previous image stays. FR-APP-05's 5 s limit applies only to drives with no save to make. **Creating a RAM disk shows a warning about what each mode can lose** | M5-02, M5-06, M5-08 |
| OD-10 | How big can a RAM disk be, and should its memory be kept out of the page file? | **A warning above 50% of physical RAM and a hard limit at 80%. No page locking** (confirmed 2026-12-12): in M5-01 an idle 16 GiB stayed resident under heavy pressure, and locked memory would make everything else page harder. The user guide says Windows may page a RAM disk out when memory runs short | M5-03, M5-04, M5-10 |
| OD-11 | Continuous mode defaults | **1 s** delay and **256 MiB** of unsaved data, both under *Advanced* | M6-01, M6-07 |
| OD-12 | A saved image fails its checksum when the drive mounts | **(a):** refuse to mount with E-RAM-IMAGE and keep the file. The error offers *Mount empty*, which renames the file `.bad` and mounts an empty disk | M5-07 |

---

## 3. M5: RAM disk, modes 1 and 2 → 0.4.0

### Sequence

```
M5-01 spike ─▶ M5-02 spec + ADR ─▶ M5-03 RamFs ─┬─▶ M5-05 backend ─▶ M5-06 UI ─┐
                 (H-14)              M5-04 profile ┘                            ├─▶ M5-09 tests ─▶ M5-10 release
                                   M5-03 ─▶ M5-07 image ─▶ M5-08 save triggers ─┘      (H-15)      (H-16)
```

M5-03 and M5-04 touch different crates and can run in parallel. So can M5-07 and M5-05/06, once M5-03 is done.

### Tasks

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M5-01 | **Spike**, in `spikes/m5-01-ram/`:<br>• **Local disk** (OD-7 decided it): a WinFsp disk volume without a prefix, from an unelevated process. Check that it mounts and unmounts on a letter, how Explorer shows it, whether there is a Recycle Bin, whether `TEMP=R:\tmp` works for a build and an installer, and that a kill removes the letter as for the network drives (NFR-REL-04);<br>• **Speed:** `MemFs` behind WinFsp with 8 threads, one lock against per-file locks: sequential 1 MiB and random 4 KiB reads and writes, and creating and deleting 100,000 small files;<br>• **Paging:** whether a large RAM disk gets paged out under memory pressure, and whether `SetProcessWorkingSetSize` + `VirtualLock` work unelevated (OD-10). This part fills most of the PC's memory for a few minutes, so it runs only when the owner says the PC is free;<br>• **Saving:** time to write and read back a 1, 4 and 8 GiB image on the owner's disk, with `FlushFileBuffers` and an atomic `MoveFileExW` replace. | `docs/spikes/m5-01-ram.md` with the numbers and a go / no-go for each item; the paging choice of OD-10 made from them. If a local disk needs admin rights, OD-7 goes back to the owner. **Done 2026-12-12** ([report](spikes/m5-01-ram.md)): a local disk mounts unelevated, but canonical paths fail on it (no volume GUID without the mount manager, which needs admin) and small files are ~3× slower, so OD-7 goes back to the owner; one lock is enough; the stack needs changes (no `CachedFs`, kernel cache on); `VirtualLock` works unelevated; saves timed; under heavy memory pressure an unlocked 16 GiB stayed resident, so the report recommends no locking for OD-10. The owner decided OD-7 again (local disk by default, *Show as network drive* under *Advanced*) and confirmed OD-10 the same day | Read the report; decide OD-7 again; confirm OD-10 | ☑ |
| M5-02 | **Specification and ADR:**<br>• §1.2: add RAM disks to the scope (it lists what may not be added without changing the document) and to v1.0.0's, with 0.4.x as the releases that bring them (OD-6);<br>• new §3.11 **FR-RAM** (size, modes, the loss warning, save triggers, image errors), with acceptance criteria;<br>• new §5.11 architecture, §6.1 `protocol = "ram"` record, §7.2 form, §7.3 rules, §7.8 new error texts (E-RAM-FULL, E-RAM-IMAGE, E-RAM-SAVE);<br>• FR-APP-04/05 changed per OD-9: a mode 2 save may hold shutdown up, and the 5 s limit applies to the other drives;<br>• from M5-01: §5.8's `FileInfoTimeout` is `INFINITE` for RAM disks (WinFsp's kernel cache; safe because only the drive changes them); a RAM disk's image folder may not be on a drive DriveMount serves; the local disk's limits (no volume GUID, no Recycle Bin) and *Show as network drive* (OD-7);<br>• `docs/adr/0006-ram-disk-persistence.md`: the three modes, the image format, and why continuous mode adds a log rather than rewriting the image. | The owner approves the spec changes and ADR-0006. **Done 2026-12-12**, approved by the owner (H-14): [SPECIFICATION.md](SPECIFICATION.md) Draft 3 (§1.2, §3.11, FR-APP-04/05, §5.11, §6.5, §7.2–7.4.4, §7.8 and the sections they touch) and [ADR-0006](adr/0006-ram-disk-persistence.md) | **H-14:** review and approve (~30 min) | ☑ |
| M5-03 | **`RamFs`** in a new portable crate `drivemount-ram`, grown from `MemFs`. `MemFs` stays for tests:<br>• **Size limit:** writes past it fail with `NoSpace`. File data and directory entries both count, and `statfs` reports the real numbers;<br>• **Small files** take only the bytes they use: a file's last page is cut to fit. 100,000 1-KiB files use well under 1 GiB;<br>• **Pages are `Arc<[u8]>`**, changed with copy-on-write. A snapshot copies pointers, not data (needed by M5-07 and M6);<br>• **A change counter**, so a save can tell whether anything changed since the last one;<br>• **one lock** (M5-01: per-file locks were no faster); pages on the Rust heap, not locked (OD-10); no `max_write` limit;<br>• **case-insensitive name lookup in `RamFs` itself**, with an index per directory, so the drive needs no `CachedFs` (M5-01: its name indexes stop at 20,000 names in all, and past that every create lists the folder). | `contract::run_all` passes; tests for the limit (just under, exactly at and over), memory use for small files, and a snapshot taken during concurrent writes staying consistent; the M5-01 speed numbers hold or improve | – | ☐ |
| M5-04 | **Profile and configuration:**<br>• `Protocol::Ram(RamProfile { size_mib, persistence, image_dir, network_drive })`, `network_drive` false by default (OD-7), with `Persistence::None`, `Persistence::Snapshot { every_mins: Option<u32> }` and `Persistence::Continuous { delay_ms }`. Continuous is refused by validation until M6;<br>• rules: size from 16 MiB to 80% of physical RAM, a warning above 50%, timer 5–1440 minutes, image folder writable and not on a drive DriveMount serves (M5-01: a process writing to its own drive cannot be killed). `image_dir` empty means the default `%LOCALAPPDATA%\DriveMount\ramdisks\<id>\` (OD-8);<br>• the `ram` record in the config file is additive, so `schema_version` stays 1;<br>• `manager/change.rs`: changing the size or the mode applies at the next mount, and shrinking below what is used is refused. | Unit tests for every rule and a config round-trip; an older DriveMount reading a file with a `ram` profile keeps the profile and ignores it (as M3-03 did for SMB) | – | ☐ |
| M5-05 | **Backend and engine:**<br>• `RamConnector` gives back the same `Arc<RamFs>` on every connect. It has no health watch, `probe` always answers, and *Reconnect* does not apply;<br>• the factory's `Protocol::Ram` branch, file system name `DM-RAM`, mounted as a local disk, or with the `\drivemount\<slug>` prefix when *Show as network drive* is on (OD-7). `VolumeConfig` gets that choice and the `FileInfoTimeout`;<br>• **the drive skips `CachedFs` and read-ahead**: the adapter asks the file system to resolve a Windows name (a new `RemoteFs` method whose default lists the directory, as today, and which `RamFs` answers from its index); **WinFsp's kernel cache on** (`FileInfoTimeout` = `INFINITE`), so random I/O is close to NTFS (M5-01: 6× faster);<br>• **loss warnings:** unmounting a mode 1 drive, *Unmount all*, Quit and deleting the profile say "The contents of R: will be lost" when the disk holds data, and these prompts name the RAM drives;<br>• the memory goes back to Windows at unmount. | Engine tests for each prompt; `apps/drivemount/tests/ram_drive.rs` mounts through the manager and the real factory and runs `fsx` 10,000 operations, in both modes; 100,000 1 KiB files created in one folder through the drive, at a steady rate; the process's memory falls back within 1 s of an unmount | – | ☐ |
| M5-06 | **UI:**<br>• *RAM disk* in the protocol selector;<br>• fields: *Name*, *Size* (MiB or GiB), *Persistence* (None, Save on unmount, Save on unmount and every N minutes), *Image folder* (default shown, *Browse* to change it, per OD-8), *Drive*, *Mount on start*; under *Advanced*, *Show as network drive*, with a one-line note on why (programs that need real paths). No host, login, *Test connection*, *Reconnect* or *Read-only*;<br>• an image folder on one of DriveMount's own drives is refused;<br>• **a data-loss warning under *Persistence*** that changes with the mode (OD-9). *None:* "Everything on this drive is lost when it is unmounted, when DriveMount quits and when Windows restarts." *Save on unmount:* "Changes since the last save are lost if DriveMount or Windows stops without unmounting: a crash, a power cut or a forced shutdown." Saving a new mode 1 disk, or a mode 2 disk without the timer, needs the warning acknowledged once;<br>• row tag "RAM · 4 GB"; connection page card with *Size*, *Used*, *Persistence* and *Last saved*, plus a *Save now* button in mode 2;<br>• the warning under *Size* above 50% of RAM. | Window tests for the form, row, page and each mode's warning; screenshots at 100% and 150% in both themes | **H-06:** look at the form, row and page (~20 min) | ☐ |
| M5-07 | **Image format and snapshot (mode 2):**<br>• one file per disk, `<image_dir>\<id>.dmram`: a header (magic, version, size, generation, time), the tree with attributes, then file data, then a CRC32C trailer. Pages that are all zeros are left out;<br>• **saving:** take a copy-on-write snapshot under the lock in under 1 ms, write it outside the lock to `<id>.dmram.tmp` on a blocking thread, `FlushFileBuffers`, then `MoveFileExW(REPLACE_EXISTING \| WRITE_THROUGH)`. The previous image stays until the new one is complete;<br>• **loading at mount:** read in the background and check the CRC. A bad image refuses the mount with E-RAM-IMAGE and keeps the file; the error's *Mount empty* renames it `<id>.dmram.bad` and mounts an empty disk (OD-12). The drive appears when loading is done, and the row says *Loading… 40%* meanwhile;<br>• saving fails cleanly when the disk is full: the old image stays and E-RAM-SAVE says so. | Round-trip tests (empty disk, deep tree, sparse and 8 GiB files, odd names); a test that kills the process mid-save and still loads the previous image; tests for a corrupt and a truncated image; save and load times for 1, 4 and 8 GiB recorded | – | ☐ |
| M5-08 | **When mode 2 saves:**<br>• at unmount, *Unmount all*, Quit and the sign-out or shutdown of FR-APP-05. At session end a save is not cut off at 4 s: shutdown is held up with "Saving RAM disk R:" until it is done (OD-9). The other drives still unmount within the 4 s;<br>• every N minutes when the timer is on, and only if something changed (the M5-03 counter);<br>• *Save now*;<br>• a failed save is a toast plus an error on the row. An unmount whose save failed asks "Unmount anyway and lose the changes since hh:mm?";<br>• a periodic save never blocks file operations for longer than the snapshot takes. | Engine tests for each trigger, including "nothing changed, nothing written"; a test that writes during a periodic save and loses nothing; the session-end path tested as M2's tests do it | – | ☐ |
| M5-09 | **Tests and speed:**<br>• `fsx` 100,000 operations on a RAM drive, then on a mode 2 drive with an unmount and mount every 10,000;<br>• `winfsp-tests` with the RAM file system and its exclusions listed;<br>• `docs/perf/ram-v1.md`: the RAM drive against an NVMe folder for sequential, random 4 KiB, and creating 100,000 small files;<br>• CI runs everything portable on Linux and the drive tests on Windows. | All pass; the perf report is committed | **H-15:** with a 2 GiB mode 2 disk holding files, sign out and in, then restart Windows, and check the files are back; repeat with the timer on and a forced shutdown (~30 min) | ☐ |
| M5-10 | **Docs and release 0.4.0 (unsigned pre-release):** a USER_GUIDE section (the modes, what each loses, sizing, where images go, that Windows may page a RAM disk out when memory runs short (OD-10), and the local disk's limits with when to choose *Show as network drive* (OD-7)), the README's list of drive types, TRACEABILITY rows for FR-RAM, version 0.4.0, the v0.2.0 checklist (IMPLEMENTATION_PLAN §9.3) with RAM disks added, tag `v0.4.0`. | G6 passed | **H-16:** approve the release | ☐ |

**Gate G6 (0.4.0):** M5 tasks done, H-14 to H-16 passed, the §9.3 checklist passes on the 0.4.0 build, including an upgrade from 0.3.0 that keeps the existing profiles.

---

## 4. M6: continuous persistence (mode 3b) → 0.4.x

### How it works (detail goes in ADR-0006 at M6-01)

- **A change log beside the image:** `<id>.dmram` is the last checkpoint, and `<id>.dmlog` holds every change since, as records with a sequence number and a CRC32C each.
- **Group commit:** a background task wakes every *delay* (1 s by default, OD-11), or sooner when unsaved data passes half the limit. It takes the pages changed since the last commit as they are now, writes them with the metadata changes (create, rename, remove, size, attributes) and a commit record, then calls `FlushFileBuffers`.
  - A page rewritten 1,000 times in a second is written once.
  - A file created and deleted within the delay never reaches the disk.
- **Backpressure:** when unsaved data reaches the limit (256 MiB), writes wait until a commit frees room. Short bursts run at RAM speed, and long ones at the disk's speed.
- **Flushes from programs:** `FlushFileBuffers` on a file waits for a commit that includes that file's data. A volume flush waits for a full commit. Databases and Git rely on this.
- **Checkpoint:** when the log grows past twice the live data (or 1 GiB), a new image is written as in M5-07, and the log restarts. The old log is deleted only once the new image is safely on disk.
- **Recovery at mount:** load the image, then replay the log up to the last complete commit. A torn or corrupt tail is dropped, and the row says "Recovered up to 14:02:11".
- **Shutdown is quick:** only the last delay's worth of changes is left to save, which fits FR-APP-05's 5 s unlike mode 2.

### Tasks

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M6-01 | **Design:** ADR-0006 addendum with the log record format, commit, checkpoint and recovery rules, the backpressure limit and flush semantics; spec FR-RAM requirements for mode 3b. | The owner approves ADR-0006 and the spec changes | **H-17:** approve (~20 min) | ☐ |
| M6-02 | **Change tracking in `RamFs`:** a set of changed pages per file, plus a queue of metadata changes, both cleared by a commit. A file removed before a commit drops its pending pages. | Unit tests: repeated writes coalesce, created-then-deleted leaves nothing, rename chains keep their order | – | ☐ |
| M6-03 | **Log writer:** the commit task, record encoding, `FlushFileBuffers`, backpressure, disk-full handling (writes then fail with `NoSpace` rather than lose data silently, and the row shows E-RAM-SAVE). | Tests for commit timing, the limit making writes wait, and a full disk; the speed of a sustained 4 GiB copy recorded | – | ☐ |
| M6-04 | **Checkpoint and log restart**, reusing M5-07's writer; old files removed only after the new ones are durable. | A kill at each step of a checkpoint still recovers to the last commit | – | ☐ |
| M6-05 | **Recovery at mount:** image + log replay, stop at the first bad record, report the time recovered to. | A fuzz test truncates and corrupts the log at random offsets, and each run recovers a state that some prefix of the commits produced | – | ☐ |
| M6-06 | **Flush semantics:** file and volume `FlushFileBuffers` wait for their commit. | Tests that a flushed write survives a kill right after the flush returns | – | ☐ |
| M6-07 | **UI:** *Continuous* in the *Persistence* choice, with its warning: "Up to the last second of changes is lost if DriveMount or Windows stops without unmounting." Delay (1 s) and limit (256 MiB) under *Advanced* (OD-11); the page shows *Unsaved* data and *Last saved*. | Window tests; screenshots | **H-06** (~15 min) | ☐ |
| M6-08 | **Crash tests and speed:**<br>• a harness that runs `fsx` on a continuous drive in a child process, kills it at a random point, mounts again and checks the files match what was flushed, 200 rounds;<br>• `docs/perf/ram-continuous.md`: bursts, sustained writes against mode 1 and an NVMe folder, and how much disk is written for a build that churns temp files. | The harness passes 200 rounds; the perf report is committed | **H-18:** a hard reset with a continuous drive being written (hold the power button), then check what recovered (~15 min, optional) | ☐ |
| M6-09 | **Docs and release 0.4.x (unsigned pre-release):** USER_GUIDE (continuous mode, what it costs the SSD, when to choose it), TRACEABILITY, the next 0.4.x version, the §9.3 checklist. | G7 passed | **H-19:** approve the release | ☐ |

**Gate G7 (0.4.x):** M6 tasks done, H-17 to H-19 passed (H-18 optional).

---

## 5. Timing

Rough ranges, as in IMPLEMENTATION_PLAN §2: checkpoint waits set the pace more than writing the code does.

| Phase | Calendar (rough) | What sets the pace |
|---|---|---|
| M5-01 spike | 1 day | The paging and local-disk questions |
| M5-02 to M5-06 (mode 1 usable) | 3–4 days | `RamFs` rework; H-14 and H-06 rounds |
| M5-07 to M5-10 (mode 2, release 0.4.0) | 2–3 days | Shutdown behaviour; H-15 needs reboots |
| M6 (mode 3b, a later 0.4.x) | 1–1½ weeks | Crash testing and recovery |

---

## 6. Risks

| Risk | Early warning | Response |
|---|---|---|
| Windows pages the RAM disk's memory out to the page file under pressure, so it is no faster than a disk and wears the SSD anyway | M5-01: did not happen at 0.6 GiB available for 2 minutes | No locking (OD-10); document it, with the 50% warning and 80% limit |
| A local-disk volume (OD-7) needs admin rights, or behaves differently from the network drives (Explorer refresh, removal after a kill) | M5-01: no admin rights needed, a kill removes the letter; canonical paths fail and small files are slower | *Show as network drive* under *Advanced* (OD-7); the user guide names the limits |
| A large mode 2 save does not fit in the shutdown time, and the user forces shutdown | M5-01 timings | The previous image stays (OD-9); the setup warning, the periodic timer, and pointing users with big disks to continuous mode |
| Defender scans every image and log write, which costs CPU and slows saving | M5-09, M6-08 | Measure it; the user guide explains how to exclude the image folder (DriveMount cannot, without admin rights) |
| The single lock limits speed with 8 dispatcher threads | M5-01: no difference from per-file locks | One lock in M5-03 |
| Many small files use far more memory than their size | M5-03 tests | Pages cut to fit (M5-03); the size limit counts real memory |
| A bug in recovery loses data that users believed was saved | M6-05, M6-08 | The fuzz test and crash harness, the CRC on every record, and keeping the previous image until the new one is safe |
