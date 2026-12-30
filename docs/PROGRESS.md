# DriveMount: Progress notes

Notes for the next session: decisions, open issues and anything half-done. Newest first.

## 2026-12-30: v0.4.0 unsigned pre-release

**Status: workspace bumped to 0.4.0 (`Cargo.toml` and the workspace's own entries in `Cargo.lock`), committed and tagged `v0.4.0` at the owner's request; the release workflow drafts an unsigned pre-release for the owner to check and publish.** Adds RAM disks (M5, modes *None* and *Save on unmount*) and the data-loss fixes of 2026-12-27 and 28 since 0.3.0.

- **M5-10's docs:** the user guide's RAM disk section, its error messages and image paths; the README names RAM disks.
- **`zbus` 5.19.2 and `zvariant` 5.15.2** for RUSTSEC-2026-0740 and -0741 (Linux only, not in the Windows exe), with only their four entries of `Cargo.lock` changed, as on 2026-12-28.
- **G6 is not passed yet:** H-15 (sign-out, restart and forced shutdown with a mode 2 disk) and the upgrade from 0.3.0 that keeps the profiles have no recorded result, so the FR-RAM rows keep "–" in TRACEABILITY.md and M5-10 and §9.5 stay unticked.

## 2026-12-28: The rest of the code review

**Status: done, committed on `main`.** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,565 passed, 232 ignored) pass, and winfsp-tests on all four drives. The RAM drive tests ran but for the rate test, the 4 GiB one and fsx 100,000.

- **Seen once each, cause not found:**
  - `the_session_end_saves_a_mode_2_disk` could not read its image back (`load` gave an error; which one was not kept). It passed about 240 times after that, 178 of them under load, and 250 images of 128 MiB saved and loaded in a loop were all good. If it comes back, the error in the test's output says whether the image was damaged or only could not be opened.
  - winfsp-tests' `exec_rename_dir_test` on the `MemFs` drive: access denied renaming the folder of a program that had just run, 1 of 4 runs. Perhaps another program, such as Defender, still had it open.

- **The toast crash** (0xc0000005 in `wpnapps.dll_unloaded`, a few `drivemount-win` test runs in 100). The thread of the toasts' COM class could be the only one in COM's multithreaded apartment. A thread without one of its own then used that, and when the class's thread left, Windows unloaded the notification libraries under it, and under the factories `windows-core` keeps. `toast.rs` now keeps the apartment for the process (`CoIncrementMTAUsage`). The app drops its toasts only as it quits, so it could crash only then. `tests/toast_apartment.rs` (new, a process of its own) crashed every time before.
- **SMB: 64 `ERROR_NETNAME_DELETED`** is E-HOST-UNREACHABLE now, not E-INTERNAL: Windows gives it now and then instead of 53 for a server that is not there. That also was the flaky `a_share_on_a_name_that_does_not_resolve_is_bad_netpath`.
- **The log** has the Info and Debug lines of `drivemount_ram` and `drivemount_win`, which `OUR_CRATES` left out; a test compares it with `crates/`.
- **`RamFs`** (spec §5.11): folders' modified times follow their entries; no memory for file data fails the call instead of ending the app (`tests/out_of_memory.rs`, with an allocator that refuses); small appends no longer copy the page each time. In process (`examples/ops.rs`, medians of 4): 100-byte appends 61,000 → 1,960,000/s, random 4 KiB writes 7–19% faster, creating small files on 8 threads 12% slower, the rest within noise. 359 B of bookkeeping per 1 KiB file, still within `ENTRY_COST`.
- **Left as it is:** a folder that is held open shows its old modified time until it is closed. Telling WinFsp of each change would cost every create a trip to the kernel.

## 2026-12-28: CI fixed

- **`zbus` 5.19.0 → 5.19.1** for RUSTSEC-2026-0724 (Linux only, through AccessKit), and **`field-offset` 0.3.6 → 0.3.8**, as 0.3.6 has been yanked, with no reason given (through Slint, so in the shipped exe; the changes were read: they correct an unsound lifetime, drop the build script and add no dependency). `cargo update -p` also moves `windows-sys` and `getrandom` of other crates to older versions, so only these entries of `Cargo.lock` were changed, by hand; `--locked` accepts it.
- **`the_timer_saves_what_changed_and_stops_when_dropped`** wrote its file just as a tick was due. A tick between creating the file and filling it rightly gives two saves. It now runs on Tokio's paused clock (`test-util`, tests only).
- **Fixed, found by that:** a save timer dropped just as a tick was due saved once more half the time, so possibly after *Unmount anyway*. The timer now looks at the drop first.

## 2026-12-27: Data loss found by a code review

**Status: done, committed on `main` (not pushed).** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX check and `cargo test --workspace` (1,552 passed, 232 ignored) pass. Also run here: the NFS tests against knfsd (`nfsfs`, `connector`, `nfs_drive` with 5,000 fsx operations), winfsp-tests on all four drives, and the RAM drive tests but the rate test, both memory tests, fsx 100,000 and the two image refusals. CI not run. **`cargo deny` fails** on an advisory new since M5-09, RUSTSEC-2026-0724 in `zbus` 5.19.0: it comes with Slint's Linux accessibility, so it is not in the Windows build, but CI will stop on it.

- **Copying a read-only file over an existing one lost both** (all drive types). `Overwrite` emptied the file and made it read-only, and the first `Write` then opened it for writing, which was refused; `CopyFileEx` deletes the target after that. On a RAM disk, writing, setting read-only and closing lost the write without any error. Now the handles for writes are opened before the bit is set (`Adapter::open_writers`, spec §5.8). Tests: `write_path.rs`, and `local_drive.rs` (new: `RamFs` under a drive).
- **NFS: what a file had written was lost or mixed up by an outage with a server restart** (spec §5.10). Each is a test in `drivemount-nfs/tests/restart.rs` (new), against a fake server that loses what was not committed:
  - `NfsConnector` held its `NfsFs` weakly and `SessionFs` lets go of a lost session's, so an outage dropped it with all it kept; the next flush said it worked. `a_copy_runs_across_a_server_restart` did not see it, as the test itself held the file system. It no longer does.
  - A resend that broke off, or whose caller gave up, was taken for a whole one.
  - A close during an outage never sent its COMMIT.
  - A file cut short grew back, and an older write could land on a newer one.
- **RAM disk saves missed what was in Windows' cache for open files** (up to about 50 s of writes; zeros or old contents in the image), and stopping the drive lost it. Saves and `Volume::stop` now flush the drive through its root folder (spec §5.11).
- **Not changed:** a new `NfsFs` after a stale root (the export was made again) still loses what the old one kept, now with a warning in the log. After a reconnect, an SFTP file that became read-only while open cannot be opened again for writing.
- **The `drivemount-win` unit tests crash now and then** (0xc0000005 in `wpnapps.dll_unloaded`, 5 of 60 runs without these changes): something of Windows' notifications still runs after its library was unloaded. Not looked into; the app may be able to do it too. `a_share_on_a_name_that_does_not_resolve_is_bad_netpath` also got error 64 instead of 53 once in those runs.
- **Found by the same review, not fixed:** `OUR_CRATES` in `logging.rs` leaves out `drivemount_ram` and `drivemount_win`, so their Info lines never reach the log; `RamFs` never changes a folder's modified time; running out of memory in `RamFs` ends the app; small appends to a RAM file copy its last page each time; `§` is garbled in four comments of `connector/auth.rs`.

## 2026-12-21: RAM disk images go with their profile (FR-PROF-07, §6.5)

**Status: done on branch `claude/project-thread-a1jehd` (not pushed), on top of the Linux CI fix (`ea409f6`). Not run on Windows: the Windows-only parts (`SystemRamDisks`, the window) were written and reviewed in a Linux container, where they do not compile, so CI or a Windows run has the last word.** On Linux, `fmt`, `clippy --workspace --all-targets -D warnings` and the tests of `drivemount-ram` and `drivemount-core` pass. This closes the gap M5-08 named.

- **`ImageFiles::delete_all`** (`drivemount-ram/src/files.rs`): removes `<id>.dmram`, `.dmram.tmp` and `.dmram.bad`; a file that is not there is no error, and one that cannot go is reported after the others were tried. Then the default folder goes if it is empty (`remove_dir`, so anything else in it keeps it); a chosen folder never goes. M6 adds `<id>.dmlog` here.
- **`RamDisks::delete_images`** (new trait method; the real one in `backend.rs`): in the profile's folder **whatever its mode**, as a disk switched to *None* may have kept an image before. Not a RAM disk, or no `LOCALAPPDATA` for the default folder: nothing happens.
- **Delete** (`manager/change.rs`): after the unmount (without saving, as before), images first, then secrets, then the file. An image that cannot be deleted (in use, no permission) is the new `ProfileChangeError::DeletingImage`, and the profile and its secrets stay so Delete can be tried again; the window shows "The connection could not be deleted: the RAM disk's saved image could not be deleted: …". A chosen folder on a USB disk that is not plugged in is not an error, and the files there stay.
- **The question** (spec §7.4.4): "Delete "Scratch"? Its saved image will be deleted." (or "Unmount and delete…") when the window knows a *Last saved* time, i.e. the image was read at start or the disk saved since. A disk whose image is damaged has no such time, so it gets the plain question; its files go all the same.
- **Not done:** deleting an *unreadable* profile entry deletes no images: it has no model, so no folder. Its default folder could be found by id alone; left, as no case needs it yet.
- **Tests added:** `drivemount-ram` `tests/files.rs` 2; manager 2; `backend.rs` `ram_tests` 1 (Windows); UI `tests/ram_saves.rs` 1 (Windows).
- **Next:** H-15, then M5-10.

## 2026-12-20: M5-09 RAM disk tests and speed

**Status: done; M5-09 ticked, committed on `main` (not pushed). CI not run: the new CI step and the RAM winfsp-tests have only run here. H-15 is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,527 passed, 231 ignored: the new drive tests) pass. All 12 RAM drive tests but the 100,000-file one ran again after both fixes, and pass.

- **winfsp-tests on RAM disks** (`crates/drivemount-winfsp/tests/winfsp_tests.rs`): `RamFs` under the adapter as the app mounts it (`Caching::Local`), as a local disk and as a network drive: 63 of 63 each. A local disk gets no `--share-prefix`. Exclusions can now be scoped `memfs:`, `sftp:` or `ram:`, and an unknown scope is refused. Every general exclusion was run against a RAM disk too: all still fail, for the same reasons; `create_backup_test` and `create_restore_test` pass only because, unelevated, they test nothing. So no `ram:` lines.
- **fsx 100,000** (`apps/drivemount/tests/ram_drive.rs`): on a RAM disk, 74 s (debug); on a mode 2 disk unmounted and mounted every 10,000, 76 s, each part going on from the image the last unmount saved (`exerciser::resume`, which checks the file first; each part has its own seed). `FSX_OPS`, `FSX_PART`, `FSX_SEED`.
- **FR-RAM-10's own case:** `a_full_4_gib_disk_gives_its_memory_back_within_a_second_of_the_unmount`: private memory and working set, 4,118 MiB with the disk full, 19 MiB as the unmount returned. The 1 GiB test now checks the working set too.
- **Fixed, found by the tests:**
  - **Free space never moved on a RAM disk** (Explorer and the *Used* line). The `winfsp` crate leaves `VolumeParams.Version` at 0, so WinFsp read the first version's fields only, and kept volume information as long as file details: for ever with `FileInfoTimeout` infinite. Setting `VolumeInfoTimeoutValid` alone did nothing. `volume.rs` now sets `Version`, the bit and 1 s for every drive, through a `transmute` to the raw struct (the crate has no setter; the newtype is one field, and `transmute` checks the sizes). Server drives had a second already, through `FileInfoTimeout`. The crate's other V1 setters were ignored the same way; nothing here used them.
  - **A write past a full RAM disk** went into Windows' cache and failed when written back ("Delayed Write Failed", PROGRESS M5-05). WinFsp grows a file for a cached write with a plain size change, not an allocation one; `Adapter::check_room` now refuses growth that does not fit, exactly for a size and with a unit of slack for an allocation (`RamFs` counts bytes). `a_write_up_to_the_free_space_goes_in_and_one_past_it_is_refused_at_once` checks both fixes.
- **Speed:** `docs/perf/ram-v1.md`, from `apps/drivemount/tests/perf_ram.rs` (new, `#[ignore]`d, release, about 10 minutes). Reads in cache match NTFS on C:; sequential writes 582 MiB/s against 1,525 and random reads 32k IOPS against 119k are slower; 100,000 small files 660/s as a local disk and 1,523/s as a network drive, as fast as NTFS. The size check is not why writes are slow (switched off: the same within noise); the likely costs are new memory's page faults and `FlushAndPurgeOnCleanup`. Left for 0.4.x. Added on 2026-12-21: writes each flushed (`FlushFileBuffers`), as databases and git do, are where a RAM disk wins: 4 KiB appends 6,745 flushes/s against 614 on one thread, 27,656 against 1,539 on 8; flushed small files 705 (local) and 1,495 (network) against 445/s.
- **Defender:** about 1.2 CPU-seconds over 13 GiB of images, saves as fast as in M5-07. Measured from MsMpEng's `Process` counter, which an unelevated user can read.
- **CI:** the `drives` job's winfsp-tests now include the two RAM runs; a new step runs `ram_drive.rs` with `--skip` for the 100,000-file rate test and both memory tests. `perf_ram.rs` is never run there.
- **Found on the way:** `link.exe` crashed twice (0xc0000005), once leaving fontdb's object unlinkable (LNK1318) until `cargo clean -p fontdb`.
- **Next:** H-15, then M5-10.

## 2026-12-20: M5-08 when mode 2 saves

**Status: done; M5-08 ticked, committed on `main` (not pushed). H-15 (a real sign-out, restart and forced shutdown with a mode 2 disk) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,526 passed, 224 ignored: the two new WinFsp tests) pass. `SAVES_RAM_IMAGES` is now true, so a mode 2 disk unmounts without the "contents will be lost" question.

- **`Saver`** (`drivemount-ram/src/saver.rs`): one per mounted mode 2 disk, shared by the unmount, the timer and *Save now*. A save takes the lock (a `tokio` mutex), takes the snapshot, and with `Saving::IfChanged` writes nothing when the change counter is where the image left it. The write, the status updates and the lock itself go to the blocking thread, so a caller that stops waiting (a cancelled future) leaves no half-done save for the next to run into; the next waits for it. The timer (`Saver::every`) stops when dropped, but never in the middle of a save. `save_reason` turns an `io::Error` into "there is not enough space on the disk" for E-RAM-SAVE. New dependency of `drivemount-ram`: `tracing` (already in the workspace).
- **`RamStatus`** is no longer `Copy`: it gained `saving`, `last_saved` (the loaded image's time, then each save's) and `save_failed`. `MountError` gained `SaveFailed { letter, reason }` and `NotSupported`. `MountBackend` gained `save_now` and `unmount_without_saving` (default `unmount_forced`).
- **Backend** (`RamDrive`): `unmount` saves if changed, stops the drive, then saves once more what changed while the first save was writing; a failed first save restarts the timer and refuses with `SaveFailed`. `unmount_forced` (Quit, sign-out) saves and goes whatever happens. `unmount_without_saving` is *Unmount anyway* and Delete.
- **Manager:** `save_now(id)` (answered while *Mounted*, `NotSupported` otherwise; the state does not change). `SaveFailed` from an unmount goes back to *Mounted*, as `FilesOpen` does. `force_unmount` and Delete now call `unmount_without_saving`; Shutdown calls `unmount_forced`. `shutdown_within(limit, saving)` waits for the profiles in `saving` without a limit and for the rest until the limit or the saves' end, whichever is later; `shutdown` is it with no limit.
- **Session end (OD-9):** the save holds up `WM_ENDSESSION`. Its handler now gets a `BlockReason` (`drivemount_win::events`), and `end_session` sets "Saving RAM disk R:" (or "…disks R: and S:") before the unmounts when a mode 2 disk is up, then calls `shutdown_within(4 s, those disks)`. Quit does the same with its 10 s (FR-APP-04). Windows reads the reason back in `the_session_end_can_say_why_it_waits` (`ShutdownBlockReasonQuery`).
- **Engine:** *Save now* goes to the manager; the result reaches the window as the disk's status. Each event sends the disk's latest status first, so a refused unmount is asked about with the failure's reason. *Last saved* of a disk that is not mounted is read from its image's header at start and after each unmount (`show_last_saved`).
- **Window:** one `MainUi::set_ram_status`. The row shows *Saving… 40%* with Unmount disabled; a failed save is the *Error* icon on a drive that stays up, with E-RAM-SAVE as its line ("R: could not be saved: {reason}. The image from 14:02 is kept. Free some space on D:, or choose another image folder."), and a toast when the failure starts (not when the timer fails again). A refused unmount asks "R: could not be saved: {reason}. Unmount anyway and lose the changes since 14:02?" ("…all its changes?" when never saved); *Unmount anyway* sends `ForceUnmount`. The page has *Last saved* and *Save now* (hidden while saving).
- **Decided here, in the spec now:** times are "14:02" today and "2026-12-19 14:02" on another day, on this PC's clock (`drivemount_win::clock::local`, `SystemTimeToTzSpecificLocalTime`); the spec named no format. The disk in E-RAM-SAVE's hint is the image folder's drive or share (`D:`, `\\nas\share`).
- **Not done, and named by no milestone:** deleting a disk's image files with its profile (FR-PROF-07, §6.5). Delete unmounts without saving, but the `.dmram` files stay. While Quit waits for a long save the window and tray are already gone.
- **Tests added:** `drivemount-ram` `tests/saver.rs` 7 and 1 unit; manager 7; `drivemount-win` `clock` 2, `events` 1; `app/system.rs` 1; engine 2; UI `tests/ram_saves.rs` 7; two WinFsp tests in `tests/ram_drive.rs` (ignored): both pass here, with M5-07's two.
- **Next:** H-15, then M5-09.

## 2026-12-19: M5-07 RAM disk image and snapshot (mode 2)

**Status: done; M5-07 ticked, merged into `main` (fast-forward, not pushed).** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,499 passed, 222 ignored: the two new WinFsp tests) pass. Nothing saves an image yet: the triggers, the timer and *Save now* are M5-08's, so `SAVES_RAM_IMAGES` stays false.

- **Format** (`drivemount-ram/src/image.rs`): ADR-0006's version 1, exactly: a 64-byte header with its own CRC32C, the tree (parents first, ids in order), the data as runs of at most a page with pages of zeros left out, and a 24-byte trailer with the length and the CRC32C of everything before it. `write_image` and `read_image` work over any `Write` and `Read`. The reader checks every id, parent, name, run (page-aligned, in order, within the size and the data count), the trailer's length and CRC, and that nothing follows it. It refuses a newer version or any flag, and an image whose header and tree hold more than the disk's size before reading its data (`ImageError::TooBig`). `read_image_info` reads only the header and tree, for the shrink rule (FR-RAM-11). New dependency: `crc32c` 0.6.9 (MIT OR Apache-2.0, hardware CRC; 4 GiB in 0.3 s here).
- **Files** (`drivemount-ram/src/files.rs`, `ImageFiles`): `<id>.dmram`, `.tmp` and `.bad`. A save writes the `.tmp` through a 4 MiB buffer, flushes, calls `sync_all` (`FlushFileBuffers`), then moves it over the image with `drivemount_win::files::replace` (`MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`; `rename` off Windows). On any error the `.tmp` goes and the old image stays byte for byte; a full disk is checked with a writer that fills up. The default folder is made at the first save. A chosen folder that is missing is `FolderMissing` (E-RAM-IMAGE), never an empty disk. `set_aside` is *Mount empty*'s rename to `.bad`. A child process killed while it saves (the test runs itself again with `DRIVEMOUNT_RAM_SAVE_CHILD`) leaves the previous image loading as it was.
- **Snapshot under the lock in microseconds:** M5-03's snapshot copied the tree under the lock, 25 ms with 100,000 entries. Persistent maps (`imbl`) were tried: 641 bytes per entry against the 512 that `ENTRY_COST` counts, and lookups 4 times slower. So instead `RamFs` keeps its nodes in chunks of 256 behind an `Arc` (copied on a change, as pages are), each node with its parent and name, and the directories' name indexes apart. A snapshot clones the list of chunks under the read lock and walks the tree outside it. With 100,101 entries: the lock held 7.6 µs median, 16 µs at most; the whole snapshot 13 ms, outside the lock; the longest write while snapshots were taken 458 µs. `Snapshot::held_lock_for` reports it, and `a_snapshot_of_100_000_entries_holds_the_lock_under_a_millisecond` checks it. M5-03's `ops ram` rows against `main` are within noise (random 4 KiB reads 1.10M/s on `main` against 0.93–1.09M/s; 8-thread reads 3.86M against 3.70–4.09M; writes, 1 MiB writes and creates the same or better).
- **Loading at mount** (`apps/drivemount/src/backend.rs`, `RamDrive`): the connector is now lazy (`RamConnector::install`), so the backend loads the image on a blocking thread in `mount`, during *Connecting*, sends the percentage as `RamStatus.loading`, and installs the file system once it is checked. *Cancel* drops the task, which stops the load at its next page. The manager publishes the backend's `RamStatus` as soon as the backend exists, so the engine follows it while connecting. The row shows *Loading… 40%* as its space text and bar (rows have no status line). E-RAM-IMAGE (damaged, newer, folder missing) and E-RAM-FULL get the §7.8 texts; damaged and newer offer *Mount empty* on the page, which sets the image aside and mounts. A mode 2 disk whose image folder is on a held letter is refused at mount.
- **Load speed:** the first reader made 8 GiB in 14.6 s, while reading the file alone took 1.8 s. Two causes: a page was read into a `Vec` and copied into its `Arc` (fixed: read into the `Arc`), and memory new to the process costs its page faults, 2.2 s per 4 GiB on this PC, zeroed or not. For loads of 64 MiB or more, two helper threads now make pages ahead of the reader (`Fresh`, a bounded channel), so the faults are paid in parallel. Pages are made by copying a static page of zeros: `iter::repeat_n(0, n).collect()` made the debug-build tests 12 times slower.
- **Times** (`cargo run --release -p drivemount-ram --example image -- <folder> 1 4 8`; Ryzen 9 5900X, Samsung 990 PRO NVMe, data that is not zeros, in 256 MiB files):

  | Size | Save | Load | Reading the file alone |
  |---|---|---|---|
  | 1 GiB | 0.80 s (1.25 GiB/s) | 0.47 s | 0.24 s |
  | 4 GiB | 2.78 s (1.44 GiB/s) | 1.74 s | 0.88 s |
  | 8 GiB | 5.01 s (1.60 GiB/s) | 4.35 s | 1.83 s |

  The save is timed from the snapshot to the replace, flush included, so it is the disk's write rate. The load reads a file Windows has just written, so it comes from its cache; a cold load adds what the disk takes to read it (M5-01: 8 GiB in about 3.4 s). The lock was held for 200–400 ns: the example's tree has only 33 entries.
- **Moving the image (FR-RAM-11):** Save moves `<id>.dmram` to a disk's new image folder before the file names it (`RamDisks::move_image`; `MoveFileExW` with `COPY_ALLOWED`, so across volumes too). A move that fails saves nothing ("Nothing was saved, as the disk's image could not be moved to the new folder."), and a file that cannot be written moves it back. The same folder written another way (case, a final `\`) moves nothing.
- **Decisions:** an image that cannot be read at all (an I/O error, not a failed check) is E-INTERNAL with no *Mount empty*, as the file may be fine; the spec named no case for it. `RamImageProblem::FolderMissing` carries no path (the image's folder is shown), which keeps `MountError` within its 64 bytes.
- **Tests added:** `tests/image.rs` 12, `tests/files.rs` 8, `src/files.rs` 2, `tests/snapshot.rs` 1, `tests/status.rs` 1 (`drivemount-ram`); `drivemount-win` `files.rs` 3; manager 3; backend 3; engine 2; UI 3, and cases in the shown-error and failed-save tables. Two WinFsp tests in `apps/drivemount/tests/ram_drive.rs` (ignored, like the rest of that file) pass: a mode 2 disk mounts with its image and not with a damaged one, and an image bigger than the disk does not mount. The 100,000-file test was not run again (it hung the PC twice in M5-05).
- **Left for later:** saving: the triggers, the timer, *Save now*, *Last saved* and E-RAM-SAVE (M5-08).
- **Next:** M5-08.

## 2026-12-14: M5-06 RAM disk UI

**Status: done; M5-06 ticked, committed on `main`. H-06 (the owner looks at the form, row and page) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,461 passed, 220 ignored as before) pass.

- **Form** (`ui/form.rs`, `ui/dialog.rs`, `dialog.slint`): *RAM disk* is the fourth segment. Size is a box and an MB/GB choice, with "This PC has 63.9 GB" under it (`profile::memory_text`, rounded to the nearest tenth). Persistence is a drop-down; its third choice shows a minutes box. Image folder has *Browse…*, and an empty box means the default folder, shown as the placeholder. *Advanced* holds only *Show as network drive* and its note. Host, login, *Test connection*, *Reconnect*, *Read-only* and Cache are gone for RAM.
  - A new disk starts at 1 GB, *None* and 30 minutes (the spec named no default; now §7.2 does). A disk opens in GB when its size is a whole number of GB.
  - A size typed with its unit ("4 GB", "512m", "2GiB") is split into the box and the choice.
  - The M5-04 stop-gap that kept a RAM profile's fields through the dialog is gone: `build` makes the RAM profile from the boxes.
- **Checks:** `form::check` now takes `Looked` (key files, image folders and the letters held), and gives `Surroundings` the PC's memory and the held letters. So a folder on a mounted drive's letter, or on a letter any profile prefers, is refused without looking. Other folders are probed off the UI thread (`probe_image_dir`, `Posted::FolderChecked`), as key files are, and Save waits for the answer (`Checked::pending_folder`).
  - A disk saved by a newer DriveMount in *Continuous* opens with no mode chosen and the box marked until one is chosen.
- **Loss warning and acknowledgement (FR-RAM-04):** the amber text under Persistence follows the mode, and adds "Saved every 30 minutes." with the timer (dropped while the minutes box is wrong). Save asks "Create RAM disk R:? …" [Create] for a new disk, or "Save changes to R:? …" [Save] for a change of mode, only when `needs_loss_acknowledged` says so (*None*, or *Save on unmount* without the timer, and a mode that differs from the saved one). With *Auto*, the name stands for the letter.
- **The card's height, again:** the size warning (above 50%) and the loss warning wrapped inside a `FormRow`, and the card, sized by its preferred height, cut *Advanced* off (as with M4-05's NFS note). They are now `Text`s of the card's own column, full width, which are measured right. `the_ram_card_holds_its_last_row_with_both_warnings` checks it with both showing. Putting the texts under the row in a padded `VerticalLayout` instead broke SMB's card.
- **Browse:** `drivemount_win::shell::pick_folder` (`IFileOpenDialog` with `FOS_PICKFOLDERS`) runs on its own thread from the engine (`UiCommand::PickImageFolder`), starting at the folder typed or the default one.
- **Row and page:** the row's tag is "RAM · 4 GB" (`ProfileItem.tag` is now a `String`). The page shows Size, Used ("1.2 GB of 4 GB" from the space readings the list already takes, only while mounted), Persistence, *Last saved*, Image folder ("… (default)"), Drive, *Shown as* and *Mount at start*.
  - Until M5-08 saves images (`SAVES_RAM_IMAGES`), *Last saved* reads "Never" in mode 2 and *Save now* is not shown. `UiCommand::SaveNow` exists, and the engine only logs it for now.
- **Screenshots** of `examples/main_window.rs` (which gained the "Scratch" RAM disk) at 100% and `SLINT_SCALE_FACTOR=1.5`, light and dark: the list, a new RAM form, the edit form closed and with *Advanced*, the page, and the page mounted. They are in the session's scratch folder, not kept. The example's mount gives no free space, so *Used* shows only in the window test.
- **Tests added:**
  - `form.rs`: 10 tests.
  - `tests/dialog.rs`: 7 tests, plus RAM in the card test.
  - `tests/ram.rs`: 3 tests (row tag; page lines, *Used* while mounted, and `can_save_now` following `SAVES_RAM_IMAGES`).
  - `list.rs` and `page.rs`: 1 each.
  - The rows are in TRACEABILITY under FR-RAM-01 to 04 and 08.
- **Noticed:** an incremental build hit a rustc panic (`setup_dep_graph`) once; `CARGO_INCREMENTAL=0` built fine.
- **Left for later:** *Save now* and *Last saved* with a time (M5-08); the user guide's RAM disk section (M5-10).
- **Next:** H-06 for this form, then M5-07 (image).

## 2026-12-14: M5-05 RAM disk backend and engine

**Status: done; M5-05 ticked, on branch `feat/m5-05-ram-backend` (not merged).** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,440 passed, 220 ignored: the 215 before and `ram_drive.rs`'s 5) pass, as do `drivemount-winfsp`'s ignored drive suites (`winfsp_tests`, `explorer`, `write_path`, `lifecycle`).

- **`RemoteFs::find_name`** (vfs): `FsResult<Result<Option<String>, NameError>>`, as `CachedFs`'s was; the default lists the directory and applies `resolve_name`. `CachedFs`'s inherent method became its override, `RamFs`'s too; `Arc`, `DeadlineFs` (as a `find_name` span) and `SessionFs` pass it on. A new contract case, `find_name`, holds every backend to it.
- **`ReadAhead::direct`**: no prefetch and no tasks, each read asks for what it needs (looping on short answers).
- **`RamStatus { holds_data }`** and `MountBackend::ram_status` (default `None`). `RamFs::status()` is a watch that changes only when `used` goes between 0 and more (a guard on the write lock compares an `AtomicBool`), so following it costs nothing per write. *Holds data* is `used > 0`: any entry, even an empty file or folder, or a removed file still open. `drivemount-ram` now depends on `tokio` (for `watch`).
- **`RamConnector`** (`drivemount-ram`): one `Arc<RamFs>` for the mount, `probe` → `Ok(0)`, `session_ended` never.
- **WinFsp:** `VolumeConfig.cache_ttl` became `caching: Caching::{Server { ttl }, Local}`, plus `network_drive`. `Local`: the stack is `DeadlineFs<SessionFs>` without `CachedFs` (`Stack` is now `dyn RemoteFs`), writes go straight to the file system (no write-behind task), reads use `ReadAhead::direct`, `statfs` is asked each time (not 30 s), `FileInfoTimeout` is `INFINITE`, and `FlushAndPurgeOnCleanup` is on (see *Two machine hangs*). Without `network_drive` there is no prefix and no `_LabelFromReg` (Explorer takes the volume label).
- **App:** the factory's `Protocol::Ram` gives a `RamDrive` (`WinFspBackend<RamConnector>` + status; `reconnect` does nothing, health stays `Ok`); file system `DM-RAM`. *Test connection* for a RAM profile says "a RAM disk has no connection to test" (the form will not offer it).
- **Manager:** `MountManager::ram_status(id)`, set before the *Mounted* event, cleared at *Disconnected*/*Connecting*/*Error*. The backend is dropped at unmount, which frees the memory.
- **Engine and window (FR-RAM-04, §7.4.4):** the engine follows each mounted RAM disk's status (`follow_ram`, at most one message per 100 ms) and calls `MainUi::set_ram_holds_data`. `ListState::losing_contents` decides; Unmount (row and tray), *Unmount all*, Quit and Delete ask as §7.4.4 says, listing letters "R:, S: and T:". Delete for a RAM profile no longer mentions a password.
- **Decided here, in the spec now:** until M5-07/M5-08 save images, a mode 2 disk loses its contents at unmount too, so it gets the same questions (`profile::SAVES_RAM_IMAGES`, `Persistence::loses_contents`); M5-08 sets the constant to true and the test `a_mode_2_disk_asks_only_while_images_are_not_saved` follows. Mode 2 disks mount empty until M5-07.
- **Through a real drive** (`apps/drivemount/tests/ram_drive.rs`, `--ignored`, debug build): fsx 10,000 operations in 6.7 s as a local disk and 4.9 s as a network drive; `GetDriveTypeW` 3 and 4; label and `DM-RAM` right; a 16 MiB disk reports 16 MiB and `ERROR_DISK_FULL` past it; 1 GiB written put private memory from 5 to 1,036 MiB, and it was back to 9 MiB as soon as the unmount returned. 100,000 1 KiB files in one folder at 508–551 files/s in every tenth (debug, 187 s), the kernel's non-paged pool up 13 MiB in all.
- **Two machine hangs, and what fixed them.** The 100,000-file test twice left Windows unstable (the second time a restart hung and needed the reset button; no bugcheck was logged). Each hard reset zeroed the files written in the minutes before, including this session's log, so work was redone from git and the log. The cause is M5-01's noted cost of the kernel cache: with `FileInfoTimeout` = `INFINITE`, each closed file stays open in WinFsp until Windows' cache lets it go, so 100,000 files stayed open in the kernel, and the System log had WinFsp "Delayed Write Failed" events for test files whose drive had stopped. Fixes: **`FlushAndPurgeOnCleanup` for `Caching::Local`** (Windows writes a file out and lets it go at its last close; random I/O within an open file is still cached; spec §5.8 and §5.11 updated), and **`OpenFiles`** (`drivemount-winfsp/src/open.rs`): open files by path in a `BTreeMap`, so a write looks only at its own path and a rename only at what is below it, rather than every open file. The test now prints each tenth as it ends and stops itself, unmounting first, if the non-paged pool grows by 512 MiB or less than 1 GiB is left; `RAM_FILES` makes it smaller.
- **Still logged:** writing past a full disk (`a_full_disk_says_so_and_explorer_sees_its_size`) leaves one "Delayed Write Failed" event: the cached write was taken and only its flush is refused. The program does get `ERROR_DISK_FULL` at the flush. Refusing it at the write itself would mean taking WinFsp's allocation-size requests to `RamFs`; left for M5-09.
- **Left for later:** the full-disk write above (M5-09); `RamStatus`'s size, used, progress and last save (M5-06 to M5-08); the full 4 GiB memory check (M5-09).
- **Next:** M5-06 (UI) or M5-07 (image), once this is merged.

## 2026-12-13: M5-04 RAM disk profile and configuration

**Status: done; M5-04 ticked, on branch `feat/m5-04-ram-profile` (not merged).** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny`, the SPDX check and `cargo test --workspace` (1,419 passed, 215 ignored as before) pass.

- **Model:** `Protocol::Ram(RamProfile { size_mib, persistence, image_dir, network_drive })` with `Persistence::{None, Snapshot { every_mins: Option<u32> }, Continuous { delay_ms }}`. `image_dir` is `Option<PathBuf>` (`None` = the default folder, `default_image_dir`/`image_dir_or_default`). A RAM profile's `read_only` and `auto_reconnect` are always false (`Profile::new` sets that); the record has no keys for them.
- **Rules** (`profile/validate/ram.rs`): size 16 MiB to 80% of physical memory (`max_ram_mib`, rounded down to a MiB), warning above 50% (`Validation::size_warning`, only when the size is allowed), not below what the saved image holds; timer 5–1440; continuous refused (`ContinuousNotYet`); image folder a full path of a drive or share, not `\\?\`/`\\.\`, not on a letter any profile prefers (its own included) or any drive holds, not under `\\drivemount\`, and only then probed (exists, a temp file can be made). Messages are spec §7.3's; `{max}` is shown rounded down ("12.7 GB"), what an image holds rounded up.
- **`Surroundings`** replaces `validate_profile`'s key reader: key reader, folder probe, physical memory, the image's size and the held letters. `Surroundings::keys_only` is what loading uses (no folder looked at, as with key files). `Config::invalid_profiles` now takes the physical memory, so a disk copied from a bigger PC is marked and the actor refuses to mount it.
- **Manager:** `ManagerParts.ram: Arc<dyn RamDisks>` (`physical_memory`, `image_used`). Save checks the folder against `allocator.held()` and the image of the *saved* profile. Size, persistence, folder and *Show as network drive* are in the protocol, so FR-PROF-08's lock already covers them (FR-RAM-11). RAM profiles keep no secret.
- **Config:** `RamRecord` with spec §6.1's keys in its order; `save_every_mins` (0 = no timer) and `save_delay_ms` (M6's, default 1000) stay in the file while another mode is chosen, as `key_path` does. Spec §6.1 now says so. `SaveError::PathNotText`'s text no longer says "key file".
- **Windows:** `drivemount_win::memory::physical()` (`GlobalMemoryStatusEx`). The app's `SystemRamDisks::image_used` returns `None` until M5-07 can read an image.
- **App, until M5-05/06:** a RAM profile (only from a hand-edited file) lists as "RAM" with its size; mounting it fails with E-INTERNAL "this DriveMount cannot mount RAM disks yet"; the dialog changes only its name, letter and *Mount on start* and keeps the rest. The form's check passes the PC's memory but takes image folders as there (M5-06 probes them off the UI thread, as key files are).
- **v0.3.0 reading a RAM profile** (the plan's "older DriveMount" check), done once in a scratch worktree of tag `v0.3.0` with a throw-away test: the file loads writable, the SFTP profile is usable, the RAM profile is listed as unreadable, and after a Save its entry has every key and value it had (written in sorted key order, as v0.3.0 writes any unreadable entry). The worktree and test were deleted afterwards.
- **Left for later:** moving `<id>.dmram` when the folder changes and deleting images with the profile (M5-07/M5-08, spec §6.5); the form's boxes and parsing of "4 GB" (M5-06).
- **Next:** M5-05 (backend) once M5-03 and this are merged, or M5-07 (image).

## 2026-12-12: M5-03 `RamFs` (crate `drivemount-ram`)

**Status: done; M5-03 ticked, on branch `feat/m5-03-ramfs` (not merged).** `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny` and the SPDX check pass; `cargo test -p drivemount-ram` runs 42 tests in about 30 s (debug). The M5-01 speed rows through a drive hold (see *Through a drive*), after two fixes the drive run found.

- **Shape:** an inode table (`HashMap<Ino, Node>`) and a handle table under **one `RwLock`**: reads, `stat`, listings, `find_name` and snapshots share it. A removed file lives on while a handle is open, and keeps its data counted. Each directory keeps a `HashMap<Arc<str>, Ino>` and a `NameIndex` (from `drivemount-vfs`). Node and handle ids hash with a multiply, not SipHash.
- **Pages:** 64 KiB `Arc<[u8]>`, each only as long as the last byte written to it; holes and a page's tail read as zero. Page 0 sits apart from the `Arc<BTreeMap>` of the others, so a small file needs no map (that halved a 1 KiB file's overhead). Writes copy a page shared with a snapshot (`Arc::make_mut`), and the first write to a file after a snapshot copies its map of pointers once (~50 B per page).
- **Limit:** data bytes + `ENTRY_COST` (512) + name bytes per entry. Measured: ~340 B of bookkeeping per entry; 100,000 empty files 33 MiB on the heap (50 MiB counted), 100,000 1 KiB files 132 MiB (148 MiB counted). `tests/memory.rs` (counting allocator) fails if the count drops below the heap. A rename to a longer name can fail with `NoSpace`; replacing a target frees its space first.
- **Change counter:** `RamFs::changes()`; only real changes count (a `set_attr` to the same values does not, nor failed calls). `Snapshot::changes()` is the count at the snapshot.
- **Snapshot:** `RamFs::snapshot()` gives the entries in ADR-0006's tree order (root first, parent before child, id = index) with attributes and page runs; `RamFs::from_snapshot` rebuilds a file system (for M5-07's loader, and the tests). 100,100 entries: 25 ms in release, under the lock (shared). **M5-07 wants under 1 ms**: that will need the tree to be shared copy-on-write too, or the snapshot to be taken in pieces.
- **`find_name`** is an inherent async method with `CachedFs::find_name`'s signature; M5-05 adds it to `RemoteFs`. 100,000 creates with a lookup each: 0.37 s in release.
- **Capabilities:** `fsync` false (a flush has nothing to do until M6), `max_read`/`max_write` 16 MiB (any size works; the contract's `sizes` case makes files of `2 * max_write + 1`, so not `u32::MAX`).
- **Tests:** `contract.rs` (`run_all` with 2 GiB; afterwards `used() == 0`), `limit.rs`, `memory.rs`, `snapshot.rs` (4 writers, 2 s of snapshots: no torn write, counters consistent, kept snapshots unchanged afterwards, `from_snapshot` round trip), `names.rs` (incl. a proptest against `resolve_name` over the listing), `model.rs` (proptest: random calls give `MemFs`'s results and tree, and `used` equals entries + data). Ran the proptests with 5,000 cases once.
- **Speed, in process** (`cargo run --release -p drivemount-ram --example ops -- ram`, then `-- mem`: one file system per process, as the second one run in a process inherits the first's freed heap and runs up to half as fast). 8 threads unless noted, `MemFs` → `RamFs`: random 4 KiB reads 3.1 M/s → 4.0 M/s; 1 MiB writes to new files 3.0 → 3.7 GiB/s; creating 100,000 1 KiB files, 1 thread, 30k/s → 247k/s, 8 threads 37k/s → 122k/s; random 4 KiB writes 3.2 M/s → 0.5 M/s, as they all take the one lock (`MemFs` has one per file; on 1 thread both do about 1–1.5 M/s). Through a drive that ceiling does not show (below).
- **Through a drive** (`spikes/m5-01-ram`, `./bench.sh "--lock ram|global" "--small 16000"`, Q: as a local disk; with the kernel cache on too, `SPIKE_FILE_INFO_TIMEOUT=4294967295`). The first runs found two rows behind `MemFs`, both fixed:
  - **8 threads writing 1 MiB blocks: 20% slower** (1,205–1,250 against 1,512–1,847 MiB/s; with the kernel cache 2,400 against 2,827–3,217). Every write allocated and filled its pages under the exclusive lock, so writers queued: in process, 8 threads wrote no faster than 1 (2 GiB/s). Now `pages::Staged` copies the parts of a write that start a page and are at least 16 KiB into new pages before the lock; under it they are swapped in, and the pages they replace are freed after it. After: 1,778 MiB/s, and 3,139–5,006 with the kernel cache.
  - **Listing, with the kernel cache on: 20% slower on 1 thread, up to 45% on 8.** `read_dir` gave entries in hash order and WinFsp's directory buffer sorts them; now `read_dir` sorts them by name, as `MemFs` does. After: 279–301k files/s on 1 thread (`MemFs` 309–310k), 477–484k on 8 threads (376–540k).
  - Every other row is within the noise, which is ±10% with the kernel cache off and far more with it on (two `MemFs` runs gave 1,160 and 2,373 MiB/s for 1-thread 1 MiB writes). Kernel cache off, `RamFs` (after the fixes) against `MemFs`'s three runs: random 4 KiB reads 8 threads 73k (70–72k IOPS), random writes 8 threads 91k (90–104k), creating 16,000 files with 8 threads 1,998/s (1,725–1,946), deleting 3,369/s (2,850–3,005). Raw outputs were in the session's scratch folder, not kept.
- **Next:** the owner merges `feat/m5-03-ramfs`; then M5-04 (independent) or M5-05 and M5-07, which build on this crate. The M5-01 process that held R: is gone (the dev machine was rebooted).

## 2026-12-12: M5-02 spec changes and ADR-0006 (RAM disk)

**Status: done; M5-02 ticked. The owner approved it (H-14) the same day, including the choices below, and it is merged into main.** [SPECIFICATION.md](SPECIFICATION.md) is Draft 3; [ADR-0006](adr/0006-ram-disk-persistence.md) is *Accepted*. No code changed.

- **Spec:** §1.2 adds M5/M6 and the releases (0.3.0 as shipped, 0.4.0, 0.4.x, then 1.0.0 signed with RAM disks, OD-6); new §3.11 FR-RAM-01 to 12; FR-APP-04/05 per OD-9 (a mode 2 save holds shutdown up; the 5 s apply to the other drives); new §5.11 (RamFs, no `CachedFs`, kernel cache `INFINITE`, local disk without a volume GUID, saving and loading); §6.1 `protocol = "ram"`, new §6.5 images; §7.2 form and loss warnings, §7.3 rules, new §7.4.4 questions, §7.8 E-RAM-FULL, E-RAM-IMAGE, E-RAM-SAVE; and the lines these touch (FR-PROF-06/07/08, FR-MNT-05/07/09, FR-NOT-01, NFR-PERF-04, NFR-REL-04, NFR-MAINT-03, §5.3–5.8, §8, §9, §10, §11, §12).
- **ADR-0006:** the three modes; image format v1 (64-byte header with its own CRC32C, tree, data runs without zero pages, trailer with the file's CRC32C); atomic replace; why continuous mode appends a log to a checkpoint rather than rewriting the image. The log's record format stays for M6-01.
- **Choices the plan did not make, approved with the rest at H-14:**
  - RAM drives also skip **write-behind** (the plan named `CachedFs` and read-ahead only);
  - deleting a profile deletes its **image files**; *Remove my settings* at uninstall deletes images in the default folder; changing the folder **moves** the image on Save;
  - a chosen image folder that is **missing at mount refuses the mount** (E-RAM-IMAGE), so a removed USB disk cannot lead to an empty disk overwriting the image;
  - the image folder may not be on a letter that **any** profile holds or prefers, SMB included, which is broader than "a drive DriveMount serves";
  - **E-RAM-FULL** is only for an image bigger than the size; a disk filling while mounted gives programs *disk full* and nothing else;
  - at Quit, mode 2 saves run **before** the event loop ends, and §5.3's 10 s count from then; a failed save leaves the drive mounted with the *Error* icon;
  - `MountBackend` gains `save_now` and `ram_status`, and `unmount` may refuse with `SaveFailed` (as SMB's `FilesOpen`); `unmount_forced` still tries the save;
  - the timer starts at 30 minutes in the form.
- **For M5-06:** the WinFsp banner and settings line now say "SSH, NFS and RAM drives" (`main_window.slint`, `settings_page.slint`, `ui/tests.rs`, USER_GUIDE).
- **Folded in, same day:** RAMDISK_PLAN.md is now [IMPLEMENTATION_PLAN.md §8a](IMPLEMENTATION_PLAN.md) (Draft 3). The plan's own tables gained H-14 to H-19, G6 and G7, the M5/M6 timing and critical path, a 0.4.0/0.4.x checklist (§9.5), an FR-RAM traceability row and the RAM risks; RAMDISK_PLAN.md is a pointer. G5 (v1.0.0) now follows G6 and G7 (OD-6).
- **Next:** M5-03 (`RamFs`) and M5-04 (profile and config); they touch different crates and can run in parallel.

## 2026-12-12: M5-01 spike (RAM disk)

**Status: done; M5-01 ticked. The owner decided OD-7 again and confirmed OD-10 the same day.** [spikes/m5-01-ram.md](spikes/m5-01-ram.md); code in `spikes/m5-01-ram/` (a copy of `drivemount-winfsp` with an optional prefix, `MemFs` with per-file locks, benchmarks, paging and save tools).

- **OD-7 goes back to the owner.** A local disk mounts unelevated (Fixed, "RAM spike (R:)", TEMP works for cargo, msiexec and the WiX bundle, a kill removes the letter in 163 ms). But it has no volume GUID: `GetFinalPathNameByHandleW` (DOS names) fails with 1005, so Rust's `canonicalize` and strict `realpath` fail and cargo warns; the mount manager (`\\.\R:`) needs admin (0xC0000022). Closing a written file costs ~1.1 ms against 85 µs as a network drive (likely Defender), so small files are ~3× slower. **Decided:** local disk by default, *Show as network drive* under *Advanced* (in M5-04/05/06; the user guide names the limits).
- **Speed:** one lock and per-file locks are equal (keep one lock). `CachedFs`'s name indexes (20,000 names in all) make big folders quadratic: 100,000 files never finished. With WinFsp's kernel cache (`FileInfoTimeout` = `INFINITE`) random I/O is 6× faster, close to NTFS; without it the RAM disk is slower than the NVMe disk. M5-03/M5-05: `RamFs` resolves names itself, no `CachedFs`, kernel cache on.
- **Paging (owner freed the PC):** with 34 GiB of pressure leaving 0.6 GiB available for 2 minutes, an idle 16 GiB RAM disk stayed 100% resident, unlocked and locked alike; Windows trimmed other processes. Harder pressure would have needed the commit limit raised, so it was not tried. `VirtualLock` works unelevated after `SetProcessWorkingSetSize`. **OD-10 confirmed: no locking.**
- **Saving:** 8 GiB in ~4 s on NVMe, ~390 MiB/s on SATA (1.5 GiB fits the 4 s sign-out budget there).
- **Gotcha:** a process that writes to its own WinFsp drive cannot be killed; R: from the spike's first run stayed registered to a terminating process, and every new Windows PowerShell hangs at "InitializeDefaultDrives" until it goes (a reboot clears it). Image folders must not be on DriveMount's own drives.
- **Left behind:** empty folders `C:\m5bench` and `D:\m5-01-save`.
- **Next:** M5-02 (spec changes and ADR-0006), now including §5.8's `FileInfoTimeout` for RAM disks, the image-folder rule and *Show as network drive*.

## 2026-12-11: RAM disk plan (M5, M6)

**Status: planned, nothing built. Not committed.** [RAMDISK_PLAN.md](RAMDISK_PLAN.md) adds RAM disks with three persistence modes: none and save-on-unmount (with an optional timer) in M5, continuous in M6.

- **Owner's decisions (OD-6 to OD-12):** work starts now, before v1.0.0; M5 ships as 0.4.0 and M6 in a later 0.4.x, unsigned. RAM disks mount as a local disk, not a network drive. The image folder can be chosen per disk, with a default. A mode 2 save may hold shutdown up, and creating a RAM disk warns what its mode can lose. Size warning above 50% of physical RAM, hard limit at 80%. Continuous mode: 1 s delay and 256 MiB unsaved, under *Advanced*. A corrupt image refuses the mount and offers *Mount empty*.
- **Open:** whether an unelevated process can mount a local disk (if not, OD-7 goes back to the owner), and whether the RAM disk's memory can be kept out of the page file. Both are M5-01.
- **Spec not changed yet:** §1.2 lists what may not be added without changing it, so M5-02 updates it (and v1.0.0's scope) before code lands.
- **Next:** M5-01 spike. Its paging test fills most of the PC's memory for a few minutes, so ask the owner before running it.

## 2026-11-18: v0.3.0 unsigned pre-release

**Status: workspace bumped to 0.3.0 (`Cargo.toml` and the workspace's own entries in `Cargo.lock`), committed and tagged `v0.3.0`; the release workflow drafts an unsigned pre-release for the owner to check and publish.** Adds NFS (M4) and the version resource in `drivemount.exe` since 0.2.0. `cargo check --workspace` passes; the full test suite, the installer and the signed build were not re-run for this tag.

## 2026-11-18: H-10 prerequisite: version resource in `drivemount.exe`

**Status: done locally, not committed. The rest of H-10 (the SignPath Foundation application, project setup, the repository's secret and variables) is the owner's.**

- **Why:** SignPath Foundation asks that the product name and version are set and the same in every build (the M2-11 note below); the exe had no version resource.
- **Added:** build dependency `winresource` 0.1.34 (MIT, default features off, so it pulls in only `version_check`). `apps/drivemount/build.rs` writes a `VERSIONINFO` with ProductName and FileDescription *DriveMount*, FileVersion and ProductVersion from Cargo (now 0.2.0 / 0.2.0.0), OriginalFilename `drivemount.exe`, InternalName, CompanyName *DriveMount*, LegalCopyright `GPL-3.0-or-later` and the repository URL in Comments. `compile_for("drivemount")`, so only the shipped binary gets it, not tests or examples. Needs `rc.exe` from the Windows SDK (on `windows-latest` and here). cargo-about skips build dependencies, so THIRD-PARTY-LICENSES does not change.
- **Checked:** the release exe's `VersionInfo` shows every field; `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny check` and `cargo test -p drivemount` (291 passed) pass.
- **Not checked:** the MSI and setup exe built with it, and the upgrade from 0.2.0, where `drivemount.exe` was unversioned (MSI's rules replace an unversioned file with a versioned one, so it should be fine). The exe still has no icon of its own; the shortcut uses `DriveMount.ico`.
- **Next:** the owner's SignPath steps (application, project, `test-signing` and `release-signing` policies, CI user, artifact configuration, GitHub secret and variables); then a run of the release workflow by hand.

## 2026-11-18: H-11 done on 0.2.0

**Status: done.** The owner installed, upgraded and uninstalled 0.2.0 on a clean Windows 11 Pro machine and reported no issues (no per-item notes kept). TRACEABILITY's PLAT-01, PLAT-02 and NFR-LIC-03 no longer say "H-11 skipped". For v1.0.0 the §9.4 installer item still has to be run on the signed build, including the upgrade from 0.2.0. Remaining before M4-07: H-10 (SignPath), M2-11's test signing, and the rest of §9.4.

## 2026-11-18: H-13 done, M4-06 closed

**Status: done.** The owner ran the `docs/lab/nfs-v1.0.md` §2 matrix on Windows 10 Home against Ubuntu 26.04 with `nfs-kernel-server` and reported no issues (all 15 rows ✓; no per-row notes). Synology and TrueNAS were not tested, so fragmented RPC replies (the §2 warning) are untested against them. CI's `nfs` job still has not run on a real runner (S-05). **Next:** M4-07, needing H-10 (SignPath), H-11 (clean Windows 11 install) and the §9.4 checklist.

## 2026-11-17: M4-06 NFS tests

**Status: automated part done on branch `feat/m4-06-nfs-tests`; H-13 (the owner's real-server matrix) is still to do, so M4-06 is not ticked.** CI job `nfs` runs `drivemount-nfs`'s ignored suites on Linux; `fsx` runs on an NFS drive; the owner's matrix is [lab/nfs-v1.0.md](lab/nfs-v1.0.md). `fmt`, `clippy --workspace --all-targets -D warnings` and the SPDX check pass.

- **CI job `nfs` (`ubuntu-latest`):** `modprobe nfsd` (falling back to `linux-modules-extra`), stops any host `rpcbind`, sets `net.ipv4.ip_unprivileged_port_start=0` so the tests bind reserved ports without root (FR-NFS-03), starts only the `nfs` service and runs `cargo test -p drivemount-nfs -- --ignored --test-threads=1` at `localhost`. The `integration` job now starts every service but `nfs`. **Not run on GitHub yet** (nothing pushed): whether the runner's kernel has `nfsd` is the open question; the job prints knfsd's log on failure.
- **Run the CI way locally:** built in `rust:1.99.1`, run as uid 1000 on the WSL VM's network with the Docker socket and the sysctl at 0: connector 6/6 (restart test included) in 21.7 s, `nfsfs` 6/6 in 3.9 s.
- **`connector.rs`:** the restart test's `in_container` runs `docker exec` on Linux and `wsl --exec docker exec` on Windows (was plain `wsl docker exec`). Windows: 6/6 again, 22.3 s.
- **`nfs` service:** a health check (`rpcinfo -T tcp localhost mountd 3` and `nfs 3`), so `up --wait` waits for knfsd itself; before, CI's `integration` job called the container healthy whether knfsd had started or not. The entrypoint's `stop` used `pkill`, which the image lacks; it now kills by `pidof`.
- **`fsx` on NFS (NFR-REL-01):** `fsx_over_knfsd_loses_nothing` in `apps/drivemount/tests/nfs_drive.rs`, the M2-09 test for knfsd: a drive through the manager and real factory, the `secure` export from a reserved port, the server's file hashed in the container every 1,024 operations and at the end, then read through a new session. 10,000 operations in 14.7 s, 100,000 in 144 s (seed `0x5eed0ff5`; over OpenSSH M2-09 took 386 s), and 10,000 with seed `0x12345678` in 15.2 s. The other 3 `nfs_drive.rs` tests pass again.
- **H-13:** `docs/lab/nfs-v1.0.md` §2, 15 rows for knfsd, Synology and TrueNAS on Windows 10 Home, with what to look for if a server sends fragmented replies (`nfs3_client` refuses them; knfsd never sends them).
- **Not done:** NFR-PERF end to end over NFS (spike M4-01 §4 said M4-06; the matrix's row 6 notes the 1 GiB times, but no `docs/perf` run); a silent outage (netem) through a drive.
- **Next:** push so CI's `nfs` job runs; the owner's H-13; then M4-07.

## 2026-11-17: M4-05 NFS profile, config and UI

**Status: done. The owner confirmed the form at H-06 on 2026-11-17, after the note fix below.** `Protocol::Nfs(NfsProfile)` in `drivemount-core`, its rules, paste and config record; the factory makes a WinFsp drive over M4-04's `NfsConnector`; the Add/Edit page, connection page and list row show NFS. FR-NFS-01's criterion passes through the manager and the real factory against knfsd: `apps/drivemount/tests/nfs_drive.rs` (`#[ignore]`, `DRIVEMOUNT_TEST_HOST` = the WSL VM's IP, 3 tests: fixed ports with `rpcbind` stopped and files owned 1234:5678 by `stat` on the server; *Test connection* good / E-NFS-ACCESS / E-HOST-UNREACHABLE with the port; a read-only drive). `fmt`, `clippy --workspace --all-targets -D warnings` and the core and app tests pass.

- **Model:** `NfsProfile { server, export, uid, gid, nfs_port: Option<u16>, mount_port: Option<u16>, reserved_port, cache_ttl_secs }`, `NfsProfile::new` with UID/GID 1000, the portmapper and a reserved port. **No NFS version field** although FR-NFS-01 lists one: v3 is the only version, so it would be a box with one value. A later version adds a `version` key, which this version keeps as an unknown key. No keep-alive either: the drive probes with NFS `NULL`. `cache_ttl_secs` is in Advanced, as for SSH, and is also the handle TTL (spec §5.10).
- **Config (§6.1):** `protocol = "nfs"` with `server`, `export` required; `uid`/`gid` default 1000, `nfs_port`/`mount_port` 0 = portmapper, `reserved_port` true. `schema_version` stays 1 (additive). A profile changing protocol to or from NFS keeps only its unknown keys. The test that used `protocol = "nfs"` as "a later milestone's" entry now uses `webdav`.
- **Rules (§7.3):** Server is the Host rule with IPv6 allowed (message "Enter a server name or IP address"); Export absolute, ≤ 1024 bytes, no `.`/`..`/NUL; UID/GID 0–4294967295; ports empty/0 or 1–65535. Pasting `server:/export`, `[v6]:/export` or `nfs://server[:port]/export` into Server splits it (`profile::parse_pasted_export`).
- **Secrets:** an NFS profile may keep none; Save deletes anything left under its id (as for *Ask each time*).
- **Factory:** `backend::nfs_profile` turns the saved profile into the connector's; `create` gives `WinFspBackend<NfsConnector>` with 8 connections and `DM-NFS`; `test` connects with one connection and probes. A shared `volume_config` builds the WinFsp settings for SFTP and NFS.
- **UI:** the NFS segment; Server (shared with SMB), Export, UID + GID with the AUTH_SYS note; Advanced: NFS port, Mount port ("Portmapper" placeholder), *Use reserved source port*, Reconnect, Read-only, Cache. The connection page lists UID / GID, Export, the ports and *Reserved port*, and no user, login or keep-alive. Row tag "NFS", address `server:/export`. NFS rows need WinFsp, as SSH rows do. The WinFsp banner and Settings line now say "SSH and NFS drives"; About, README and the user guide list NFS (v3).
- **H-06 finding (owner, 2026-11-17):** the AUTH_SYS note wrapped to two lines, and the card, sized by its preferred height, counts wrapped text in a nested layout as one line, so Advanced sat across the card's bottom edge and Cache was cut off. The note is now short enough for one line, as spec §8.4 asks; `ui/tests/dialog.rs` `the_card_holds_its_last_row_for_each_protocol` checks each protocol, with Advanced closed and open, and failed with the old note (451 against 447).
- **Test gotcha:** `wsl docker exec … sh -c '$(…)'` expands `$(…)` in the VM's shell, not the container's; `nfs_drive.rs` uses `wsl --exec`. The container has `pidof` but no `pgrep`/`pkill` (so the entrypoint's `stop` never kills `rpc.mountd`/`rpcbind`). `rpcbind -w` brings back the registrations after the test stops it.
- **Not done:** Windows' own NFS client (Pro editions) is not looked at; a profile with a `secure` export and *Use reserved source port* off fails with E-NFS-ACCESS, which says to turn it on. `drivemount_exe` / `mount_one` example not tried with an NFS profile (the factory is the same path).
- **Next:** M4-06 (Linux CI with an NFS container, `fsx` on an NFS mount, the owner's server matrix on Windows 10 Home).

## 2026-11-16: M4-04 `NfsConnector`

**Status: done; committed on `main`.** `drivemount_nfs::NfsConnector` (`src/connector.rs`), with `NfsProfile` for what it needs from a profile. Against knfsd (`tests/connector.rs`, `#[ignore]`, `DRIVEMOUNT_TEST_HOST` = the WSL VM's IP, `--test-threads=1`): FR-NFS-03 (the `secure` export mounts from a reserved port, and refuses MOUNT without one), FR-NFS-04 (a 40 MiB copy across a 10 s knfsd restart, 22 s; bytes match), FR-NFS-05 (the `denied` export and a missing one are E-NFS-ACCESS), and fixed ports. 8 new connector unit tests (one Windows-only), 2 for kept writes, 2 new `SessionFs` tests. The M4-03 knfsd suite still passes. `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny check` and the SPDX/secret checks pass.

- **Reconnect without reopening (FR-NFS-04):** the connector keeps a `Weak` to the `NfsFs` it handed out. On a reconnect it asks the portmapper again, drops the pool's idle connections, GETATTRs the root handle and gives back the **same** `Arc`. `SessionFs` now tells sessions apart by `since` (the generation a file system first came in) rather than by generation, so the same `Arc` keeps every handle. Only a stale root mounts again (new `NfsFs`, handles reopened by path).
- **Changed from M4-03: uncommitted writes are kept and sent again.** The restart test showed knfsd's write verifier changes on restart, so M4-03's "the flush fails" made FR-NFS-04's copy fail at close. Now each open file keeps what it wrote until a COMMIT with the same verifier covers it, sends it all again if the verifier changed (up to 3 times), and a write sends COMMIT itself at 32 MiB uncommitted to bound the memory. Seen in the test: one resend of 32 MiB.
- **Pool:** a call's retry after a broken connection dials a new one instead of taking another idle one (after an outage they are all dead).
- **Errors:** `ConnectError::NfsAccess { export }` (E-NFS-ACCESS) with the §7.8 text and hint in `ui/errors.rs`/`texts.slint`; not in the stop-retrying list. Refused/unreachable ports are E-HOST-UNREACHABLE with the port; the last failed dial of the pool is kept so FSINFO's `ConnectionLost` can say which. Spec §5.5 and §5.10 updated.
- **Test fake changed:** `TestConnector` in `drivemount-winfsp/tests/lifecycle.rs` handed out one `Arc` on every connect, which now means "the same session came back"; it wraps it in a new `Arc` each time, as SFTP's connector makes a new `SftpFs`.
- **Flaky:** `app::engine::tests::each_change_is_saved_at_once_and_in_use_before` failed twice in a full `cargo test --workspace` run (its 10 s `PATIENCE` ran out under load) and passes alone and in `cargo test -p drivemount --lib`. It touches nothing M4-04 changed; not checked on the commit before.
- **Found:** WSL forwards `localhost:111` to the knfsd container, so "nothing listens on 111 here" is not true on the dev machine.
- **Open:** a file closed while the connection is down is not closed on the `NfsFs` (its entry stays until the drive goes). The `info!` lines of a reconnect run on another task and don't show in the restart test's log. Not tested: a silent outage (netem) and a stale root after the export is made again.
- **Next:** M4-05 (done, above).

## 2026-11-16: M4-03 `NfsFs`

**Status: done; committed on `main`.** `drivemount_nfs::NfsFs` (`src/fs.rs`) over a connection pool (`src/pool.rs`). `contract::run_all` passes against knfsd's `insecure` export in 9 s, the 1 GiB case included (`tests/nfsfs.rs`, `#[ignore]`, `DRIVEMOUNT_TEST_HOST` = the WSL VM's IP). 5 more tests there: UID/GID ownership (FR-NFS-01), symbolic links, a file another client replaced, an open file another client removed, the `ro` export. 20 new unit tests, 7 of them the pool against a fake RPC server. `fmt`, `clippy --workspace --all-targets -D warnings`, `cargo deny check` and the SPDX/secret checks pass.

- **Shape:** `NfsFs::new(dialer, root_handle, NfsOptions)` sends FSINFO for the transfer sizes (`min(rtmax, 1 MiB)`, `min(wtmax, 1 MiB)`; 1 MiB on knfsd). `Dialer` gives a connected `TcpStream`: M4-04's connector binds the reserved port and does MOUNT; the tests connect from any port and MOUNT by hand. `NfsOptions` holds the identity, the export path (for absolute symlink targets), the pool size (8), the call deadline and the handle TTL.
- **Pool:** up to N connections, opened when a call finds none free. A connection is put back only after a clean reply or a reusable RPC error, so a timed-out or cancelled call drops it. Calls build their arguments from owned values, so one can go again on a new connection.
- **Found in `nfs3_client`:** `async_read_exact` loops while a read returns 0 bytes, so a connection the server closed spins until the deadline instead of failing. `pool::Stream` turns end of file into `UnexpectedEof`. Worth reporting upstream.
- **Decided (spike M4-01 §8, item 5):** calls that are safe to repeat (GETATTR, LOOKUP, ACCESS, READ, WRITE, SETATTR, COMMIT, READDIRPLUS, FSSTAT) go again once on a new connection after an I/O error, so knfsd closing an idle connection fails nothing. CREATE, MKDIR, REMOVE, RMDIR and RENAME do not: they give `ConnectionLost`, which `SessionFs` does not repeat either. A timeout is not retried here.
- **Open:** ACCESS decides whether a file may be opened for reading or writing (knfsd lets an owner write to its own read-only file); the handle's access is enforced locally. Truncating dispositions SETATTR the size to 0 after that check.
- **Writes:** `UNSTABLE`, in `max_write` chunks sent at once, each repeated for whatever the server did not take. Flush and close send COMMIT when something is uncommitted. A changed write verifier (the server restarted) fails that flush or close; the data is not kept to send again. A restart test is M4-04/M4-06's.
- **New files 644, directories 755:** knfsd gives mode 000 to a CREATE without a mode, and has no umask of its own. Spec §5.6 and §5.10 say so.
- **Symbolic links (M4-02's open question):** a link at the end of a path is followed (stat, open, read_dir, set_attr by path) when the target is relative or absolute inside the export, up to 8 links; anything else is `NotFound`. A link in the middle of a path is not followed (`PathNotFound`).
- **Other choices:** a rename without replace looks the target up first (not atomic); READDIRPLUS restarts on `NFS3ERR_BAD_COOKIE` up to 3 times and fills the handle cache; non-UTF-8 names are left out of listings; an open file whose handle went stale is `NotFound`; `JUKEBOX` and other statuses are `Other`.
- **Not done here:** the reserved-port dialer, portmapper, MOUNT, reconnect and E-NFS-ACCESS (M4-04); fragmented replies (M4-06's server matrix).
- **Next:** M4-04 (done, above).

## 2026-11-16: M4-02 path → file-handle cache

**Status: done; committed on `main`.** `drivemount_nfs::HandleCache` (`crates/drivemount-nfs/src/handles.rs`); 20 tests against a fake NFS server in `crates/drivemount-nfs/tests/handle_cache.rs`, 3 unit tests. `fmt`, `clippy --all-targets -D warnings` and `cargo deny check` pass.

- **Shape:** the LOOKUP call is a trait, `Lookup`, which M4-03's `NfsFs` implements over the pool; the cache knows nothing of `nfs3_client`. `FileHandle` is its own type (opaque bytes, cheap to clone), not `nfs3_types::nfs_fh3`, so the crate has no NFS dependency yet. `HandleError` is `Stale` (for `NFS3ERR_STALE`/`BADHANDLE`) or an already-mapped `FsError`; LOOKUP's `NFS3ERR_NOTDIR` should map to `PathNotFound`.
- **Resolve:** starts at the deepest fresh cached ancestor and LOOKUPs the rest, caching each directory on the way. A missing last name is `NotFound`, a missing parent `PathNotFound`. A stale cached directory met on the way is dropped and the walk starts again above it (at most 4 tries).
- **`with_handle(path, op)`:** on `Stale` from `op`, forgets the path, resolves afresh and runs `op` once more; stale again → `NotFound`. Only for calls that are safe to repeat after a stale handle.
- **This mount's changes:** `insert` (CREATE/MKDIR/READDIRPLUS results), `forget` (remove; a path and its subtree), `renamed` (moves the subtree; handles do not change in a rename). Entries are in a `BTreeMap` by path string, so a subtree is one range.
- **Other clients' changes:** a renamed path still gives the moved file's handle until the entry's TTL runs out, as with the attribute cache. M4-03 passes the profile's cache TTL; with 0 every path is a full LOOKUP chain each time, which may be too slow, so M4-03 may want a floor.
- **Races:** a resolve that was in flight during any `forget`/`renamed` stores nothing (one generation counter for the cache, not striped as in `CachedFs`); it only costs a LOOKUP later.
- **Stale root:** `root_stale()`, an `FsError::Other` asking to mount again. M4-04 may remount instead.
- **Capacity:** 10,000 paths, least recently used dropped down to 90%.
- **Open for M4-03:** LOOKUP does not follow symbolic links, so a path through a symlinked directory gives `PathNotFound`; SFTP resolves those on the server. M4-03 decides whether to READLINK and follow them.
- **Next:** M4-03 (done, above).

## 2026-11-16: M4-01 NFS spike (branch `spike/m4-01-nfs`)

**Status: done; the crate, with conditions. Not committed. The owner allowed the Unlicense (ADR-0005).** Report: `docs/spikes/m4-01-nfs.md`; tool: `spikes/m4-01-nfs/`; spec §5.10, FR-NFS-03/05 and E-NFS-ACCESS updated.

- **Added:** a knfsd test server, `tests/docker/nfs/` (service `nfs`: privileged, host network, ports 111/2049/20048; exports `rw`, `insecure`, `ro`, `denied`). `servers.ps1 up` now runs `modprobe nfsd` first. Windows reaches it at the WSL VM's IP.
- **Reserved ports:** `nfs3_client` takes a caller-made stream, so we bind 1023 downwards ourselves; no admin rights needed. Windows keeps closed ports in TIME_WAIT for 2 minutes, and a TIME_WAIT port fails at `connect` (10048), not at `bind`. Don't use the crate's builder: its ports are random in 300–1023.
- **Throughput:** the crate's client has one call in flight per connection. **A pool of 8 connections** gives 903/1,927 MiB/s (write/read) on LAN and 70/105 MiB/s at 50 ms WAN, 2× SFTP on WAN. A pipelined single connection (own transport, in the spike) levels off at about 60 MiB/s on WAN, so an own client doesn't pay.
- **Errors:** knfsd answers `MNT3ERR_ACCES` for a wrong IP, an unreserved port on a `secure` export *and* a missing export path. An unreserved port on the NFS connection only gives `NFS3ERR_PERM` on every call after MOUNT.
- **Reconnect:** handles survived a 10 s knfsd restart and a 10 s silent outage with no new MOUNT, hashes matched. A refused connect takes 2–3 s on Windows. The crate's client is not cancel-safe: drop a connection after a timeout.
- **Licence, decided (owner, 2026-11-16):** `nfs3_client`, `nfs3_types` and `nfs3_macros` are **Unlicense**. It is now allowed: [ADR-0005](adr/0005-unlicense.md), and the lists in ADR-0003, `deny.toml` and `about.toml`. `cargo deny check licenses` was checked with the crate added for a moment, both ways.
- **Not done:** servers other than knfsd (fragmented replies are refused by the crate; check in M4-06); knfsd's idle-connection close; non-idempotent retries (M4-03).
- Spike gotchas: in Git Bash, set `MSYS_NO_PATHCONV=1`, or `/srv/nfs/rw` turns into a Windows path and every MOUNT fails with `MNT3ERR_ACCES`. `netem` for NFS goes on the VM's `eth0` with a `u32` filter on source port 2049, as the container uses the host network.
- **Next:** M4-02 (done, above).

## 2026-11-16: M3-06 v0.2.0

**Status: the owner skipped H-11 for v0.2.0 and approved the release (2026-11-16). Committed on `main` and tagged `v0.2.0` (`15a3aa1`); CI green on it, the `smb` job included. The draft is up on GitHub as an unsigned pre-release, for the owner to check and publish.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks, `cargo deny check` and every workspace test pass at 0.2.0 on the dev machine.

- **Version:** the workspace is 0.2.0 (`Cargo.toml`, the workspace's own entries in `Cargo.lock`).
- **Release workflow:** a 0.x tag is drafted with `--prerelease`. Unsigned, its notes open with "Unsigned pre-release" and say what SmartScreen and the administrator prompt will show, and point to the checksums. The SignPath credit is only in a signed build's notes. An unsigned 1.x keeps "Do not publish it as a release". Every release's notes now link to the tag's source (NFR-LIC-06). The note-building script was run locally for the three cases.
- **CI `smb` job, first run (`af998a5`): 8 of 9 pass.** `another_name_for_the_server_takes_the_second_user` failed at its *first* mount (user 1 at `127.0.0.1`): E-SMB-1219, no other connection listed. The test before it, `a_wrong_password_is_e_auth_and_leaves_nothing`, had tried user 2 with a wrong password at the same address. On Windows Server, that refused login seems to leave something behind; it didn't on Windows 10 Home here. The wrong password now has a server name of its own, `0--1.ipv6-literal.net` (`::1`, which reaches the local server here). Not run here (the share is gone, and making it needs elevation); CI on the release commit shows it.
- **Decided (owner):** network events do not list the other drives again; the 5 s poll covers them (spec §5.9).
- **G4 (§9.3):** ticked except H-11, which the owner skipped for v0.2.0 and is now due before v1.0.0. TRACEABILITY's *Verified in* is 0.2.0 on every row with a test, except FR-NFS (M4); PLAT-01 says Windows 10 only, PLAT-02 and NFR-LIC-03 "H-11 skipped"; NFR-PERF rows link `docs/perf/v1.md` (measured before M3). Rows with no test listed (FR-MNT-08, NFR-SEC-04/05/06) stay `–`. The FR-SMB rows rest on H-12 declared without a recorded matrix.
- **The tag's release run (43911654088) built everything but failed at *Draft the release*:** Windows PowerShell unrolled `@('--prerelease')` from an `if` into a string, and splatting a string passes it a character at a time, so `gh` got `-` as a file. Fixed on `main` (`9a70f79`: `--prerelease=true|false`). The tag was not moved: the draft was made from the dev machine with the fixed step, from that run's uploaded files (their SHA-256 match its `sha256sums.txt`). So the published files were built from `15a3aa1`, and only the draft step ran elsewhere.
- **Not done at 0.2.0:** `scripts/test-installer.ps1` (passed at M2-10 on 0.1.0; needs elevation); nothing installed on Windows 11.
- **Next:** the owner checks the draft (Releases on GitHub) and publishes it; then M4.

## 2026-11-16: release plan changed

**Owner's decision:** no release at the end of M2. The end of M3 is **v0.2.0, unsigned** (SSH and SMB), the first published build; the end of M4 is **v1.0.0**, the first **signed** release (SSH, SMB and NFS).

- **Plan:** M2 is now "SSH completion"; M2-13 dropped; M2-11 (signing) and H-10 (SignPath) are needed only by M4-07. M3-06 is the v0.2.0 release (H-11 first, version 0.2.0, pre-release, unsigned); M4-07 is v1.0.0 (M2-11 first). Gates G3–G5 and the checklists (§9.3 v0.2.0, §9.4 v1.0.0) follow. Old numbering (1.0.0 / 1.1.0 / 1.2.0) is gone.
- **Spec:** §1.2 says "v1" is the SSH scope, not a version, and lists the two releases; §9 signing from 1.0.0; §11 milestones.
- **User guide and README:** 0.x builds are unsigned (SmartScreen warns; check the checksums); the release workflow already builds unsigned without SignPath settings.
- **Renamed:** `docs/lab/smb-v1.1.md` → `docs/lab/smb-v0.2.md`.
- **Not changed yet:** the workspace version (0.1.0); M3-06 bumps it to 0.2.0 (done, above).

## 2026-11-16: M3-05 SMB tests

**Status: written, not committed; both suites pass on the dev machine; CI's `smb` job has not run. H-12: the owner declared H-12 done on 2026-11-16 without recording the matrix row by row; M3-05 ticked.**

- **New:** `scripts/smb-test-share.ps1` (elevated) makes share `drivemount-test` at `C:\drivemount-smb-test` (with `hello.txt` and `sub\`), two standard local users `dmsmb1`/`dmsmb2` with random passwords, and grants the signed-in user too. It writes the settings to `target\smb-test-share.env`, or appends them to `$GITHUB_ENV` with the passwords masked. `-Remove` takes it all away.
- **`crates/drivemount-smb/tests/local_share.rs`** (9 tests, `#[ignore]`): the Samba suite's outage-free cases at this machine's own server, plus *Current Windows user*, *Test connection* with a sub-path and "another name avoids 1219". Explicit logins use `\\127.0.0.1`, the second user's other name is `\\localhost`, and *Current Windows user* has `\\%COMPUTERNAME%` to itself, so null credentials cannot pick up a session another test left (spike M3-01 §5).
- **CI:** new job `smb` on `windows-latest`: build, make the share, run the suite, remove it (`if: always()`). Needs administrator rights, which GitHub-hosted runners have; on a Gitea runner it depends on that machine's account.
- **`local_share.rs` 9/9 pass** on the dev machine after the owner ran the script elevated. Two test mistakes fixed on the first run: a stored password is used once, so each *Test connection* needs its own backend; and with a Microsoft account `NetUseEnum` names the user `MicrosoftAccount\<email>`, not `USERNAME`, so the *Current Windows user* test now checks only that no test user's session was reused. `New-LocalUser -Description` takes at most 48 characters.
- **Samba:** `tests/samba.rs` 9/9 pass again (14.6 s).
- **Owner's matrix:** `docs/lab/smb-v0.2.md` §2, 15 rows for a Windows share and the NAS, including the two items left open at H-06 (Explorer showing a mapped letter, the E-SMB-1219 text on screen).
- **Not recorded, then:** each row of `docs/lab/smb-v0.2.md` §2, among them the two left from H-06 (Explorer showing a mapped letter at once, the E-SMB-1219 text on screen), *Current Windows user* and the outages against a real server, Quit and sign-out in the app. TRACEABILITY's *Verified in* for FR-SMB stays `–`.
- **Next:** M3-06 (v0.2.0 release, unsigned); the first push runs CI's `smb` job.

## 2026-11-16: H-06 for M3-04 and M3-04a

**Status: done; the owner confirmed H-06.** M3-04 and M3-04a are ticked in the plan. They looked at `examples/main_window.rs` at 100% and at 150% (`SLINT_SCALE_FACTOR=1.5`), light and dark, `--empty` and `--real-drives`, and took over a drive on their real PC, which worked. No issues apart from the ones below. Not recorded as checked: a running Explorer showing a letter the app maps (spike M3-01) and the E-SMB-1219 text on screen; both come round again in M3-05.

- **Fixed after the first look (on `main`):** *Open in Explorer* on every drive page, only while it is mounted (`ad203ae`); the external page's lines as tall as a drive's, *Copy* on the Path line (`419ca50`); the letter of an external drive that is not connected greyed out (`9ef2894`); the drive letter in the page header instead of a Mounted/Not mounted line (`c9c4af3`); an SSH/SMB tag on each row (`7be0f6b`); README and user guide on SMB and external drives (`6061b3c`, `baefae2`).
- **Fixed now, in the preview only:** after a take-over the made-up drive stayed in the list, as `made_up_drives` always returned both. It now leaves out the letters taken over (`TAKEN_OVER`), and the new profile pretends to mount on that letter, as the app does. The real app was right: Windows stops listing a removed drive.
- **Decided:** the SMB form keeps no *Advanced* section (no *Reconnect*, no *Read-only*); the owner reported nothing against it.
- **`SLINT_SCALE_FACTOR` works for the preview** when set in the same PowerShell window as `cargo run` (`$env:SLINT_SCALE_FACTOR='1.5'; cargo run …`). Compare the content with the Windows title bar to tell.
- **Still open for M3:** network events do not list the other drives again (spec §5.9; the 5 s poll covers it while the window is shown). **Decided 2026-11-16: accepted as it is; spec §5.9 says so.**
- **Next:** M3-05 (started, above).

## 2026-11-14: M3-04a taking over external SMB drives (FR-SMB-10)

**Status: done (branch `feat/m3-04a-smb-takeover`, fast-forwarded into `main`); the owner saw the page, the take-over and the right-click menus in the preview. The rest of H-06 is still to come.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and every workspace test pass (`drivemount` 274); the new Samba test passes against the test server. The owner's own mappings (`W:`–`Z:`, and `HKCU\Network`) were as before afterwards.

- **Asked by the owner:** "External windows smb mounts could be converted to internal DriveMounts". Decided with them: DriveMount takes the drive over (removes the Windows mapping and its remembered entry, then mounts its own on the letter), after a confirmation; SMB drives only. New FR-SMB-10; FR-SMB-09 and §5.9, §7.1 say so.
- **`drivemount-smb`:** `OtherDrive` has `smb` (listed by `NetUseEnum`, or the SMB client's provider name, asked once) and `remembered`. `release_other_drive(letter, unc, force)` checks the letter still maps `unc`, then `wnet::forget_connection` (`CONNECT_UPDATE_PROFILE`); `ReleaseError::{FilesOpen, Moved, Failed}`; a letter with nothing on it counts as done.
- **UI:** `ListEntry.can-take-over` (SMB and the file writable), the menu item *Manage with DriveMount…*, `row-take-over`. `form::form_taking_over` fills Add: name from the share (or "share on server" if taken), server/share/sub-path, `DOMAIN\user` split, letter, *Mount at start* if Windows remembered it, *Password* left empty. `Base.taking_over`; title "Manage W: with DriveMount"; no Drive warning for that letter. Save asks (`Asking::TakeOver`), yes sends `UiCommand::TakeOver`; `MainUi::take_over_refused` asks again for open files (yes resends with `force`) or says why above the buttons.
- **Engine:** `Surroundings.release_drive` (`ReleaseDrive`, `WindowsDrives` in the app); the drive goes first, then `save`, `save_finished`, and `mount` if the profile is in the file (also when its password could not be stored).
- **Preview:** `examples/main_window.rs` pretends files are open on the first try, so the second question can be seen.
- **After the owner's first look:** an external row now opens a page (owner's request), with what Windows says of the drive and *Manage with DriveMount…*, *Open in Explorer*, *Copy path* buttons (`PageView.unc`, `provider`, `windows-status`, `remembered`, `can-take-over`; callbacks `page-take-over`, `page-open-drive`, `page-copy-path`). *Details* is in its menu too, and the row has the chevron. After a take-over the page and selection move to the new profile, and the other drives are listed again at once.
- **Fixed: right-click did nothing on any row** (owner, 2026-11-14; there since M1, never seen on screen). The row's `ContextMenuArea` wrapped its `TouchArea`, and a `TouchArea` grabs the mouse on a press of any button, so the menu never saw the right-click. The `ContextMenuArea` is now the row's last child, on top, with no children, as Slint's own `LineEdit` has it: it takes the right-click and lets the rest through. `ui/tests/external.rs` `a_right_click_on_a_profile_row_shows_its_menu` and `…_external_row_…` find the menu's items after a right-click, which they did not before.
- **Not done:** nothing on screen was looked at; no test through the real app against a server (the engine test uses a recording fake, the Samba test calls `release_other_drive` itself).
- **Next:** the owner's H-06 look, with M3-04's.

## 2026-11-14: M3-04 SMB in the UI (branch `feat/m3-04-smb-ui`)

**Status: done locally, waiting for the owner's H-06 look.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and every workspace test pass (`drivemount-core` 269, `drivemount` 264). Nothing was looked at on screen: the form, the page and the external rows are tested through Slint's testing back-end only.

- **Factory:** `SftpWinFspFactory` is now `DriveFactory`; an SMB profile gets an `SmbBackend` (`backend::smb_target`, with the core's `SmbAuth` imported as `SavedSmbAuth`), with no WinFsp involved (FR-SMB-08). A password is looked for only with *Password*.
- **Test connection for SMB:** `SmbBackend::test` maps the share with no local name (`wnet::add_connection` now takes `Option<DriveLetter>`), checks the sub-path with `fs::metadata` on `\\server\share\sub`, and removes it with the new `wnet::cancel_connection_to` (not forced). A prompt's password is never remembered. Spec §5.9 says so now.
- **Form (spec §7.2):** a **Type** selector *SSH | SMB* (NFS hidden), then for SMB: Server (UNC and `smb://` pastes split, `form::fill_from_unc_paste`), Share, Sub-path with its note, Auth (*Password*, *Ask each time*, *Current Windows user*), User and Domain (`DOMAIN\user` split as typed, `form::fill_from_smb_user`), password and *Remember*. The other protocol's boxes keep what was typed; Name, User, password, Drive and *Mount when…* are shared. A sub-path typed with `/` is stored with `\`. The Drive box also warns for a letter an external drive holds (spec §7.3).
- **Decided here, owner to confirm:** the SMB form has no *Advanced*. *Reconnect* means nothing for SMB (Windows reconnects, §5.9) and `WNetAddConnection2W` has no read-only mapping, so `read_only` would be a promise the app cannot keep; both stay in the file as they were. FR-SMB-01 lists the read-only flag: if the owner wants it, it needs a design (Windows cannot enforce it on a mapped share).
- **Connection page:** `PageView.smb`: Server, User (not for *Current Windows user*), Authentication, Share (the UNC with sub-path), Drive, *Mount at start*; no Port, Jump host, Reconnect, Read-only, Cache, Keep-alive. *Reconnecting* reads "Disconnected (Windows will reconnect)". The tray still says *Reconnecting…* for it.
- **Errors:** E-SMB-1219 in its three forms with the two hints, and E-SMB-SHARE-NOT-FOUND (`ui/errors.rs`). The hint names the other connection's letter only when it is not one of DriveMount's own (`shown_error_among`, with the list's live letters); toasts use `shown_error`, which does not know them, so a toast may name one of the app's own letters.
- **Open in Explorer** opens at an SMB profile's sub-path: `UiCommand::OpenInExplorer(letter, folder)`, `shell::open_in_explorer(letter, folder)`.
- **FR-SMB-04:** `MainUi::apply_event` asks when a row goes *Unmounting* → *Mounted*/*Reconnecting* (the manager's only cue for `FilesOpen`). *Unmount anyway* sends `UiCommand::ForceUnmount`, which calls `MountManager::force_unmount`. A question already on screen wins; the drive then stays and Unmount asks again. The window is brought to the front for it, as Unmount may come from the tray.
- **External rows (FR-SMB-09, spec §7.1):** `ListState` keeps what Windows listed (`set_externals`, which says whether it changed) and shows them while `show_other_drives` is on, sorted by letter after a profile on the same letter, never counted. `Key::External(letter)`, `Body::External`. The row: dimmed, `hard-drive-link(-filled).svg` (Lucide `hard-drive` with `link-2`, made here), the UNC cut in the middle past 48 characters, an *External* tag, the letter not dimmed, a tooltip with what Windows says. A click selects only; the menu has *Open in Explorer* and *Copy path* (`shell::copy_text`, new). Ctrl+Enter opens it; Enter, Space, Ctrl+E and Del do nothing. With no profiles, the empty state takes the top 150 px and the external rows show below it.
- **Polling:** `MainUi::set_other_drives(lister)`; the app passes `drivemount_smb::other_drives(&manager.held_letters())` (new `MountManager::held_letters`, from the allocator). It runs at once when the window is shown, every 5 s while it is (a Slint `Timer` that stops itself once the window is hidden), and after each of the app's own mounts and unmounts. **Not on network events**, which spec §5.9 also asks for; the 5 s poll covers it while the window is up.
- **Settings:** *Show other network drives* (FR-SET-09) between the letter setting and notifications.
- **Preview:** `examples/main_window.rs` has an SMB profile (*NAS media*, whose Unmount pretends files are open) and two made-up external drives; `--real-drives` lists this PC's own.
- **For H-06:** the SMB form at 100% and 150% (the Type selector is a new control), the page for an SMB profile, the external rows and their icon in both themes, the empty state with external rows, and the files-open question. Also, from spike M3-01: whether a running Explorer shows a letter the app maps.
- **Not tested here:** any SMB mount or Test from the app against a server (M3-05), the clipboard, Explorer at a sub-path.
- **Next:** the owner's H-06 look, then M3-05.

## 2026-11-14: M3-03 SMB profile and config (branch `feat/m3-03-smb-profile`)

**Status: done.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and every workspace test pass (`drivemount-core` 268, `drivemount` 242).

- **Model:** `Protocol::Smb(SmbProfile)` with `server`, `share`, `sub_path`, `domain`, `username` and `SmbAuth` (`Password { remember }`, `Ask`, `WindowsUser`); `unc()`, `unc_with_sub_path()` and `account()` (`DOMAIN\user`) as `drivemount_smb::SmbTarget` has them. The core's `SmbAuth` and `drivemount_smb::SmbAuth` share a name: M3-04's factory will need an alias.
- **Rules (spec §7.3, new SMB table):** `check_server` (IPv4 or a name; a raw IPv6 address gets its own message, pointing to `ipv6-literal.net`), `check_share`, `check_sub_path`, `check_smb_user` (spaces allowed, 104 chars), `check_domain`, and *Domain* marked when User already has `@domain`. *Current Windows user* checks neither user nor domain.
- **Pastes:** `parse_pasted_unc` (`\\server\share\sub`, `//…`, `smb://[dom;]user@server[:445]/share/sub`) and `split_smb_user` (`DOMAIN\user`), in `profile/unc.rs`. Nothing calls them yet: the Server and User boxes are M3-04.
- **File (spec §6.1):** `ProfileRecord` is now an enum of an SFTP and an SMB record, picked by `protocol`; each keeps its unknown keys, and a profile that changes protocol takes only those along. `remember` stays for *Ask*/*Windows* like `key_path` does for SSH. `show_other_drives` (default on) goes after `log_level`; `schema_version` stays 1 (additive).
- **Secrets (spec §6.2):** an SMB profile keeps only `Password` with *Remember*; the prompt's *Remember* ticks it after a mount, as for SSH.
- **The app until M3-04:** an SMB profile in the file is listed with its UNC path as address, and the connection page fills the SSH lines (server, 445, account, UNC; *Current Windows user* as a new `LoginKind`). Mount and Test fail with an E-INTERNAL "SMB drives cannot be mounted by this version yet", and Edit does nothing, so the SSH form cannot turn a share into an SFTP profile. The settings page keeps `show_other_drives` as it is (no box yet).
- **Not done:** everything in M3-04's row (form, factory, external rows, the FR-SET-09 box).
- **Next:** M3-04.

## 2026-11-14: M3-02 `drivemount-smb`

**Status: done locally, not committed.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and every workspace test pass; the 8 Samba tests (`crates/drivemount-smb/tests/samba.rs`, `#[ignore]`) pass against the test server, the outage one in 21 s. The owner's own mappings (`W:`–`Z:`) and the iptables rules were as before afterwards.

- **Where the code is:** the Win32 calls in a new `drivemount_win::wnet` (map, unmap, free space, the two WNet listings, `NetUseEnum`), as `unsafe` stays in `drivemount-win`; so `drivemount-smb` now depends on `drivemount-win`, like `drivemount-winfsp` (spec §5.2). `drivemount-smb` has `SmbBackend` (with `SmbTarget`, `SmbAuth`), the error mapping, and `other_drives()`.
- **New in `drivemount-vfs`:**
  - `ConnectError::SmbCredentialConflict` (E-SMB-1219, boxed details with the other connection's letter and user, found through `NetUseEnum` after a 1219, a lettered use first) and `ConnectError::ShareNotFound`;
  - `MountError::FilesOpen(letter)`;
  - `MountBackend::unmount_forced` (default: `unmount`) and `MountBackend::reconnects_itself` (default: false).
- **Manager:**
  - the user's Unmount calls `unmount`; `FilesOpen` sends the profile from *Unmounting* back to *Mounted* (or *Reconnecting*), backend and letter kept. New `MountManager::force_unmount` for after the question. Delete, Quit, sign-out, a stopped reconnect and a lost connection without auto-reconnect call `unmount_forced` (FR-SMB-07).
  - A backend that `reconnects_itself` (SMB) is never unmounted for a lost connection, whatever `auto_reconnect` says: it waits in *Reconnecting*, where `reconnect` only repeats the health check with the usual backoff.
- **Health check:** `GetDiskFreeSpaceExW` on `Z:\` on a thread of its own (`smb-check-Z`), 5 s timeout, one at a time per drive: a check asked for while one is still blocked waits for that one's answer. `check_connection` runs it in a task and returns at once.
- **Safety net:** a backend dropped while its drive is mapped removes it, forced (about 15 ms, never waits for the server).
- **Passwords:** a stored one is used once and dropped after the call; a missing one is asked for with *Remember* offered and handed over by `take_remembered` only after the mapping worked; *Ask each time* never remembers. The UTF-16 copy passed to Windows is zeroed.
- **The app:** the two SMB errors and `FilesOpen` show as E-INTERNAL for now (`ui/errors.rs`); no SMB profile can exist before M3-03. Nothing in the UI changed.
- **Left for M3-03/M3-04** (added to the plan's M3-04 row): the factory for SMB profiles, FR-SMB-04's question (*Unmounting* → *Mounted* after an Unmount is the cue; *Unmount anyway* sends `force_unmount`), the E-SMB texts, the *Disconnected (Windows will reconnect)* row text for an SMB profile in *Reconnecting*, the external rows.
- **Not tested here:** *Current Windows user* against a server that accepts it (the local `\\127.0.0.1` share needs the owner's: M3-05), Quit and sign-out in the real app (the app cannot make an SMB profile yet), the CI runner.
- **Run them:** `tests\docker\servers.ps1 up`, then `cargo test -p drivemount-smb --test samba -- --ignored --test-threads=1`. The outage test needs root in WSL (iptables `DOCKER-USER`).
- **Next:** M3-03.

## 2026-11-14: FR-SMB-09, other network drives (spike M3-01 §11)

**Status: specified, not built.** Drives mapped outside DriveMount are shown in the list for visibility only, as dimmed *External* rows with no button (spec FR-SMB-09, FR-SET-09, §5.9, §7.1, §7.3, §7.8). Plan M3-02, M3-03 and M3-04 carry the work.

- **Spike addendum** (report §11, tool commands `list`, `list-loop`, `notify`): `WNetOpenEnumW` lists every mapped letter in 2 ms or less without reaching any server, also during an outage; `NetUseEnum` gives SMB status and user. DriveMount's WinFsp drives appear as `\\drivemount\<slug>` and are left out by that and by the letters the app holds.
- **No change events:** neither `WM_DEVICECHANGE` nor the shell's notifications fire when `net use` or the WNet API maps a drive, so the list is polled every 5 s while the window is shown.
- **`net use` "Disconnected" is not visible to WNet:** such a drive is still "connected" in `WNetOpenEnumW` and `WNetGetConnectionW`; only `NetUseEnum`'s status shows it.
- The app never touches an external drive's server (no free-space call): the status shown is Windows' own and can lag (24 s in the outage test).

## 2026-11-14: M3-01 SMB spike (branch `spike/m3-01-smb`)

**Status: done, go.** Report: `docs/spikes/m3-01-smb.md`; tool: `spikes/m3-01-smb/`; spec §5.9 updated.

- **Added:** a Samba test server, `tests/docker/samba/` (service `samba`, users `smbuser1`/`smbuser2`, shares `a`, `b`, `ro`). `servers.ps1 up` starts it. **Windows reaches it at the WSL VM's IP, not localhost**, because Windows' own server holds port 445.
- **Name the SMB provider in every `WNetAddConnection2W` call** (`WNetGetProviderNameW(WNNC_NET_LANMAN)`). Without it, errors merge into 1203 and an unreachable host takes 47 s instead of 27.
- **Health check:** `GetDiskFreeSpaceExW` blocks for 36–82 s during an outage, so it needs its own 5 s timeout. A server reboot keeps the mapping but loses open files (59); a network drop keeps both.
- **1219** also happens for the same user with another password, or with the user name written another way. A second address or name for the server avoids it. Null credentials reuse whatever session to that server already exists.
- **Not done:** the CI runner (nothing runs on GitHub from here); Explorer showing the new letter (needs eyes, add to H-06 in M3-04).
- Spike gotchas: in WSL, drop container traffic with the `DOCKER-USER` chain, not `INPUT`. Removing files on mapped letters is blocked by the agent's sandbox, so use new file names.
- **Next:** M3-02 (done, above).

## 2026-11-14: M2-11 Signing and release workflow

**Status: written for SignPath and tested locally with a self-signed certificate standing in for it; nothing has run on GitHub. The signed test tag waits on H-10 (the SignPath Foundation application and project setup).**

- **OD-3 decided by the owner (2026-11-14): SignPath**, through SignPath Foundation's free programme for open source. Windows shows *SignPath Foundation* as the publisher, not us. Every release-signing request needs manual approval in SignPath, and every job before it must run on GitHub-hosted runners (origin verification).
- **Signing order and requests.** SignPath signs on its own servers and knows nothing of WiX bundles, so `package.ps1` now runs in steps (`-Step Build|Bundle|Detach|Attach|Finish`, all by default) and the workflow sends **three signing requests**, so **three approvals per release**:
  1. `drivemount.exe` and the MSI: SignPath signs the loose exe (for the zip), the exe inside the MSI, then the MSI;
  2. the setup exe's engine, taken out with `insignia -ib`;
  3. the setup exe, after `insignia -ab` has put the signed engine back.
  The engine is signed on its own so the copy Windows keeps in the package cache for uninstalling is signed too. Dropping request 2 would save one approval, but uninstalling would then run an unsigned exe.
- **Added:**
  - `.github/workflows/release.yml`: on a tag `vX.Y.Z` (equal to `drivemount`'s version) or by hand. Windows, no cache; WinFsp, cargo-about 0.9.3, cargo-wix 0.3.9, then the steps and requests above; checks the signatures (on a tag: valid and timestamped); uploads the artefacts; on a tag drafts a GitHub release with the checksums and SignPath's attribution line. A tag uses the signing policy `release-signing`; a run by hand uses `test-signing` (no approval, test certificate, no release). Settings: secret `SIGNPATH_API_TOKEN`, variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG`. Without the organisation id it builds unsigned and a tag's draft says so at the top. Skipped on Gitea.
  - `.github/actions/signpath/action.yml`: one request: copies the files into a folder, `actions/upload-artifact@v4`, `signpath/github-action-submit-signing-request@v3` (waits up to an hour, approval included), copies the signed files back and checks each came back signed.
  - `packaging/signpath/artifact-configuration.xml`: one configuration for all three requests (each element `min-matches="0"`), with deep signing of the exe inside the MSI. SignPath keeps its own copy: paste it into the project's default artifact configuration, and try it with *Upload an artifact sample*, above all the `**/drivemount.exe` path inside the MSI.
  - `scripts/get-release-tools.ps1`: WiX 3.14.1 binaries and the WinFsp 2.2.26286 MSI, pinned by SHA-256; writes `WIX` and `DRIVEMOUNT_WINFSP_MSI` to `GITHUB_ENV`.
  - `scripts/sign.ps1`: local signing with a certificate in the Windows store, for `package.ps1 -Sign` (all steps with signing between them). Not used by the workflow.
  - `package.ps1` always writes `sha256sums.txt` (`sha256sum -c` format, LF). `-WinFspMsi` also comes from `DRIVEMOUNT_WINFSP_MSI`.
  - README: *Releases*, and the *Code signing policy* section SignPath Foundation asks for (attribution, team roles, privacy). User guide §1: *Checking the download*.
- **Tested here** with a self-signed certificate (removed afterwards): the steps one by one with `sign.ps1` between them, as the workflow runs them, and `-Sign` in one go. All signatures made and timestamped. In the earlier run, the exe inside the MSI and the zip and the MSI inside the setup exe carried the signature, and the signed setup exe ran (`-layout -quiet`, exit 0). `sha256sum -c` passes.
- **Not tested:** the workflow and the composite action (they run only on GitHub); SignPath itself, including the artifact configuration and whether it signs a Burn bundle as a plain PE file without harm; SmartScreen.
- **To do for H-10:**
  - Apply to SignPath Foundation (signpath.org); set up the project, the `release-signing` and `test-signing` policies with a CI user as submitter and the owner as approver, the artifact configuration above, and the repository's secret and variables. MFA for everyone in it.
  - SignPath Foundation asks that product name and version attributes are set and the same in every build. `drivemount.exe` has **no version resource** (nor icon, M2-10's note), so its metadata restrictions may have nothing to check, or reject it. Adding a `VERSIONINFO` resource (ProductName *DriveMount*, version from Cargo) is likely needed.
  - SignPath may in future require that signed packages hold only signed files; WinFsp's MSI is signed by its publisher, and our MSI holds only `drivemount.exe` and text files.
- **Next:** H-10; then run the workflow by hand (test-signing) to check the whole path, then a test tag for M2-11's acceptance. The tag must equal the workspace version and an MSI version is three numbers, so `v0.1.0` as things stand; delete the draft and the tag afterwards. H-11 and the user guide check from M2-10 are still open.

## 2026-11-13: M2-10 Installer (branch `feat/m2-10-installer`)

**Status: done locally, not committed; H-11 (the owner on a clean Windows 11 Pro) is still to do.** `scripts/test-installer.ps1` passes all 33 checks on the dev machine. `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks, `cargo deny check licenses` and the tests of `drivemount` (240) and `drivemount-win` (62) pass.

- **Owner's choices (2026-11-13):**
  - WiX 3.14.1 binaries downloaded to `C:\marcin\tools\wix314` (zip SHA-256 `6AC824E1…2FF43D31`, as published).
  - **OD-5: a Burn setup exe**, as an MSI cannot chain another MSI. It installs the unmodified WinFsp MSI (`C:\marcin\tools\winfsp\winfsp-2.2.26286.msi`) when WinFsp is missing or older than 2.1, then our MSI. The bare MSI and the zip ship too.
  - **"Remove my settings" is a question** the uninstall step asks, not an MSI checkbox: uninstalling from Settings shows no MSI dialogs.
- **Added:**
  - `apps/drivemount/wix/main.wxs` (MSI, `cargo wix`), `apps/drivemount/setup/` (bundle, theme with the *Start with Windows* box, texts), `about.toml` + `packaging/about.hbs` (`cargo-about`, accepting the deny.toml allow-list, Windows target, no dev or build crates), `scripts/package.ps1`, `scripts/test-installer.ps1`.
  - `drivemount.exe --uninstall` (`apps/drivemount/src/uninstall.rs`): the MSI runs it as the user before `RemoveFiles`, not in an upgrade. Removes the toast keys, the Run value if it starts this exe, and on *Remove my settings* `%APPDATA%\DriveMount`, `%LOCALAPPDATA%\DriveMount` and every `DriveMount:` credential (new `credentials::delete_everything`, via `CredEnumerateW`). `known_hosts` stays (it is OpenSSH's). Asks (`shell::ask_yes_no`, *No* default) only with an MSI UI of 4+ or the bundle's full UI (`DMBUNDLEUI` = `WixBundleUILevel`); `REMOVESETTINGS=1|0` decides without asking.
  - **App change:** at start, with *Start with Windows* off, a Run value that starts this exe turns the setting on (spec §7.5), so the installer's box shows on the settings page. `startup::starts` is shared with the uninstall step.
- **Upgrade keeps Start with Windows:** the old MSI's removal deletes its Run value, so the new MSI looks for it first (`RUNVALUEFOUND`) and writes it again if it starts `"[ProgramFiles64Folder]DriveMount\drivemount.exe" --tray`; the bundle ticks its box from the same value.
- **ICE57 is suppressed** in `package.ps1`: it takes the Start menu for per-user in a per-machine MSI; the shortcut's key path is under HKMU (HKLM here).
- **Scripted on the dev machine** (it saves and puts back the Run value and toast keys): MSI install with `STARTWITHWINDOWS=1`, upgrade 0.1.0 → 0.1.1, silent uninstall, setup exe install and uninstall. Burn's log shows WinFsp 2.2.26286 found and `execute: None` for it, and a quiet uninstall passing `DMBUNDLEUI=2` (settings kept, no question).
- **Not tested here (H-11):** the setup exe's window (theme, the box, *Start DriveMount*); WinFsp installed by the setup exe on a PC without it; the uninstall question and *Remove my settings* on real settings; the app turning the setting on from the installer's value; the About page's licence button in the installed app; Restart Manager closing a running app during an upgrade.
- **Left for later:**
  - The exe has no icon resource; the shortcut, Apps & features and the setup exe use `ui/tray/idle.ico` (16–32 px). Toasts still have no icon of their own.
  - Signing (M2-11): sign `drivemount.exe` before the MSI is built, the MSI before the bundle, then `insignia -ib` / sign the engine / `insignia -ab` / sign the bundle.
  - The MSI has no UI of its own beyond Windows Installer's progress; `STARTWITHWINDOWS=1` is how to tick the box with the bare MSI.
- **The user guide (M2-12) was written before this:** check its §1 (install) and §10 (*Removing everything by hand*) against the real artefacts: the setup exe is the main download, *Remove my settings* is a question at uninstall, WinFsp stays after uninstall.
- **Next:** H-11; the user guide check above; then M2-11.

## 2026-11-13: M2-12 User guide

**Status: done, committed on `main` (not pushed).** [USER_GUIDE.md](USER_GUIDE.md): installing, adding a connection, ways to log in, server keys, mounting, the tray, settings, keys, troubleshooting, data locations, licence and the WinFsp attribution (NFR-LIC-02, §11). README links it.

- **Reviewed against the UI and the catalogue:** every v1 code of spec §7.8 (17; the M3/M4 ones left out) has an entry, by its shown text from `ui/texts.slint` with the code in brackets. Every label the guide puts in bold is a string of `ui/*.slint`, apart from the guide's own headings and the installer's *Remove my settings*.
- **The code differs from spec §7.8 in one place:** E-KEY-FORMAT's hint is "Convert a PuTTY key to OpenSSH format with PuTTYgen." in `texts.slint`; the spec says only "PuTTY conversion hint". The guide follows the code.
- **Written from the spec, not yet checkable:** the installer and portable zip (§1, from spec §9), as M2-10 is not built. Check §1 and §10's *Removing everything by hand* against the real MSI at M2-10 (the MSI's name, the WinFsp offer, *Remove my settings*).
- **Next:** M2-10.

## 2026-11-13: H-08 owner's check of M2-02 to M2-07

**Status: done; the owner accepted it 2026-11-13.** M2-02 to M2-06 are ticked in the plan. Two issues found and fixed; workspace clippy, `drivemount`'s lib tests (230) and `drivemount-win`'s tray tests, the 2 that need a desktop included, pass. The owner confirmed both fixes on the release exe.

- **Tray clicks after the first did nothing.** `tray::clicked` timed clicks with `GetMessageTime`, but the shell *sends* its notices, and for a sent message that is the time of the last *posted* one: the same for every click until something else was posted to the tray's thread, so each click looked like the second of a double click and was dropped. Now `GetTickCount`.
- **The Drive list said "(free)" for a letter another profile prefers** but is not mounted, as Windows only knows what is mapped now. Such a letter now reads `X: (used by 'Name')` (first such profile) and is never marked free; the profile being edited does not count. Choosing it is still allowed, with the existing "Also used by" warning. Spec §7.4 says so. Tests: `a_letter_another_profile_prefers_is_not_marked_free`, `a_profile_s_own_letter_is_not_used_by_another`.
- **The About section's source link (NFR-LIC-03, M2-05's open item):** the repository on GitHub is public now, and `repository` in the root `Cargo.toml` names it; the owner saw the link. The M2-05 note below that says the link is hidden is out of date.
- **Next:** commit when the owner allows; then M2-10.

## 2026-11-13: M2-09 Reliability campaign (branch `feat/m2-09-reliability`)

**Status: done (owner accepted it 2026-11-13 without a second 4 h soak), not committed.** Every automated item passes, `winfsp-tests` included. The 4 h soak (H-09) failed: a mismatch and two deletes that did not happen, all where a write-behind flush or delete-on-close failed at `Cleanup` during an outage, with no program to tell (reliability/v1.md §2.2). The owner chose to finish such work after the reconnect; built and tested (§2.3), and a 20-minute soak with drops and sleeps found no data fault. Working set was +10.8% against a 10% limit in the 4 h run, no leak shown.

- **The owner shortened the soak from 72 h to 4 h** (the PC cannot be given over for three days). NFR-REL-06 (spec §4.2, §10.4, §11), the plan's M2-09 and H-09 rows and its v1 checklist say so. The schedule: a drop every 20 min for 120 s, a sleep every 40 min for 120 s.
- **Added:**
  - `crates/drivemount-winfsp/tests/support/exerciser.rs`: `fsx`'s loop and `MappedFile`, out of `fsx.rs` and `support/mod.rs`, on any path, with a callback for the server's file. Needs only `std` and `windows`, so `real_drive.rs` takes it in with `#[path]`; `drivemount`'s dev-dependencies gain `windows` (already in the tree).
  - `fsx_over_openssh_loses_nothing` (`real_drive.rs`, ignored): 100,000 operations in 386 s, the file hashed in the container every 1,024.
  - `scripts/soak/`: `soak.ps1`, `soak-worker.ps1`, `soak-net.sh`, `soak-report.ps1` (reliability/v1.md §2).
- **Run and passing:** `fsx` 100k in-process and over OpenSSH; the NEO regressions; the kill tests; a 15-minute soak with 4 drops and no sleeps (no mismatch, drives back ~11 s after each drop, no letter after the kill).
- **Also passing:** `winfsp-tests` on MemFs and SFTP (94 s; binary fetched again with the owner's go-ahead).
- **4 h soak, 2026-11-13 14:52–18:52 UTC:** 11 drops, 6 sleeps, 126 reconnects, nothing given up, no STUCK, server files all matching. FAIL on 3 data events (all at a sleep) and the working set (+10.8%). Private bytes 62–102 MiB, falling back after peaks, fitted +7.3 MiB/h; handles and threads flat.
- **Harness nit:** `net.log` records whole seconds, so a step started just before a drop counts as unexplained.
- **Running anything long from an agent's background shell:** the first two soak runs died with the harness at its first error and left no trace; start it with `Start-Process` (or from a terminal) so it has its own console.
- **The fix (owner's choice: finish after reconnect):** `crates/drivemount-winfsp/src/owed.rs` (`through_outages`, `Removals`); the adapter's write-behind task goes again after a `Timeout`/`ConnectionLost` instead of latching it; `Cleanup` without a session does not wait; `Close` with writes owed keeps the file in `open_files` and releases it in a task; a removal the connection failed goes to `remove_later`, and `find`, `find_listed` and `listing` wait for it. Spec §5.6 and an ADR-0002 amendment say so. 7 new tests in `write_path.rs` (5 fail without the fix); `a_hung_write_times_out_and_the_next_can_work` became `..._for_the_flush_and_goes_again`. Workspace tests and clippy pass; `drivemount-winfsp` over SFTP too.
- **Behaviour change to know:** a write that timed out on a live session is no longer dropped and reported once; it goes again (50 ms apart, each try under its deadline) until it lands or the drive stops. The program hears the outage from a `Flush`, or a `Write` that finds no room.
- **Owner's decision (2026-11-13):** M2-09 is done on the fix and the 20-minute soak; the 4 h soak is too costly to run again. Left open, then: 4 h of the fixed build, and the working set (+10.8% over the failed 4 h run, private bytes swinging 62–102 MiB, handles and threads flat). If a long run is ever done (e.g. before M2-13), `scripts\soak\soak.ps1` is ready.
- **Next:** commit on `feat/m2-09-reliability` when the owner allows; then M2-10.

## 2026-11-11: M2-08 Performance pass, part 2: the app's own budgets

**Status: done; all NFR-PERF budgets met (M2-08's exit).** The owner accepted NFR-PERF-10's one ~18 ms redraw a session (`perf/v1.md` §3, choice a; spec §4.1 says so). `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and the workspace's non-ignored tests pass (1100 passing, 180 ignored). Results in [perf/v1.md](perf/v1.md) §1.

- **Added: start times in the log.** `drivemount_win::process::since_start` (from `GetProcessTimes`); the app logs `since_start_ms` at the first frame and when the tray takes the icon.
- **Added: `app::ui_clock`**, which times each stretch the UI thread is busy (a winit event to the next turn of the event loop, and each posted action), logs those over 16 ms at Debug and the longest at quit. It replaces any other winit event hook on the main window (there was none).
- **Added: `apps/drivemount/tests/perf_app.rs`**, ignored tests on the real release exe for NFR-PERF-01, 02, 04, 05, 09 (Explorer, through UI Automation) and 10. How to run: `perf/v1.md` §2.
- **Met:** 01 (max 240 ms, little margin), 02 (max 90 ms), 03 (16.03 MB), 04 (22.9–25.7 MiB, 1.25 MiB a drive), 05 (0.023% of one CPU), 09 (median 380 ms, as fast as a local folder; one round of five 629 ms).
- **NFR-PERF-10: accepted by the owner,** the first redraw after *Mount all* at 17.6–17.9 ms, once a session; everything else ≤ 15.5 ms.
- **Not done:** a truly cold start (after a reboot); a WPR profile of the first frame and of that redraw.
- **WSL stops the S-03 containers** once nothing runs in it; keep a `wsl ... sleep` going during long runs.

## 2026-11-10: M2-08 Performance pass, part 1 (branch `feat/m2-08-performance`)

**Status: in progress, not committed.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks and the workspace's non-ignored tests pass (1099 passing, 176 ignored). Results so far are in [perf/v1.md](perf/v1.md).

- **Fixed: a new file no longer costs a listing of its folder** (M1-19's finding, `m1-exit.md` §4). `CachedFs` keeps each directory's names in a `NameIndex` (`drivemount-vfs::names`), hashed by how they compare on Windows ignoring case. Unlike the listing, the names are updated in place by creates, `mkdir`s, removes and renames that succeed, and dropped by one whose outcome is unknown. `CachedFs::find_name` is what the adapter's `find_entry` now uses; going down a path now `stat`s each component (usually from the cache) instead of reading kinds off the listing. Spec §5.6 has the rule. 10,000 small files in: 44 minutes before, 158 s now, and linear.
  - Tests: unit and property tests of `NameIndex` against `resolve_name`; `find_name` in `tests/cache.rs`, including the model test, which now has upper-case paths and compares `find_name` with the server after every step. Two mutants (removes not applied, unknown outcomes kept) were each caught by two tests.
- **Added: spans.** `Adapter::run` takes the callback's name and opens a `callback` span at Debug; `DeadlineFs` wraps each remote call in a `remote` span at Trace. `drivemount-vfs` now depends on `tracing`.
- **Added: `apps/drivemount/tests/perf.rs`**, ignored tests measuring NFR-PERF-06 to 09 against `scp`/`sftp` on the same link, with a span profile of the small-files copy and netem for WAN (`PERF_DELAY_MS`). How to run: `perf/v1.md` §2.
- **NFR-PERF-07: the owner relaxed it to ≤ 3× `scp -r`** (it was 5.5× against 1.3×; tuning cannot reach 1.3×, as robocopy costs ~10 round trips a file and `scp` streams). Spec §4.1 is changed. Two cheap steps followed:
  - **No fsync at Cleanup**; `Flush` still has one (spec §5.6 and the callback table). Moving it to Close had been tried and reverted: programs then reopened each file about 30 times. Tests: `closing_a_file_does_not_flush_it` replaces the test that closing flushed, and the failed-flush-on-close test is gone.
  - **`CachedFs` keeps what `set_attr` and `fstat` answer** for the path, using the same `Fill` check as `stat`. `fstat` answers count only while the handle's path still names its file: `OpenFile::detached` is set by a local remove, a rename over the path, or a rename whose outcome is unknown. The rename's handle bookkeeping now runs in its `OnDrop`. Tests: four new ones in `tests/cache.rs`, and the model test now also has `fstat` and `set_attr` by path. Two mutants (detached ignored, overtaken answer kept) were caught.
  - **Result:** LAN 158 s → 90 s, **2.90×**, just within the budget. WAN (300 files) **3.58×**: `set_attr` is ~2.7 round trips there. The owner then set NFR-PERF-07 for LAN only (spec §4.1). For WAN, a later cheap step would be sending `setstat` and the `stat` after it together (`perf/v1.md` §3).
  - Also run: `write_path`/`read_path` over SFTP, `lifecycle` with its ignored tests, and `real_drive` without its GiB test. All pass.
- **Not yet measured:** NFR-PERF-01 to 05 and 10 (start times, memory, idle CPU, the UI thread). NFR-PERF-03 was 15.95 MB at M2-06.
- **Built: the bounded write-behind** (OD-4), in the adapter per Windows handle: new `drivemount-winfsp/src/behind.rs`, design in the new **[ADR-0002](adr/0002-write-behind.md)**, spec §5.6 and §5.8 updated.
  - A `Write` returns once its data is on its way, at most 4 MiB unacknowledged per handle. The size Windows is told comes from what the handle last told it, not an `fstat`; an append still asks.
  - Reads, size and attribute changes, `Flush`, `Cleanup` and `Close` wait for writes to the path. Overlapping writes, and writes through two handles to one path, keep their order.
  - The first failure is returned once by the next `Write` or `Flush`, then cleared (Linux's way). `Cleanup` logs one nobody heard of.
  - **Paging I/O (`ConstrainedIo`) does not go behind:** Windows waits for a flushed mapped view, and it can come after `Cleanup`. `fsx` over SFTP found this (a seed lost a flushed view's data at close). `a_flushed_mapped_view_is_on_the_server` now covers it.
  - Tests: 3 unit tests in `behind.rs`; 8 new in `write_path.rs`. Changed to the new rules: the failure tests hear on the next call, `the_limit_is_for_the_whole_callback` uses a flush, and two tests look at the server once the writes are in. Four mutants (no wait in read, cleanup, overlap, size change) were each caught.
  - Run: workspace tests, `write_path`/`read_path` on MemFs and over SFTP, `fsx` both ways, `lifecycle` with ignored (twice; once, under load from parallel suites, `many_files_on_a_server_that_stopped_answering_still_take_one_timeout_in_all` took over 2 s; alone and in full runs it passes in 0.7 s), `real_drive` without its GiB test.
  - **Result:** NFR-PERF-06 write on WAN 4.16 → **1.02** of `sftp`, LAN 0.50, the file compared byte for byte. NFR-PERF-07 LAN 2.87.

## 2026-11-09: M2-07 Bulk and start-up mounting

**Status: done locally, not yet committed; the owner's check (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings` pass, as do the tests of `drivemount-core` and `drivemount` (453 passing).

- **Already there from earlier tasks:** *Mount all* / *Unmount all* (toolbar and tray, M1-16, M2-03), the prompt queue (`ui::prompts`), the reassigned-letter row note and toast (M2-04), and letters held from choice to unmount (M1-15).
- **Added:** `MountManager::mount_on_start`, which starts each profile with `mount_on_start`; each runs in its own actor, so they go in parallel. A refused profile (breaks a §7.3 rule) is logged at Debug and skipped. The engine calls it once at start, after subscribing. Test: `mount_on_start_mounts_those_profiles_in_parallel` (FR-MNT-08's criterion).
- **For the owner to check (H-08):** tick *Mount on start* on two or more profiles, one needing a password; restart: both mount, the prompt shows by itself.
- **Next:** H-08 for M2-02 to M2-07, then M2-08.

## 2026-11-09: M2-06 Lifecycle

**Status: done locally, not yet committed; the owner's check (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks pass, as do the workspace's non-ignored tests (1074 passing, 173 ignored). On this desktop, all 7 ignored tests of `tests/drivemount_exe.rs` pass, the 3 new ones and the 2 against S-03 and WinFsp included. The release `drivemount.exe` is 15.95 MB against the limit of 30 MB. **Not run:** a real sign-in with `--tray`, a panic in the release exe.

- **Added:**
  - `drivemount_win::instance` (FR-APP-01): `claim(name)` → `Claim::First(Instance)` or `Running`; `Instance::listen(on_show)` → `ShowRequests`, a message-only window of class `DriveMountInstance` titled with the name, on a thread of its own; `ask_to_show(name, patience)` finds it, calls `AllowSetForegroundWindow` for its process, and posts the registered `DriveMount.ShowWindow`. `APP_INSTANCE = Local\DriveMount`. Needs the `Win32_System_Threading` feature.
  - `drivemount_app::crash` (FR-APP-07): `install(logs)` (panic hook: report, Error line, then the hook before), `take_unnoticed(logs)`, with `last-crash-noticed` beside the reports. Our own UTC date code, as there is no date crate.
  - `app::run`: claims the instance before anything, even the log, and a second start hands over and returns `Ok`, writing nothing. Then the crash hook, then as before; a report left by the last run is logged at Warn and shown. `Setup` has `instance: Option<String>` and `start_in_tray: bool`; `main` sets the latter from `--tray`.
  - The window: `MainUi::bring_to_front`, `has_tray`, `set_crash_report`. The question has `question-yes` for its button (*Delete* or *Unmount and quit*), and `Inner::asking` (`Asking::Delete(key)` or `Quit`) replaces `deleting`. × that does not hide, and the tray's *Quit*, go through `Inner::quit`. A window first shown by `bring_to_front` is put where it was remembered, which `--tray` needed.
  - Texts: `quit-question` (plural through `@tr`'s `|`), `quit-yes`, `delete-yes`, `crashed`.
- **Choices the plan left open (now in spec §5.3 and §6.4):**
  - **The "show" message has its own message-only window, not `DriveMountSystemEvents`** (as M2-02's note suggested): found by class *and* title, so the preview (`Local\DriveMount.Preview`) and tests never reach the app, and it needs no broadcasts.
  - **What counts as "mounts present":** *Connecting*, *Mounted* and *Reconnecting*, the profiles *Unmount all* takes. The question brings the window up when it comes from the tray.
  - **`--tray` waits for the icon:** at sign-in Explorer may not be up, so the window stays hidden while the tray retries, and shows after 70 s if the icon never got in.
  - **A crash is told about once,** at the start after it, as a banner in the window; a start in the tray shows it when the window is next opened. No toast.
  - **A second start logs nothing,** as the log is the first one's and two writers would share its rolling. The first logs "the app was started again, so showing the window".
  - **The tests of the real exe need their own instance name:** a debug build reads `DRIVEMOUNT_TEST_INSTANCE`. A release build ignores it.
- **Fixed in passing:** spec §6.4's log path had a form-feed byte where `\d` was, from an earlier edit script.
- **For the owner to check (H-08):** the release `drivemount.exe` (or `cargo run -p drivemount --example connect`, whose instance is its own):
  - **Second start:** with the app in the tray, start it again from Explorer: no second icon, the window comes to the front, not just flashing in the taskbar.
  - **Quit question:** mount a drive; tray → *Quit*: "Unmount 1 drive and quit?". *Cancel* keeps it; *Unmount and quit* leaves no drive letter and no process. With *Close button minimizes to tray* off, × asks the same. With nothing mounted, both quit at once.
  - **Start with Windows:** tick it, sign out and in: the icon appears, no window, *Mount on start* profiles mount. The log has "started in the tray" or "the icon is in the tray, so the window stays hidden".
  - **Crash notice:** put any `crash-2026-01-01T000000.000Z.txt` into `%LOCALAPPDATA%\DriveMount\logs` and start: the banner names it; *Open logs folder* opens the folder; the next start says nothing.
- **For later tasks:**
  - **M2-10:** the uninstaller may remove `%LOCALAPPDATA%\DriveMount\logs\last-crash-noticed` with the logs. An upgrade must close a running app first (its mutex is `Local\DriveMount`); quitting with drives up asks the user.
- **Next:** H-08 for M2-02 to M2-06, then M2-07.

## 2026-11-09: M2-05 Settings page

**Status: done locally, not yet committed; the owner's look at it (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX and secret-format checks pass, as do the workspace's non-ignored tests (1060 passing, 170 ignored). **Not run:** the page on a real desktop (H-08).

- **Added:**
  - `ui/settings_page.slint`: the page of spec §7.5 in the list's place (toolbar ⚙, ← or Esc back). One card with the seven settings (the sound indented under *Show notifications*, off while it is off, with the hint about Windows' own settings), then About: version, "Licensed under the GNU GPL v3", WinFsp's attribution and link, *Third-party licences*, *Logs folder*.
  - `ui/settings.rs`: form ↔ `Settings`; what has no control (`op_timeout_secs`, `winfsp_threads`) is kept.
  - `MainUi`: `set_winfsp(WinFspStatus)` (the version for FR-SET-07), `set_has_logs`. `set_config` now applies the theme too. `UiCommand::OpenSettings` is gone: the page is the window's own. New: `SaveSettings`, `OpenLogsFolder`, `OpenLicences`, `OpenWebPage`.
  - `MountManager::save_settings`: writes `[settings]` only. Mounts read the settings from the store at each start, so FR-SET-04 needs nothing more.
  - Engine: `keep_settings`, one task that saves changes in order and keeps only the latest of those waiting. Run value first, then the file; registry refused → the setting stays off; file refused → the Run value is put back and the page reverts. The log level changes through `LogLevelControl` (a `tracing_subscriber::reload` handle on the per-layer filter) once saved.
  - `drivemount_win::startup` (`enable`, `disable`, `command`, `RUN_VALUE = "DriveMount"`), on a new crate-private `registry` module that `toast` now uses too. `shell::open_folder`, `shell::open_html_file` (only `.html`).
  - `Setup::run_value`: the app's is `DriveMount`; `examples/connect.rs` uses `DriveMount.Preview`, so trying the setting there leaves the app's value alone.
- **Choices the plan left open (now in spec §7.5):** at start, with the setting on, the Run value is rewritten (the exe may have moved); with it off nothing is removed, so an installer's value stays. A failed save shows a banner and the page goes back. On a read-only file the controls are disabled.
- **Open, for the owner:**
  - **The source link has no URL.** There is no public repository yet (the remote is the LAN Gitea), so `CARGO_PKG_REPOSITORY` is empty and the link is hidden. Set `repository` as the comment in the root `Cargo.toml` says, and it shows. NFR-LIC-03 is not met until then.
  - **`THIRD-PARTY-LICENSES.html` does not exist until M2-10** (`cargo-about`). The button looks beside the exe and, in a development build, shows a banner that it is not there.
- **For the owner to check (H-08):** `cargo run -p drivemount --example connect`, ⚙:
  - The page by eye, light and dark, at 640 × 420 and at the minimum size: nothing cut off, the card scrolls.
  - Theme: Light / Dark / System change the window at once.
  - Close button: off → × quits (until M2-06's question, at once).
  - Log level Debug: the next lines in `%TEMP%\drivemount-connect-preview\logs\drivemount.log` include DEBUG ones; *Open logs folder* opens that folder.
  - Start with Windows: `HKCU\…\CurrentVersion\Run\DriveMount.Preview` appears with `"<exe>" --tray`, and goes when unticked. (With the real exe the value is `DriveMount`.)
  - Notifications off: a failed mount gives no toast; sound on: the next toast plays it. The sound's box is greyed while notifications are off.
  - The WinFsp line shows the installed version.
- **For later tasks:**
  - **M2-06:** `--tray` is what the Run value starts with; it is not handled yet, so at present a sign-in shows the window.
  - **M2-10:** the installer's optional *Start with Windows* should write the same value (`DriveMount`, `"<exe>" --tray`), and the uninstaller remove it. The app does not remove a value it finds with the setting off. Ship `THIRD-PARTY-LICENSES.html` beside the exe.
- **Next:** H-08 for M2-02 to M2-05, then M2-06.

## 2026-11-09: M2-04 Notifications

**Status: done locally, not yet committed; the owner's check (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings` and the workspace's non-ignored tests pass (1039 passing, 170 ignored). On this desktop, the new ignored `a_toast_is_taken_and_goes_to_action_center` passes, as do `it_starts_shows_the_saved_profile_logs_and_closes` and `closing_hides_the_window_to_the_tray_and_the_app_goes_on`; after them both keys of spec §9 were in the registry. The release `drivemount.exe` is 15.51 MB (was 15.45) against the limit of 30 MB.

- **Action Center clicks (plan M2-04): a COM activator, with no shortcut.** The AUMID key gets `CustomActivator = {F458B6D8-450A-4371-8114-627B7E93EBBC}`, and that CLSID gets `LocalServer32 = "<exe>"` under `HKCU\Software\Classes\CLSID`. The app registers the class (`CoRegisterClassObject`, `REGCLS_MULTIPLEUSE`) on a thread of its own in the MTA. Windows calls `INotificationActivationCallback::Activate` for a click anywhere; with the app closed, it starts the exe with `-Embedding`, which `main` ignores. This is what the Windows Community Toolkit does for unpackaged apps.
  - **Protocol activation was not chosen:** every click starts a new process, even with the app running, so it does nothing useful until M2-06's single-instance hand-over exists.
  - **Tested without a real click:** `a_call_to_the_class_reaches_the_callback` does what Windows does, `CoCreateInstance(CLSCTX_LOCAL_SERVER)` then `Activate`, and checks that the class is gone on drop. That a real click in Action Center makes that call is H-08.
  - **The toast's own `Activated` handler is kept** (spike M0-3's proven path, for toasts on screen). Both may fire for one click; bringing the window up and selecting a row twice changes nothing.
- **Added:**
  - `drivemount_win::toast`: `AppId`, `register` / `unregister` (the keys), `Toasts::start(app, on_click)`, `show(&Toast)`, `remove(tag)`. Needs `windows-core` as a direct dependency for `#[implement]`; it was already in `Cargo.lock`.
  - `ui/notices.rs`: `notice(before, event)` says which changes call for a toast, `toast(..)` makes it from `shown_error` (spec §7.8), `clicked_profile` reads the launch text `profile=<uuid>`.
  - `ListState::apply` now returns the notice; `notifications()`, `select_profile(id)`.
  - `MainUi::set_toasts(Option<Box<dyn ToastSink>>)`, `toast_clicked(launch)`. `Setup::toasts: Option<AppId>`; `Setup::toasts_from()` is the app's. `examples/connect.rs` has its own AUMID and CLSID (`DriveMount.Preview`), so its toasts do not start the real app.
  - Text `toast-letter-moved`: "Mounted on Y: because Z: was in use."
  - **FR-SET-08, *Notification sound*, default off** (the owner's choice): `notification_sound` in `[settings]`, read like the others, and `Toast::silent`, which adds `<audio silent="true"/>`. No schema change: a file without it gets the default, and an older app keeps it as an unknown key. Only in `config.toml` until M2-05's checkbox.
- **For the owner to check (H-08):** run `drivemount.exe` with the log at Info.
  - **A failed mount:** a profile with a wrong password or a stopped server: one toast, "DriveMount" as the sender, the profile's name in bold, the error and hint under it. Then with the window hidden, from the tray: the toast is the only sign.
  - **Click it on screen:** the window comes up in front with that row selected. The log has `a toast was clicked`.
  - **Click it in Action Center**, with the app running: the same. This is what M0-3 could not do.
  - **Quit, then click one in Action Center:** the app starts and shows the row selected. (With *Mount on start* profiles, they mount as at any start.)
  - **Connection lost** (stop sshd with `auto_reconnect = false`) and **reconnect stops** (change the password while *Reconnecting*): one toast each.
  - **A letter taken:** map something to the profile's letter first: one toast, "Mounted on Y: because Z: was in use."
  - **Notifications off** (`notifications = false` in `config.toml` until M2-05): none of these toasts, the rows still say it.
  - **Sound:** silent by default; with `notification_sound = true`, Windows' notification sound plays.
  - **Mount on start of several profiles that work:** no toasts.
- **Choices the plan left open (now in the spec, §3.6, §5.3, §9):** a toast is tagged with its profile's id, so Action Center keeps one per profile; the same error again is no toast, another error is; toasts are shown from the UI thread; the AUMID is `DriveMount`.
- **Worth knowing:**
  - **Toasts have no icon of their own:** the AUMID key has no `IconUri`, as there is no image file on disk to point at. Windows shows a generic one. The installer (M2-10) could put a PNG next to the exe and the app could name it.
  - **Releasing a toast after the activator's thread has left the MTA crashes the process** (`0xC0000005`, found in the ignored test). `Toasts::drop` releases its toasts first.
  - **Running the debug exe (or its tests) points the CLSID at `target\debug\drivemount.exe`** until the release exe starts again and rewrites it.
  - **The portable zip leaves the two HKCU keys behind**, as it has no uninstaller. `drivemount_win::toast::unregister` removes them.
- **For later tasks:**
  - **M2-05:** turning notifications or their sound on or off needs only `set_config`; `notify` reads both at each toast. The sound's checkbox goes under *Show notifications*, off while that is off, with a hint naming Windows' own notification settings.
  - **M2-06:** a cold start by COM comes with `-Embedding`; `--tray`-style starting hidden is not wanted there, since the click asks for the window. With single instance, a second process started by COM would hand over to the first, but COM goes straight to the running one anyway, as it has the class registered.
  - **M2-10:** the shortcut's AUMID must be `DriveMount` (`app::AUMID`); the uninstaller removes `HKCU\Software\Classes\AppUserModelId\DriveMount` and `HKCU\Software\Classes\CLSID\{F458B6D8-450A-4371-8114-627B7E93EBBC}`.
- **Next:** H-08 for M2-02, M2-03 and M2-04, then M2-05.

## 2026-11-09: M2-03 Tray

**Status: done locally, not yet committed; the owner's check (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings`, the SPDX check and the workspace's non-ignored tests pass (1024 passing, 169 ignored). On this desktop, the two ignored tray tests in `drivemount-win` pass, as do `it_starts_shows_the_saved_profile_logs_and_closes` and the new `closing_hides_the_window_to_the_tray_and_the_app_goes_on` (`tests/drivemount_exe.rs`). The release `drivemount.exe` is 15.45 MB against the limit of 30 MB. **Not run:** the S-03 tests of `drivemount_exe.rs`, whose only change is `close_to_tray = false` in its file.

- **The comparison (plan M2-03): neither crate; our own `Shell_NotifyIconW` in `drivemount_win::tray`**, which is spec §12's fallback. Read from the 1.18.1 source, not built:
  - **Slint's `SystemTrayIcon`:** its Windows menu ignores `checked`, so FR-TRAY-04's check marks would have to be text. Its window is `HWND_MESSAGE`, and message-only windows get no broadcasts, so its `TaskbarCreated` handler never runs and the icon is gone for good after Explorer restarts. A failed `NIM_ADD` only reaches `debug_log!`. Its icon is one RGBA image, scaled by Windows.
  - **`tray-icon`:** works (spike M0-3), but ignores `NIM_ADD`'s result, and brings `muda`.
  - **Ours, 780 lines with its tests:** a hidden top-level window on a thread of its own (as `events.rs`), `NOTIFYICON_VERSION_4`, `MF_CHECKED`, the state right-aligned after a tab, `&` doubled, `NIM_ADD` retried every 2 s for a minute and on `TaskbarCreated`, and `is_in_tray()` for the app. The `tray-icon` workspace entry and the `muda` profile line are gone; `Cargo.lock` did not change.
- **Added:**
  - `drivemount_win::tray`: `Tray::start(content, on_event)`, `set`, `is_in_tray`. Events are `Clicked` (`NIN_SELECT`, `NIN_KEYSELECT`; a second within the double-click time is dropped) and `Chosen(id)`.
  - Four icons, `apps/drivemount/ui/tray/{idle,mounted,reconnecting,error}.ico`, PNG at 16, 20, 24 and 32 px, drawn by `scripts/make-tray-icons.py` (standard library only). States differ by shape too: a tick, a ring, a "!".
  - `ui/tray.rs`: the content from `ListState`, with the status bar's own `count_texts` for the tooltip. `MainUi::set_tray(Option<Box<dyn TraySink>>)`, `tray_event`, `is_window_up`. The tray is updated at the end of every `refresh`; `Tray::set` does nothing if the content is the same.
  - `UiCommand::HideWindow` and `CloseWindow` are gone, as hiding is the window's own business now; `UiCommand::Quit` replaces them. × hides when `close_to_tray` is on **and** the icon is in the tray, and sends `Quit` otherwise. Esc hides with a tray and minimizes without one.
- **For the owner to check (H-08):** run `drivemount.exe` (or `cargo run -p drivemount --example connect -- --fresh` with the servers up):
  - The icon by eye, light and dark taskbar, at 100 % and 150 %: idle grey; after a mount the green tick; *Reconnecting* (stop the server) the amber ring; a failed mount the red "!". New icons start behind the `^` chevron (spike M0-3).
  - Hover: "DriveMount: 1 mounted", matching the status bar.
  - Left click hides and shows the window, and it comes to the front. A double click should not flash it.
  - Right click: the menu of spec §7.6, check marks, "Connecting…" on the right. Choose a profile with the window hidden: it mounts and the window stays hidden, unless a password is asked, which brings the window up. *Unmount all*, *Open DriveMount*, *Quit*.
  - × hides to the tray; restart Explorer (Task Manager → Windows Explorer → Restart): the icon comes back.
- **Choices the plan left open (now in the spec, §5.3 and §7.6):** error outranks reconnecting outranks mounted; *Connecting* alone is idle. A profile's line says *Failed* or *Unmounting…* too, beyond the mock-up. *Open DriveMount* is the bold default. The tooltip with nothing to count is "DriveMount". Without an icon in the tray, × quits and Esc minimizes.
- **Worth knowing:**
  - **The icon size is read once per Explorer start** (`GetDpiForSystem`), so changing the scale without signing out may leave it a size off until Explorer restarts.
  - **The tray's events go to the UI thread through `invoke_from_event_loop`**, so a menu choice is never handled inside the tray's own modal loop.
  - **`bring_to_front`** (from the prompts) is the tray's way back, and uses winit's `focus_window`.
- **For later tasks:**
  - **M2-06:** `UiCommand::Quit` in `app/engine.rs` is where the quit question goes; the tray's *Quit* and × (with `close_to_tray` off) both send it. `--tray` (FR-APP-03) is `ui.show()` left out of `app::run` when the icon is in the tray.
  - **M2-04:** a toast for a mount started from the tray with the window hidden matters most, as nothing else on screen says it failed.
  - **M2-05:** changing `close_to_tray` needs only `set_config`; the window reads it at each ×.
- **Next:** H-08 for M2-02 and M2-03, then M2-04 (done since).

## 2026-11-09: M2-02 Windows events

**Status: done locally, not yet committed; the owner's check (H-08) is still to do.** `fmt`, `clippy --workspace --all-targets -D warnings` and the workspace's non-ignored tests pass (1007 passing, 166 ignored). **Not run:** the ignored suites against S-03 and WinFsp, as nothing under the drive changed beyond `Volume::mark_suspect`; real sleep, a Wi-Fi switch and a sign-out, which are H-08.

- **Added:**
  - `drivemount_win::events`: `SystemEvents`, a hidden top-level window on a thread of its own, plus `NotifyIpInterfaceChange` and `NotifyUnicastIpAddressChange`. It reports `Suspending`, `Resumed` (`PBT_APMRESUMEAUTOMATIC`) and `NetworkChanged`, and calls `on_session_end` inside `WM_ENDSESSION` (wParam TRUE), which may block. `WM_QUERYENDSESSION` is always allowed, and sets a `ShutdownBlockReasonCreate` text ("Disconnecting network drives"), which Windows only shows if the drives take too long. Dropping it cancels the notifications and ends the thread.
  - `MountBackend::check_connection`, with a default that does nothing. `WinFspBackend` raises the volume's suspect signal (`Volume::mark_suspect`), so the watcher of M2-01 probes and says `Lost` if nothing answers. `SftpDrive` passes it on.
  - `MountManager::network_changed` and `Message::NetworkChanged`. *Mounted*: `check_connection`. *Reconnecting*, waiting: try at once, with the waits from 1 s again. *Reconnecting*, an attempt under way: give it up and start a new one, unless it is asking the user something (a `Watched` prompter counts open questions). Every other state ignores it. Sent with `try_send`: a full inbox means the profile is busy unmounting or saving.
  - `drivemount_app::app::system`: starts `SystemEvents` after the engine and drops it after the event loop ends. Resume and network changes go through `settle`: act at the first, then once more after 1 s with no further change, or after 5 s of one that keeps changing. The session's end runs `manager.shutdown()` on the window's thread for at most 4 s, then quits the event loop. If the events cannot be followed, that is logged at Warn and the app carries on.
- **For the owner to check (H-08):** with an SFTP drive mounted and the log at Info (`%LOCALAPPDATA%\DriveMount\logs`):
  - **Sleep and resume:** look for `Windows woke from sleep`, then `the network changed, so retrying and checking the connections`, and either `the connection is lost` → `reconnected`, or nothing more if the connection survived. The drive should work within 5 s of the network being back.
  - **Wi-Fi switch:** the same lines without the sleep. A drive that was *Reconnecting* logs `the network changed, so trying again`.
  - **Sign-out with a file being copied to the drive:** `the Windows session is ending, so unmounting everything`, then `unmounted everything for the session's end` with `took` under 5 s. Sign-out should not stop at "apps are preventing sign-out". The part of the file written should be on the server.
- **Choices the plan left open (now in the spec, §5.3 and §5.5):**
  - **The hidden window has a thread of its own,** not the UI thread as the spike had it. The session's end has to be dealt with inside `WM_ENDSESSION`, as Windows may end the process once it returns, and blocking the UI thread for up to 4 s would freeze the window.
  - **Address changes count too** (`NotifyUnicastIpAddressChange`), not only interfaces. An interface can come up before DHCP has given it an address, and a retry then fails and waits; the address arriving is what says the network is usable.
  - **Unmounting starts at `WM_ENDSESSION`, not `WM_QUERYENDSESSION`,** as another app can still cancel the sign-out after the query.
  - **An attempt under way is given up on a network change,** as a TCP connect started on the network that went can hang until its timeout.
- **Worth knowing:**
  - **The log is written by a background thread** (`tracing_appender::non_blocking`). If Windows ends the process right after `WM_ENDSESSION` returns, the last lines may not reach the file. If H-08 finds them missing, flushing from `end_session` is the fix.
  - **A heredoc with Python in it broke the Bash tool here**; scripts went into files in the scratchpad instead.
- **For later tasks:**
  - **M2-06:** the "show window" message from a second instance (FR-APP-01) can go to this window: find it by its class, `DriveMountSystemEvents`, and add a message to `meaning` and a handler to `Handlers`.
  - **M2-04:** nothing new to notify: resuming is not an event of FR-NOT.
- **Next:** H-08 for M2-02 (it can wait for M2-03/04/06, which share it), then M2-03.

## 2026-11-09: M2-01 Reconnect

**Status: done, committed (`77c3a67`).** `fmt`, `clippy --workspace --all-targets -D warnings` and the workspace's non-ignored tests pass (995 passing, 166 ignored), twice. Against S-03: all of `drivemount-sftp`'s ignored tests (128, 4 new, the 1 GiB contract case included), `real_drive.rs` but its GiB test (9, 3 new), `mount_one.rs` (15) and `drivemount_exe.rs` (3). `drivemount-winfsp`: `lifecycle.rs` (37, 13 new, 3 of them over SFTP through a proxy), and `read_path.rs` and `write_path.rs` with `DRIVEMOUNT_TEST_SERVER=sftp` (51 and 102), as `SessionFs` is now under every drive. **Not run:** the Linux container check, `fsx` and `winfsp_tests`, the GiB test of `real_drive.rs`.

- **Added:**
  - `drivemount_vfs::SessionFs`: the drive's file system across reconnects (spec §5.6, "Sessions across reconnects"). It sits under the deadline layer, `CachedFs<DeadlineFs<SessionFs>>`, so a wait for a session has the same limit as any call. Calls wait while there is no session, and safe ones go again after a `ConnectionLost`. Handles are its own, with a generation, and are opened again by path, never creating or truncating.
  - `Connector::session_ended`, with a default that never resolves, and `MountBackend::reconnect`, which every backend must have.
  - `drivemount-sftp`: the `russh` handler holds a `watch::Sender` that goes with it as the connection's task ends, so `SftpSession::ended` and `SftpConnector::session_ended` hear of keep-alive timeouts and any other end. `disconnected` is logged at Info. A key trusted once is remembered by the connector.
  - `WinFspBackend`: one watcher per mount that, for each session, waits for the first of the three triggers and says `Lost` once; `reconnect`; `unmount` while down ends the waiting calls first. The adapter turns a timeout while down into `STATUS_NETWORK_UNREACHABLE` and asks for no probe then.
  - `MountState::Reconnecting`, and the manager's loop in `Actor::reconnecting`: at once, then 1, 2, 4… 60 s; stops on E-AUTH, a host key changed, revoked or rejected, E-KEY-FORMAT, and a cancelled prompt (to *Disconnected*). Commands are answered as while *Mounted*.
  - The UI: `RowStatus::Reconnecting` (amber loader, not pulsing), the letter kept, *Unmount*, "Reconnecting… (on Z:)" on the page, "· 1 reconnecting" in the status bar, and *Unmount all* includes it. `SharedConnector` in `backend.rs` passes `session_ended` on: without it the app would never hear of keep-alive timeouts.
  - Test support: `crates/drivemount-winfsp/tests/support/proxy.rs` (a copy of the SFTP tests' proxy), and in `real_drive.rs` helpers that run `docker compose` in WSL and add a server user of the test's own.
- **For the owner to check:**
  - **A *Trust once* key stays trusted for the whole mount, reconnects included,** as otherwise every reconnect of such a profile would stop at a dialog. The next mount asks again, as the app makes a connector per mount. `an_unknown_server_is_asked_about_and_a_real_session_mounts` mounted the same backend twice and expected a second question; it now expects one, with a comment saying why.
  - **What stops the retries** goes a little beyond FR-REC-06's "auth and host key": a rejected or revoked key, E-KEY-FORMAT (the key file was replaced) and a prompt cancelled during a reconnect, all of which need the user. E-PATH-NOT-FOUND does not stop them, as a NAS volume can come back. `stops_retrying` in `actor.rs` is the one place.
  - **The first attempt goes at once,** then the waits of FR-REC-02. The spec's list reads as waits, so this only adds the first.
  - **A reconnect can still ask things** that the connector does not remember, such as a TOTP code. The prompt then appears with no mount having been asked for, which M2-04's notifications may want to explain.
- **Choices the plan left open (now in the spec, §5.5, §5.6, §5.7, §5.8):**
  - **No `ArcSwap`:** the session is in a `watch`, which both holds it and wakes the calls waiting for one.
  - **Retries below the deadline.** A read that meets a dead connection waits for the next session and goes again, within its own timeout. That is what lets a copy run across a server restart (FR-REC-05) rather than fail at the first `ConnectionLost`.
  - **`Health` is `Lost` once per loss and stays so,** until `reconnect` works. Before, it followed each probe back to `Ok`. Only the manager starts a reconnect, so a session can only be replaced after a `Lost`.
  - **A failed `reconnect` leaves the drive as it was,** with the letter held, for the next try or an unmount.
- **Worth knowing:**
  - **Creating a file can take more than one timeout while the connection hangs.** Seen in the first version of the cable-pull test: a create waited 7 s at a 3 s timeout, behind an open and a close (antivirus, probably) that each took their timeout, as WinFsp's `FineGuard` lets a `Create` in only once nothing else runs. Each callback kept to NFR-REL-03, and lookups and listings do not queue like this, so the test browses, as the plan's check says. M2-09's soak may show whether it matters.
  - **Waits while down still mark the deadline layer's suspect count,** as `DeadlineFs` cannot tell. The watcher skips those at the next session.
  - **Python on Windows writes `\n` as CRLF and turns `\a` in a plain string into a bell.** Both happened to my edit scripts. `.gitattributes` would have cleaned the first up on commit; the second broke a test path until found.
- **Checked:** the plan's three checks pass: `a_server_restart_during_a_large_read_comes_back_by_itself_and_the_hash_matches` (64 MiB, `docker compose restart -t 0 sshd` at a quarter of the way, SHA-256 equal, nothing asked again), `with_the_cable_pulled_browsing_fails_within_the_timeout` (every lookup and listing fails within 3 s + 2 s for 8 s, the last with `ERROR_NETWORK_UNREACHABLE`, then the drive works again), and `a_password_changed_on_the_server_is_an_auth_error_with_no_retries` (*Error* E-AUTH, the drive gone, no event for 5 s after). Also `a_large_read_carries_on_across_the_server_going_away_and_the_copy_matches` over SFTP in the test process, and the suites in **Status** above.
- **For later tasks:**
  - **M2-02:** "retry at once, reset backoff" needs a message to the actor while it waits in `reconnecting`'s backoff loop: a `Message::RetryNow` answered there by breaking out of the wait with `attempt = 0`, and ignored elsewhere. "Probe every *Mounted* SFTP mount" can reuse the suspect path: `DeadlineFs::mark_suspect` makes the watcher probe.
  - **M2-03:** the tooltip's counts are `ListState::counts`, which now has `reconnecting`. The *reconnecting* icon variant is any profile in `MountState::Reconnecting`.
  - **M2-04:** a toast belongs on *Error* after *Reconnecting* (FR-REC-06) and on *Error (Connection lost)* (FR-REC-07), not on a reconnect that worked (FR-NOT-02).
  - **M2-09:** the soak's iptables DROP is the real version of `Link::Stall`.
- **Next:** commit, then M2-02.

## 2026-11-08: M1-19 M1 exit verification

**Status: done locally, not yet committed. The owner checked H-07's items 1–5 (fine after one fix), and item 6, the Windows agent, passes.** The results and the owner's steps are in [spikes/m1-exit.md](spikes/m1-exit.md). Every automated item of plan §9.2 passes, though "in CI" cannot be met until H-02. `fmt`, `clippy --workspace -D warnings`, both script checks and the workspace's non-ignored tests pass (949 passing, 158 ignored). Against S-03: `mount_one.rs` 15/15, `drivemount_exe.rs` 3/3, `real_drive.rs` 7/7, `fsx` and `winfsp_tests` on `MemFs` and over SFTP. **Not run:** the Linux container check, as only Windows-only tests and an example changed. The other ignored suites were also not run, as no product code changed.

- **Added:** auth-method, jump-host and host-key tests through `examples/mount_one.rs`, including `ssh.exe -o BatchMode=yes` accepting what *Trust and save* wrote. Also a `taskkill /F` of `drivemount.exe` with a drive up, and 1 GiB and 10,000 small files in and out of a real drive with SHA-256 compared. `mount_one`'s `--answers-env` answers are now used in order across rounds.
- **The agent:** the `ssh-agent` service was disabled on this PC, and only an administrator can start it. The owner started it, and `the_windows_agent_mounts` (`mount_one.rs`) then passed: the key goes in through standard input and comes out again at the end. Pageant is not installed here, so it was not tried. The theme fix's `StyleMetrics.window-background` was deprecated, so it reads `Palette.background` now.
- **For M2-08: a new file costs a listing of its whole folder.** 10,000 files took 44 minutes to copy in, against 2.5 to copy out. Each create drops the parent's cached listing, and the next new name is looked up case-insensitively in a fresh listing. That costs ~50 µs per entry per file, so filling a folder is quadratic. It breaks NFR-PERF-07. The figures and the likely fix are in `m1-exit.md` §4.
- **H-07 found so far:** text boxes with no border under *System* in a dark Windows, as our theme read `unknown` as light while Fluent followed Windows. Fixed (`m1-exit.md`, H7-1). The screenshots taken so far all forced `--light` or `--dark`, so none of them showed it. `i-slint-core` (=1.18.1, already in the tree) is now a dev-dependency, as only it can set the system scheme in a test.
- **Next:** tick M1-19 in the plan, commit, and go on to M2.

## 2026-11-08: UI redesign (owner's request, not a plan task)

**Status: done, committed on `main`.** `fmt`, `clippy --workspace -D warnings`, the SPDX check and `cargo test -p drivemount` pass (170 unit tests, up from 161). Screenshots of `examples/main_window.rs` (list light and dark, empty, the connection page, the Add page) were taken and shown to the owner.

- **Size limit raised to 30 MB (NFR-PERF-03)** by the owner, to leave room for the UI and later features. `scripts/check-exe-size.ps1`, the spec and the README follow. `drivemount.exe` is now 15.27 MB (+0.40 MB for the font, icons and page), so it would have broken the old limit.
- **Look (spec §7):** a warm palette (`ui/theme.slint`), **Inter** Regular and SemiBold embedded (OFL, subset with `pyftsubset` to Latin and Latin Extended-A, 107 KB for both), 15 px text, and **Lucide** icons (ISC, 17 SVGs). The window's buttons are our own `AppButton`, while Fluent's text boxes, check boxes and drop-downs keep its blue focus line.
- **One-line rows:** status icon, name, button, letter. A click on a row opens the new **connection page** (§7.1.1), which replaces the list. It holds the state, the full error with what to do, the settings, *Edit* and *Delete*. The `···` button and double-click are gone. Space or Ctrl+I opens the page from the keyboard, and Esc leaves it. The address and any problem also show in a tooltip after 0.7 s. Its timer runs only while a row is hovered and the tip is not yet up.
- **Second round, from the owner's review:** the accent is grey-blue (`#44678C`, dark `#5B83B0`). The toolbar's *Add* is always there and the empty state has no button. The page has no *Open in Explorer* button (Ctrl+Enter and the menu remain). It is tighter (14 px, 5 px padding), with its buttons right under the card. The rows have 1 px separators. **The Add/Edit dialog is now a page** in the list's place, built like the connection page. `dialog.rs` is unchanged but for the room: both pages grow the window to 600 × 680, and it goes back once neither is up.
- **For the owner to check:**
  - The tooltip, by eye. The screenshots have no pointer over a row.
  - The page at 150 % scaling.
  - The page closes as soon as the delete question is answered *Delete*. If the engine then fails the delete, the row stays and the existing banner says why, but the page does not come back.
- **Not done:** the third-party licence file does not exist yet (NFR-LIC-04, M2). Inter's and Lucide's licences must go in it.

## 2026-11-06: M1-18 App wiring (branch `feat/m1-18-app-wiring`)

**Status: done locally, not yet committed; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `test` and both script checks pass on Windows. `clippy` and `test` for `drivemount-core` and `drivemount` also pass in a `rust:1.99.1` container. The workspace has 940 passing and 149 ignored. `drivemount`'s 161 unit tests passed 6 runs of 6, one of them on one thread. Against the S-03 server, `tests/mount_one.rs` (7), `tests/drivemount_exe.rs` (2) and `tests/real_drive.rs` (6) pass. **Not run:** the other ignored server and desktop tests, as nothing they use changed. `Cargo.lock` gains `tracing-appender`, `tracing-subscriber` and what they need, and no version of anything already there changed.

- **Added:** `drivemount_app::app` (`run`, `Setup`) and `app::engine`, `drivemount_app::logging`, `main`, `examples/mount_one.rs`, a span for each mount in `Actor::mount`. `examples/connect.rs` is now `app::run` on scratch files.
- **`drivemount.exe` is 14.88 MB against the limit of 15 MB: only 125 KB to spare (NFR-PERF-03).** It was the first build with the engine in it, and came out at 15.97 MB. Dropping `env-filter`, `ansi` and `tracing-log` saved 0.18 MB. The rest comes from `opt-level = "s"` for 44 crates of the window and its fonts in the root `Cargo.toml`, not for Slint's core and software renderer, and not for anything SSH or WinFsp. Nothing was measured for speed, which M2-08 should cover. **M2-03 and M2-04 will go over this.** The next things to try are `opt-level = "s"` for `i-slint-core`, then for everything but the crypto and drive code, or the owner raising the limit.
- **For the owner to check:**
  - **The close button quits and Esc minimizes,** whatever `close_to_tray` says, as with no tray until M2-03 a hidden window could not be got back. Quitting asks nothing until M2-06.
  - **A refused mount or a failed delete shows a new banner,** as M1-16's note asked for, since a row has no state for it. It goes when the next mount starts or the next delete works. Nothing else clears it. Its detail is `Display`, in English, like §7.3's.
  - **Log lines are in UTC,** and the day rolls at midnight UTC, which is an hour or two off local time in Poland.
  - **Only our own crates follow the *Log level* setting.** Others stay at Warn or below (NFR-SEC-02), and `russh` logs through `log`, which nothing now bridges, so its warnings are not in the file. §6.4 says so now.
- **Choices the plan left open:**
  - **The log is a small `RollingFile` of our own behind `tracing_appender::non_blocking`.** `tracing-appender`'s rolling has no size limit, and dates the live file's name, where §6.4 asks for `drivemount.log` and 5 MB. It keeps `drivemount.log` and `drivemount.log.1` to `.6`, and a log that cannot be written never stops the app. The background writer drops lines rather than wait if it falls 128,000 behind.
  - **Quitting waits 10 s for drives to go,** then 1 s for the rest of the runtime, then ends anyway, as a process that has ended leaves no drive (NFR-REL-04).
  - **The runtime has 2–4 workers,** by core count (§5.3).
- **Checked by hand:** the release `drivemount.exe` on scratch folders. A screenshot shows the window as it should be with the font crates at `opt-level = "s"`, the log is written, and it exits with 0 on close.
- **Not tried by me:** `mount_one` with an agent, keyboard-interactive, a certificate or a jump host, though it takes all of them: that is M1-19's. Real key presses and the file picker in `drivemount.exe` (as for M1-17), the banner by eye, a log really rolling in a running app (the tests call the writer directly), and a real day or 5 MB going by.
- **Known limits:**
  - **The log level is read at start,** until M2-05 adds the reload handle.
  - **`APPDATA` or `USERPROFILE` not set ends the program with only a line on stderr,** which a GUI binary has nowhere to show.
  - **A changed-key error can show its dialog twice** if the event channel overflows while it is the profile's latest state, as catching up applies the state again. It takes 256 events behind.
  - **Commands each go to a task of their own,** so a Mount and an Unmount sent in the same instant could swap. The UI's button changes only on events, so a user cannot do this.
- **For later tasks:**
  - **M1-19:** `examples/mount_one.rs` is what §9.2 asks for: `--config`, `--profile`, `--host-key`, `--secret-env`, `--answers-env`, `--login-key`. Secrets stay in memory and the file is not changed. `tests/drivemount_exe.rs` shows how to run the real binary on scratch folders through `APPDATA`, `LOCALAPPDATA` and `USERPROFILE`, and how to read and press through UI Automation with no real keys.
  - **M2-03, M2-06:** `UiCommand::HideWindow` and `CloseWindow` in `app/engine.rs` are where hiding and the quit question go.
  - **M2-05:** `logging::subscriber` is where the reload layer goes. `UiCommand::OpenSettings` only logs for now.
  - **M2-06:** the crash hook goes before `app::run` in `main.rs`, and `run` already logs an error that ends it.
  - **CI:** `real_drive.rs`, `mount_one.rs` and `drivemount_exe.rs` run in no job, as they need Docker and WinFsp on one machine, or a desktop. `wrong_arguments_are_exit_code_2` does run, and calls `cargo run` from inside the test.
- **Worth knowing:**
  - **A scoped `tracing` subscriber in a test loses events when other tests run in parallel.** A line first reached on a thread with no subscriber is cached as wanted by nobody. The span test failed every time beside the others and passed alone, so it is a process of its own, `crates/drivemount-core/tests/mount_span.rs`.
  - **A lagging `broadcast` receiver still gets the newest 256 events,** so what is lost is only a profile that has gone quiet, which is what the test has to look at.
  - **`servers.ps1` stops at the first line on stderr if its output is redirected,** as PowerShell 5.1 treats that as an error, and `docker compose` writes progress there. Done partway through a recreate, that left a container with a clashing name, which `docker compose down` and `up` cleared. Run it with no redirection.
- **The tests are checked too:** 27 faults injected by script (kept out of the repository), with a harmless change as a control, which passed. 22 failed a test at once. Of the other 5: 3 were test gaps, now closed, and all 3 faults now fail a test (a missed event for a quiet profile, a second Mount counted as a failure, the limit off by one). 1 did not apply through a mistake in the script, was corrected, and fails a test. 1 was dead code, removing the oldest file when a rename replaces it anyway, and is gone. The 22 were not run again after that, which changed those tests and the line removed.
- **Next:** M1-19.

## 2026-11-06: M1-17 Profile dialog and prompts (branch `feat/m1-17-profile-dialog`)

**Status: done locally, and the owner confirmed H-06 on 2026-11-06; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `test` and both script checks pass on Windows. `clippy` and `test` for `drivemount-core` and `drivemount`, and both script checks, also pass in a `rust:1.99.1` container, where the window does not exist. The window's and dialog's 127 tests passed 5 runs of 5 and once on one thread. The workspace has 913 passing and 140 ignored. **Not run:** the ignored server and desktop tests, as nothing they use changed. A release build of the preview is 11.42 MB against the limit of 15 MB (10.43 MB at M1-16). `Cargo.lock` did not change.

- **Added:** `apps/drivemount/src/ui/dialog.rs`, `form.rs` and `prompts.rs`, with `apps/drivemount/ui/dialog.slint` and `prompts.slint`. `MainUi::prompter()` gives `UiPrompter`, the `Prompter` for the engine. `drivemount_win::shell::show_in_explorer`, `caps_lock_is_on` and `pick_file`. `apps/drivemount/examples/connect.rs` runs the window with the real engine and a scratch configuration.
- **H-06, which the owner has checked and found good.** The confirmation was for H-06 as a whole, so it does not say which of the items under "Not tried by me" below were tried. To see it again, start the servers, then the window:

  ```bash
  tests\docker\servers.ps1 up
  ```

  ```bash
  cargo run -p drivemount --example connect -- --fresh
  ```

  Try `tester@localhost:2222/` with the password `tester`. The configuration and `known_hosts` are in `%TEMP%\drivemount-connect-preview`, secrets are only in memory, and `--fresh` empties that folder. Look at it at 100% and 150%, and walk through it by keyboard. `tests\docker\servers.ps1 down` stops the servers. `--example main_window` shows the same dialog with made-up connections, in `--light` and `--dark`.
- **For the owner to check:**
  - **The dialog and prompts are drawn inside the main window,** as the delete question is, which NFR-UX-02 allows. The default window has no room for a 480 × 580 dialog, so opening it grows the window to at least 520 × 620, and closing it puts the window back unless you resized it meanwhile.
  - **A new form's empty boxes are not marked until they have held something,** with Save off all the same. Marked from the start, the form opened in red, and the messages pushed Advanced out of view. §7.3 says so now.
  - **No *Remember* on a keyboard-interactive password,** which differs from §7.4.1 as first written, as `Prompter::keyboard_interactive` returns answers only. The *Password* method does remember, and its stored password answers that question (FR-SSH-07). Changing this means changing the trait.
  - **A password too long for Credential Manager** (1,280 UTF-16 units) is marked, and stops Save only if it is to be kept. It could otherwise only fail once the profile was saved.
  - **Advanced is drawn as `+ Advanced` / `– Advanced`,** as the mock-up's arrow is in no font Slint falls back to here.
- **Checked by hand against S-03, through `connect` and UI Automation,** at 100% and partly with `SLINT_SCALE_FACTOR=1.5`: *Trust and save* and no question on the next run, a wrong and a right password, save, mount (V:), a killed process leaving no drive, a passphrase key (`id_ed25519_pass`), the marks for `.pub` and `.ppk`, *Ask each time* with a password, `totpuser` with a real code, and the changed key from a test and from a mount, by editing `known_hosts`.
- **Not tried by me:** *Open file location* pressed, the real file picker, a walk through by real key presses (the tests send keys through the testing back-end), the Caps Lock hint on a real key, coming to the front from hidden or minimized, a real 150%, a jump host against a server, and the look of a profile locked while mounted, as the ⋯ menu is out of UI Automation's reach (tests cover the behaviour).
- **Known limits:**
  - **Typed passwords pass through Slint's `SharedString`,** which is not zeroed. They are cleared from the window's properties when the dialog or prompt ends, and copies may stay in memory until overwritten. Slint offers nothing better.
  - **§7.3's messages are `Problem`'s `Display`, in English,** not `@tr`.
  - **The Drive box's current line only gains "(free)" when the selection changes,** as the marks come after it opens.
  - **Closing the app with the dialog open** remembers the grown window.
  - **A key path is checked on a thread of its own at each edit,** and only the last answer counts. Nothing was measured, and typing is slow enough for it not to matter on a local disk. A slow network path just means more threads waiting for a moment.
- **For later tasks, M1-18:**
  - `MainUi` opens the dialog itself, so `UiCommand::Add` and `Edit` are gone. It sends `Save`, `Test`, `CancelTest`, `FindFreeLetters`, `PickKeyFile` and `OpenFileLocation`, and takes the answers through `save_finished`, `test_finished`, `set_free_letters` and `key_file_picked`. `examples/connect.rs` shows all of it working, and can be lifted.
  - **After a Save, call `set_config` before `save_finished`,** as the dialog closes on the latter and the list has to be right by then.
  - **Keep `pick_file` and `show_in_explorer` off the UI thread:** a plain `std::thread`, as the file dialog is modal and needs no runtime. Start the picker in `%USERPROFILE%\.ssh`.
  - **Dropping `MainUi` closes the mailbox,** which answers whoever is waiting with a cancel. Get `prompter()` before handing `MainUi` to the UI thread.
- **Worth knowing about Slint 1.18:**
  - **Wrapped text inside a nested layout counts as one line** in the outer layout's height. The changed-key dialog's buttons fell out of its panel that way, so its parts are separate `if`s in one layout. `the_panel_holds_all_it_shows_however_the_text_wraps` holds it.
  - **An element going away can take the focus with it, or a `changed` handler on it can.** A text prompt followed by another kind left Esc and Enter dead until Tab, a real bug found by hand. `the_next_prompt_has_the_keys_whatever_kind_came_before` holds it.
  - **The testing back-end's queries skip what is clipped,** so a test has to scroll a box into view first, and elements under an `if` are only found once the window has laid them out.
  - **`SLINT_SCALE_FACTOR` does not change winit's scale,** so a logical `set_size` comes out wrong under it. The dialog uses physical sizes.
- **The tests are checked too:** 24 faults injected by script (kept out of the repository), with a harmless change as a control, which passed. All 24 were caught. One of them hung a test rather than failing it, as `when_the_window_goes_whoever_is_waiting_is_answered_with_a_cancel` had one wait with no limit. It now has one, and that fault now fails two tests within the normal run time. The other 23 were not run again after that, which only changed that wait.
- **A trap in scripts:** Python's `subprocess.run(..., shell=True, capture_output=True, timeout=...)` on Windows kills only the shell, then waits with no limit for pipes the hung child still holds. It held the fault run for an hour and a half. Send output to a file, and kill with `taskkill /T`.
- **Next:** M1-18.

## 2026-11-05: M1-16 Main window (branch `feat/m1-16-main-window`)

**Status: done locally, and the owner confirmed H-06 on 2026-11-05; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows. `clippy` and `test` for `drivemount-core` and `drivemount`, and both script checks, also pass in a `rust:1.99.1` container, where the window does not exist, as `drivemount` only uses Slint on Windows. That run came before the last two tests were added, which only build on Windows. `drivemount` has 52 unit tests, of which 43 are the window's, which passed 5 runs of 5 and once on one thread. The workspace has 829 passing and 140 ignored. **Not run:** the other ignored server and desktop tests, as nothing they use changed. A release build of the preview is 10.43 MB against the limit of 15 MB. `drivemount.exe` itself does not use the window until M1-18, so its size check says little yet, and the SFTP and WinFsp code will add to that figure. `Cargo.lock` gains Slint and what it needs, 424 packages, and no version of anything already there changed.

- **Added:** `drivemount_app::ui`: `MainUi`, `UiCommand`, and `errors`, the one place of plan §11. The markup is in `apps/drivemount/ui/`. `apps/drivemount/examples/main_window.rs` shows it with made-up connections and a pretend engine. `drivemount_win::shell::open_web_page` and `is_on_a_monitor`.
- **H-06, which the owner has checked and found good. To see it again:**

  ```bash
  cargo run -p drivemount --example main_window
  ```

  It takes `--empty`, `--no-winfsp`, `--read-only`, `--light`, `--dark` and `--many`. Esc and the close button end it, as there is no tray yet. Commands go to the console. `Staging` always fails to mount, to show the error line. H-06 asks for it at 100% and 150%, and a walk through it by keyboard: Tab, arrows, Enter, Ctrl+N, Ctrl+E, Ctrl+Enter, Del, Esc.
- **Search and groups are dropped, by the owner's decision (2026-11-05),** as they would clutter the app. The docs no longer describe them: no search box, Ctrl+F, headers or Group box, and *Mount all* takes every unmounted profile. FR-PROF-09 is removed. `Profile::group`, its check and its tests are removed from the code too; a `group` key in an older file is ignored.
- **For the owner to check:**
  - **Five more advisories are ignored in `deny.toml`, all "unmaintained" and none a known flaw.** On Windows, only `pin-utils` is built at all, and only at build time, in Slint's macro and build crates. `ttf-parser`, `zvariant`, `zvariant_derive` and `zbus_names` are in Slint's Linux branch, which `cargo tree --target x86_64-pc-windows-msvc` confirms. `deny.toml` has to list them, as it looks at Linux too.
  - **`drivemount_app` is `deny(unsafe_code)`, no longer `forbid`,** as the Slint compiler's output has unsafe blocks and `forbid` cannot be lifted for one module. Only `ui::generated` has the exception. `main.rs` keeps `forbid`.
  - **`ui-state.toml`, not `config.toml`, holds the window's place** (spec §6.1). §7.1 asks for it to be remembered, and §6.1 had nowhere for it. `MainUi` owns it, so `drivemount-core` did not change.
  - **Small choices, now in §7.1:** *Unmount all* is in the toolbar, as FR-MNT-09 says and the mock-up does not show. The status bar also counts failures. *Unmounting* looks like *Connecting* with a disabled button. *Auto* shows no letter until mounted. A port other than 22 goes in the address as `user@host:2222:/path`.
- **Worth knowing about Slint 1.18:**
  - **There is no `tr!` for Rust,** whatever NFR-UX-05 said, now corrected. Text Rust has to show comes from the `Texts` global in `ui/texts.slint`, so M2-04's toasts will need a window instance to call it from, or the texts passed to them.
  - **`⋯` is in no font it falls back to here,** and left the button blank, so the button says `···`. `⚠`, `⚙` are fine. These were only seen on this Windows 10.
  - **`Path` needs the `software-renderer-path` feature,** which is off for size, so the status dots are built from rectangles.
  - **The testing back-end finds elements through debug info,** which `build.rs` turns on for the dev profile only, so `cargo test --release` would fail those tests.
  - **The ⋯ menu is a popup window of its own.** `PrintWindow` does not capture it, though the screen does.
- **What only looking found:** the first version passed all its tests with every row narrow and centred, and names cut to `…`, as a component not in a layout takes its preferred size. `a_row_fills_the_list_and_lines_up_with_the_others` now holds that. The tests say little about how it looks, which is what H-06 is for.
- **Checked by hand on the real window, and in no test:** screenshots at 100% and with `SLINT_SCALE_FACTOR=1.5`, in dark and light, with the banner, and the empty state. Real key presses reach it: arrows, Ctrl+E, Ctrl+N, Ctrl+Enter, Enter, Del and Esc, and Tab to the ⋯ button, Enter, Down, Enter gives `Edit`. A remembered place and size came back, and were saved again on Esc. **Not tried by me:** a real 150%, which H-06 covers, or two monitors with different scaling, a screen reader (the names are only checked through the testing back-end), a maximized window coming back, *System* following Windows's theme.
- **My own mistake:** the first script sending real keys did not check that the preview had the focus, and it did not. `{DOWN}` three times, Ctrl+E, Ctrl+N, Ctrl+Enter, Enter and Del went to whichever window was in front on the owner's desktop at about 20:39. The later runs checked before each key. Anyone scripting keys here should do the same, and an Alt tap is what lets a background process take the foreground.
- **Known limits:**
  - **E-INTERNAL has no *Open logs* button** (§7.8), and no logs exist until M1-18. The row says to see the log.
  - **E-HOSTKEY-CHANGED's dialog** (§7.4.3) is M1-17's. The row only says what happened.
  - **The hint for E-KEY-FORMAT is my wording,** as §7.8 only says "PuTTY conversion hint".
  - **Rows sort by preferred drive letter, then by name** (owner's change, 2026-11-05), by the letter the row shows (a mounted profile's real one, else its preferred one), with letterless *Auto* rows last, so a row moves when mounted or unmounted. Names sort by lower-case code point, so `Ż` comes after `z`.
  - **Rows are all instantiated,** not created as they scroll into view, because heights differ and the selection needs its place. `--many` shows 47, with the arrows keeping the selection in view, and nobody will have thousands. Nothing was measured.
  - **The connecting dot asks for frames while it is on screen.** Nothing else animates. NFR-PERF-05 is measured with drives mounted, not connecting, at M2-08.
- **For later tasks:**
  - **M1-17:** `UiCommand::Add` and `Edit(id)` are where the dialog opens. Its Esc comes first: the window's capture handler in `main_window.slint` deals with `question` only, so a dialog in this window needs the same. The delete question shows the way to disable what is behind one: `interactive` on each control, as Tab otherwise walks behind it.
  - **M1-18:** make `MainUi` on the UI thread, then call `set_config`, `set_read_only`, `set_setting_problems` (read from the `ConfigStore` before it goes into `ManagerParts`), `set_theme` and `set_winfsp_ready(drivemount_win::winfsp::detect().is_ready())`, and `show`. Send each `MountEvent` to `apply_event` through `invoke_from_event_loop`. If the broadcast says it lagged, read `status(id)` for each. Call `set_config` again after Save and Delete. `open_in_explorer` and `open_web_page(WINFSP_DOWNLOAD_URL)` are `ShellExecuteW`, so keep them off the UI thread. **`mount` and `delete` can fail with nothing in the window to show it:** a failed Delete in particular needs somewhere to go, and there is no way yet to put an error in the window other than a row's *Error* state. `CloseWindow` means hide or quit by `close_to_tray`. `HideWindow` with no tray until M2-03 would strand the user, so minimize or ignore it till then.
  - **M2-01:** add `Reconnecting` to `RowStatus` and `ProfileItem`'s match, with its line. Those matches have no wildcard, so the compiler will point there.
  - **M2-03:** the tooltip's counts must equal the status bar's: use `ListState::counts`, which would need to be reachable from there.
  - **M2-04:** take toast text from `ui::errors::shown_error`.
- **The tests are checked too:** 25 faults injected by script (kept out of the repository), with a harmless change as a control, which passed. 23 failed a test at once. The other 2 were test gaps, now closed, and both faults now fail a test: the names in the sort test sorted the same with or without case, and the test of a click taking the focus used an arrow key, which works wherever the focus is. The 23 were not run again after that, which only added a test and changed one test's names. Not injected: the ⋯ menu, which no test opens, and `is_on_a_monitor`'s use.
- **Next:** M1-17.

## 2026-11-05: M1-15 `MountManager` (branch `feat/m1-15-mount-manager`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows. `clippy` and `test` for `drivemount-core` and `drivemount`, and both script checks, also pass in a `rust:1.99.1` container. `drivemount-core` has 206 tests, of which 102 are new, 97 of them for the manager, which passed 25 runs of 25. `drivemount` has 9 unit tests and 6 `#[ignore]`d ones in `apps/drivemount/tests/real_drive.rs`, which go through the real factory, a real login and real drives against the S-03 server, and passed 3 runs of 3 on the final code. The workspace has 784 passing and 139 ignored. **Not run:** the other ignored server and desktop tests, as nothing they use changed. **Not tried through the manager at all:** a jump host and a key file against a real server, each of which has unit tests of the conversion and its own tests below it. Explorer was told about the new drives, but nobody looked at it. `Cargo.lock` gains only `drivemount-core`'s and `drivemount`'s new uses of crates already in the tree.

- **Added:** `drivemount_core::manager`: `MountManager`, `ManagerParts`, `BackendFactory`, `DriveLetters`, `MountEvent`, `MountState`, `MountDetail`, `MountRefused`, `ProfileChangeError`. `Profile::slug`. `MountBackend::take_remembered`, with a default of none, and `MountError::NoFreeLetter`. `apps/drivemount` now has a library, `drivemount_app`, with `backend`: `SftpWinFspFactory`, `SystemDriveLetters`, `default_known_hosts`, and a `build.rs`. The rules are in spec §5.5 and §6.2.
- **For the owner to check:**
  - **Profiles from a newer config file can be mounted, with Save and Delete off.** This is the question M1-14 left open. **Confirmed by the owner, 2026-11-05.** A newer version may have changed what a field means, but the alternative is an app that does nothing until it is upgraded. **To reverse it,** make `Newer` false in `may_mount_while_read_only` (`crates/drivemount-core/src/manager.rs`) and change `profiles_from_a_newer_file_may_be_mounted`: nothing else depends on it, and the refusal, `MountRefused::ReadOnly`, is there. §6.1 has a sentence to take out too. Profiles in `invalid_profiles()` and `unreadable` are never mounted.
  - **Cache and keep-alive are locked while mounted,** though FR-PROF-08 lists them neither as locked nor as editable. A drive takes them when it starts, so a change could only mislead. The lock also holds while *Connecting*.
  - **A changed host or user keeps the stored password,** so it is sent to the new server at the next mount. §6.2 only asks for deletion on unticking and on delete. Deleting it would make correcting a typing mistake in a host name ask for the password again. Tell me if you would rather have that. A changed key file does lose its passphrase, as a wrong one is E-AUTH with no second prompt.
  - **The slug is the name in lower-case ASCII plus 8 hex digits of the id,** `nas-backup-6f1c2c1e`, rather than the name as it is. M1-13's note thought the name could do, but "a b" and "a-b" would then fight over a slug if it were cleaned up, and left alone a trailing dot would be dropped by Windows and a long Unicode name could outgrow the prefix. `Zażółć M1-15 #1` mounted as a test; its slug is `za-m1-15-1-…`, which only `net use` shows. Explorer shows the label.
  - **"Next free letter" (FR-MNT-04) is the highest one free,** as for *Auto*, so M: taken goes to Z:, not L:.
  - **Ticking *Remember* in a prompt turns on the profile's `remember`,** as otherwise the next Save would delete what was just stored. In a read-only file the secret is still stored, and the flag stays off, until a Save.
  - **Test connection stores nothing,** whatever is ticked in a prompt, as the profile may never be saved. It uses what is in the dialog's boxes first, then what is stored.
  - **Written here rather than at M1-18:** the real `BackendFactory`, because M1-15's notes needed it (`read_only`, `threads`, the slug, `take_remembered`, one connector per mount). M1-18's row says so now. `MountError::NoFreeLetter` also differs from M1-02's note, which expected an allocator error of its own: one enum is simpler for the UI.
- **Choices the plan left open (now in §5.5 and §6.2):**
  - **A letter is held from when it is chosen until the mount ends.** `is_letter_free` cannot do this alone: until a drive is up its letter looks free, so 5 profiles mounting at start would all choose Z:. This is what FR-MNT-08 needs from here. M2-07 adds the rest.
  - **A letter the backend finds taken** moves on with the same backend, whose connector remembers what was typed, so nothing is asked twice. The first version of this had a guard for the *fail* setting, which injecting faults showed to be dead: the allocator gives the same answer.
  - **Secrets go before the file changes,** on Save and Delete. A failed write then costs a question at the next mount. The other way round, secrets could stay under a profile nothing refers to any more.
  - **An unreadable entry's secrets stay if anything else in the file uses that id,** as "a second use of an id" is one way to be unreadable, and those secrets belong to the good profile. Written up in M1-14's list as a plain `delete_all(id)`, which would have lost them.
  - **Commands are methods on `MountManager`,** not messages: each goes to its profile's task itself. M1-18's `mpsc` from the UI only has to call them. `mount` answers whether it started, and the outcome is an event.
  - **Unmount while *Connecting* cancels,** and while *Unmounting* commands wait, so a Mount right after an Unmount works.
  - **A secret that cannot be stored** goes to the log, as the drive is up by then. It costs a question at the next mount, and the box stays unticked. Too long for Credential Manager is the only likely cause, and M1-17 can warn about that first.
- **Known limits:**
  - **`Health` only ever follows the suspect signal (M1-12c's note),** so *Error (Connection lost)* happens only after a timed-out call and a failed probe, not when a connection simply drops. A profile with `auto_reconnect` stays *Mounted* with calls failing, until M2-01.
  - **`test` reads Credential Manager on an async thread,** as it is one quick local call, where `create` is kept off them. A store error costs a question at either, and goes to the log.
  - **`Connecting` carries no letter,** as the mount may yet move. The row shows it from *Mounted*.
- **For later tasks:**
  - **M1-16:** `subscribe` before sending commands. `status(id)` gives the latest, `config()` the rows, `read_only()` the banner. `MountEvent::detail.instead_of` is "Y: (Z: was in use)". Delete asks first; the manager does not. `delete_unreadable` takes the entry from `Config::unreadable`. The §7.8 codes go by `MountError`'s variants, and plan §11's one place for them is still not there.
  - **M1-17:** `save(profile, secrets)` takes the dialog's password boxes, and checks §7.3 itself, reading the key file. `ProfileChangeError::Invalid` has the same `FieldError`s as the dialog's own check. `StoringSecret` means **the profile was saved.** `test(profile, typed)` takes what is in the boxes. **A dialog must close when its `Prompter` future is dropped,** or Cancel leaves it open (FR-MNT-11's 1 s only covers the state).
  - **M1-18:** put `ManagerParts` together, with `CredentialStore`, `SftpWinFspFactory`, `SystemDriveLetters`. `MountManager::new` needs the runtime. Call `shutdown` on quit. Take `#![allow(linker_messages)]` out of `main.rs` once it calls WinFsp: `build.rs` is already there, so M1-12a's note is done.
  - **M2-01:** the Reconnecting rows go in `Actor::mounted`, where the `auto_reconnect` branch only logs. `SftpDrive` keeps one connector, so what it remembers is there.
  - **M2-04/M2-07:** a toast belongs on each `Error` event and each first event with `instead_of`. *Mount on start* and *Mount all* are `mount` for each; prompts must queue in the `Prompter`.
  - **CI:** `real_drive.rs` runs in no job, as it needs Docker and WinFsp on one machine. The Windows job builds it, and it skips itself there as `#[ignore]`d.
- **The tests are checked too:** 75 faults injected by script (kept out of the repository), with a harmless change as a control, which passed. 3 did not apply at first, through mistakes in the script, and were corrected and run again with one more, and all 4 fail a test. Of the 72 that did, 67 failed a test at once, the 4 about real wiring through `real_drive.rs`. Of the other 5:
  - 2 were test gaps, now closed, and both faults now fail a test: a profile's own letter not being held, and a backend outliving the news that its mount had ended. That second one is worth knowing for the next test like it: `#[tokio::test]` has one thread, so a task finishes what it is doing before the test looks, and a check afterwards cannot see the order. `MockBackend`'s `Drop` now looks at the events itself.
  - 1 was the dead guard above, now removed, with its companion fault.
  - 2 stay uncaught and are harmless: skipping the read-only check before marking a profile, as `save` refuses anyway and only a log line differs, and `ManagerGone` going back to the idle loop, which ends at once for the same reason.
  - The 67 were not run again after those last changes, which took out the guard, added 2 tests and changed how the tests look at the backend going.
- **My own mistake, for whoever works here on Windows:** a very long shell command fails to start at all (`ENAMETOOLONG`), and a PowerShell `'a', 'b' + "c"` in an array makes one element of two, which is what one of those 3 faults tripped on.
- **S-03:** I started the servers for this and stopped them after, with `servers.ps1 down`. No compose change.
- **Next:** M1-16.

## 2026-11-05: M1-14 `ConfigStore` and `SecretStore` (branch `feat/m1-14-config-store`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows. `clippy` and `test` for `drivemount-core`, and the `SecretStore` tests of `drivemount-vfs`, also pass in a `rust:1.99.1` container (one fewer test there, as a non-Unicode path is only a Windows test). `drivemount-core` has 104 tests, of which 49 are new, and the workspace has 673 passing and 133 ignored. **Not run:** the ignored server and desktop tests, as nothing they use changed, and the exe size check, as `drivemount.exe` does not use this yet. `Cargo.lock` gains `toml` and `toml_writer` and what they need.

- **Added:** `drivemount_core::config`: `ConfigStore`, `Config`, `Settings` and its enums, `UnreadableProfile`, `ReadOnlyReason`, `SaveError`. `drivemount_vfs`: `SecretStore`, `SecretSlot`, and `MemorySecretStore` under `testing`. `drivemount_win::credentials::CredentialStore`. Spec §6.1 now has the rules below, and §5.2 and NFR-REL-05 have changed.
- **Settled from M1-13's list:**
  - **A separate record type** (`config/record.rs`), so the model still knows nothing of serde. The store keeps each profile's record under its id, and takes unknown keys, and `key_path` and `remember` for a method with no use for them, from there on saving. So `Profile` gets no `extra`, and a caller only handles the model.
  - **One bad profile does not make the file read-only.** Each entry is read on its own. One that does not fit the model (`port = 70000`, `protocol = "smb"`, a second use of an id) goes to `Config::unreadable`, is written back as it was, and goes only if the caller takes it out of that list. One that fits but breaks a rule (`keepalive_secs = 9999`) loads, for the dialog to mark. A bad setting takes its default, and is in `setting_problems()`.
  - **`validate_profile` is not run by loading.** `Config::invalid_profiles()` runs it when asked, with a `read_key` that says yes, so only a key's name is looked at, and a key on an unplugged drive is fine. It cannot go stale, as it holds nothing.
- **For the owner to check:**
  - **`ReplaceFileW` became `MoveFileExW`** in NFR-REL-05, because the plan says `persist`, and `drivemount-core` has no Windows calls. Both replace the file by name. The difference is that the new file takes its permissions from the folder, not from the old file, which does not matter in `%APPDATA%`.
  - **`SecretStore` is in `drivemount-vfs`, not `drivemount-core`** (§5.2 updated). `drivemount-win` implements it, and §5.2 has `drivemount-win` and `drivemount-core` not depending on each other. `SecretSlot` moved there too, and `drivemount_win::credentials::SecretSlot` still works. Errors stay `io::Error`, as nothing needs more.
  - **Comments in a hand-edited file are lost at the first save,** and known keys are put in §6.1's order. Unknown keys are sorted. §6.1 only asks for unknown keys to be kept. Keeping comments means `toml_edit`, which is a larger change, and `op_timeout_secs` and `winfsp_threads` can only be set by hand, so tell me if it matters.
  - **A newer file still shows its profiles,** read by this version's rules, and can't be saved. §6.1 only says read-only. **Open question:** may they be mounted? A newer version may have changed what a field means. I would allow it, as the alternative is an app that does nothing until it is upgraded. M1-15 decides, as `read_only()` is all it has to look at.
  - **A migrated file is written at the first save,** not on opening, so starting the app writes nothing and a full disk cannot stop it. §6.1 says so now.
  - **A file with no `schema_version` is damaged,** including an empty one, which is what a crashed editor leaves. So is `schema_version = 0`.
  - **A bad setting is replaced at the next save,** rather than kept. A `theme` from a later version without a schema bump would be lost, but a schema bump is what that should have.
  - **Edits made while the app runs are lost at the next save,** unless they broke the file: then the save is refused, and neither the file nor the backup changes.
  - **A key the user types in by hand, like `password = "…"`, is kept like any unknown key,** and copied to the backup. NFR-SEC-02 is met for what this program writes.
- **Two bugs the tests found, worth knowing at each `toml` upgrade:**
  - `#[serde(flatten)]` buffers values, which turns a date into a table. `ProfileRecord::read` puts the exact values back from the raw table (`restore_exact_values`). `unknown_keys_survive_saving_at_every_level` covers it.
  - The writer lets `u64` above `i64::MAX` through, as text the parser refuses, so one huge `keepalive_secs` from a caller would have damaged the file. `save` now reads its text back before writing, and gives `SaveError::WouldNotLoad`.
- **The tests are checked too:** 40 faults injected by script (kept out of the repository), with a harmless change as a control. 36 failed a test at once. Of the other 4:
  - The BOM step was dead code, as `toml` already skips one, so it is gone and the test stays.
  - `what_is_kept_follows_each_save` closes a test gap.
  - Writing in place instead of replacing passed, so `the_file_and_its_backup_are_replaced_not_written_into` was added. It uses a hard link, which still sees the old file if it was replaced. A reader thread looking for half a file was tried first: it did not catch the fault in 30 saves, and took 3 s.
  - **Still open:** treating any read error as "no file" at save time passes, as the only way to cause one here, a folder in its place, also fails the write. A file that can be replaced but not read would be overwritten if this were wrong. The code is right, but no test holds it.
  - Flushing with `sync_all` was not injected, as only a power cut would show it. Nor were `Display` texts, beyond the one §6.1 gives.
- **For later tasks:**
  - **M1-15:**
    - `ConfigStore::open(path)` never fails. `default_path()` is `None` without `APPDATA`. `save` is blocking and flushes twice, about 100 ms in all here, so keep it off the UI thread.
    - **Check `read_only()` first:** the Save commands should be off, and `save` refuses anyway. The Save command also calls `validate_profile`, as `save` does not check §7.3.
    - **Don't mount** what is in `Config::invalid_profiles()`, nor `Config::unreadable`, which holds no model. Deleting an unreadable one means removing it from the list and, if `id` is `Some`, `delete_all(id)` (FR-PROF-07).
    - **Secrets:** take an `Arc<dyn SecretStore>`, with `CredentialStore` in the app and `MemorySecretStore` (`drivemount-vfs`'s `testing`) in tests. A `remember = true` left in the file for `agent` or `ask` means nothing, and the model does not show it, so §6.2's deletion when a method changes must look at the old and new `SftpAuth`.
    - **A save can fail for a moment:** another program with the file open without sharing delete, such as a virus scanner or an editor, makes `MoveFileExW` fail. `SaveError::Io` leaves the store writable and `config()` as it was, so the change can be tried again. There are no retries here.
  - **M1-16:**
    - **Show `read_only()`,** which has `Display`, as the error NFR-REL-05 asks for. §7.8 has no code for these yet. The texts are English, like M1-13's. The `Damaged` detail is what `toml` says, and is several lines long with a line of the file. `backup_path()` is there to point at, though nothing restores it.
    - **Unreadable profiles need a row,** or nobody can tell why a profile went away. `name` and `id` are `Option`s. `problem` is `serde`'s text, like "invalid value: integer `70000`, expected u16", without the key.
    - `setting_problems()` and the `invalid_profiles()` of a profile are worth a line each.
  - **M2-05:** `save` does not check a setting's range; the checks are only in reading the file. `Settings::winfsp_threads` of 0 means the number of cores.

## 2026-11-05: M1-13 Profile model and validation (branch `feat/m1-13-profile-model`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `clippy` and `test` for `drivemount-core` also pass in a `rust:1.99.1` container. `drivemount-core` has 55 tests, all unit tests, of which 2 are property tests. The workspace has 618 passing and 133 ignored. **Not run:** the ignored server and desktop tests, as nothing they use changed, and the exe size check, as `drivemount.exe` does not use this crate yet. `Cargo.lock` gained only `drivemount-core`'s new dependencies, all already in the tree.

- **Added:** `drivemount_core::profile`: `Profile`, `Protocol::Sftp(SftpProfile)`, `SftpAuth`, `JumpHost`, `JumpAuth`, `DriveChoice`. `validate`: a `check_*` function per rule of spec §7.3, a `parse_*` for each text box whose value is not text, and `validate_profile` for a whole profile. Errors are `FieldError { field, problem }`, and `Problem`'s `Display` is the text to show. `paste`: `parse_pasted_host`. Spec §7.3 now holds the messages it did not have, and the rules below.
- **Not everything is pure:** whether a key file exists cannot be. `read_key_head` is the one function that touches the disk, and `check_key_file` and `validate_profile` take it as a parameter, so tests pass a fake. It reads 8 KiB at most, into a `Secret`.
- **For the owner to check:**
  - **A real OpenSSH key named `.ppk` cannot be selected,** though `drivemount-sftp` would connect with it, as it goes by content. FR-SSH-03 says selecting a `.ppk` disables Save, so the name is enough. Renaming the file gets round it.
  - **No user in the Jump host box means the profile's own user,** as with `ssh -J`, since §7.3 has `[user@]` as optional and FR-SSH-11 needs a user. So `JumpHost::username` is an `Option`, where §6.1 shows it always set.
  - **Rules added to §7.3:** control characters are refused in a name, as they are in a Windows file name, and spaces around a name do not make it a different one. A remote path above the root (`/..`) is refused, as it could never be opened.
  - **Hosts refused for now:** an IPv6 scope (`fe80::1%4`) and a non-ASCII name (`żółw.pl`, which needs `xn--…`). Neither was tried against the connector, and either is a small change. `_` is allowed, although not legal DNS.
- **Beyond FR-PROF-05, since these are what people will paste:** the scp form the main window shows (`user@host:/path`, `user@host:~`), `%XX` in a URL, IPv6 in or out of brackets, and a domain in a user. A password in the text is dropped, and `PastedHost` has no field for one. `None` means nothing is split. Only `sftp://` is taken as a scheme, as the spec says, so `ssh://` is left in the box and marked.
- **What Save does not know:** the key check only reads the start of the file, as `drivemount-core` cannot depend on `russh`. A 1024-bit RSA key or an encrypted form `russh` cannot read (M1-08b) saves, and gives E-KEY-FORMAT at connect. The private-key headers were copied from `russh`'s decoder, which also skips text before the header, so the check does too. **At each `russh` upgrade,** compare them with `PRIVATE_KEY_HEADERS`.
- **The tests are checked too:** 59 faults injected by script (kept out of the repository). 58 failed a test at once. The other was a test gap, now closed: control characters in pasted text, as the only case also had a space. A harmless change as a control passed, as it should.
- **My own mistake, for whoever injects faults:** proptest saves failing seeds in `proptest-regressions/`, next to the crate, so a fault's seeds stay and can fail the next run, which then looks like a caught fault. Clear the folder after each fault, and keep a control. Restoring a file with `mv` can also leave the old test binary in use, as cargo goes by the file's time. The first control did show that `valid_parts_come_back`'s generator could make `/..`, which would have failed at random in CI. Fixed.
- **For later tasks:**
  - **M1-14:**
    - **The model has no serde,** on purpose. §6.1 is flat (`protocol`, `auth`, `key_path`, `remember`, `drive_letter`), and the model is enums, so a separate record type for the file looks simplest. `remember` only exists on `SftpAuth::Password` and `KeyFile`, and `key_path` only on `KeyFile`: for `agent` and `ask` they have nowhere to go, so a file's value is lost on save unless the record keeps it. `parse_drive` reads `drive_letter`, and `check_drive` takes the result. Blank `group` should load as `None`.
    - **`Profile` has no `extra` yet,** so that is M1-14's to add, or to keep in the record type.
    - **Don't refuse a file over one bad profile by accident.** With `port: u16`, `port = 70000` in a hand-edited file fails to parse, and that means read-only mode for all of it unless the record uses a wider type. The same goes for `cache_ttl_secs` and `keepalive_secs` being out of range, which do parse. Whether to run `validate_profile` on load is M1-14's choice; if so, don't let it read key files, as a key on a drive that is not plugged in is not a broken config. Pass a `read_key` that says yes.
    - **`JumpAuth::Password` has no `remember`,** as §6.1 has none for a jump host. Whether `DriveMount:<uuid>:jump-password` exists is all there is.
  - **M1-15:**
    - `apps/drivemount`'s `BackendFactory` turns this `SftpProfile` into `drivemount_sftp`'s, which has the same name and holds secrets and limits as well. A jump host with no user takes `username.clone().unwrap_or(profile's)`. `DEFAULT_*` are the same as the file's defaults.
    - **The slug:** a name that passes `check_name` has no backslash, which answers M1-12c's note, but it can have spaces and non-ASCII. Names are unique ignoring case, so slugs can be too.
    - The Save command should call `validate_profile` too: `others` may include the profile itself. FR-PROF-08's lock is not here.
  - **M1-17:**
    - **Call `validate_profile` off the UI thread,** or at least the key check: `read_key_head` on a network path that is down can take a while.
    - `parse_pasted_host` fills only the parts that are `Some`, leaving the others. Trim Name and Group before storing, and store a blank Group as `None`: the checks ignore spaces around a name, but keep what they are given.
    - The `Problem` and `DriveWarning` texts are English `Display`s, and plan §11's one place for localised text does not exist yet, as M1-12c noted.

## 2026-11-05: M1-12c `drivemount-winfsp` mount lifecycle and test harness (branch `feat/m1-12c-winfsp-lifecycle`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). The owner ran `tests/explorer.rs` on 2026-11-05 and reports all fine: the drive appears and goes without restarting Explorer, with its name, the network-drive icon and *Network locations*, and no stall seen. The drive is only up for moments in that test, so a longer look at the icon and grouping, and real programs on the drive, come with H-07 (M1-19). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows. The workspace has 563 passing and 133 ignored. `tests/lifecycle.rs` has 26 tests, which passed 15 runs of 15 before and after the last changes to them. The drive tests also pass with `DRIVEMOUNT_TEST_SERVER=sftp`. **Not run:** the Linux container check (`drivemount-win` and `drivemount-winfsp` are still `#![cfg(windows)]`, tests included), the ignored server tests, as `drivemount-sftp` did not change, and the exe size check, as `drivemount.exe` does not use this crate yet. `Cargo.lock` gained only `drivemount-winfsp`'s new dependencies, all already in the tree.

- **Added:** `WinFspBackend<C: Connector>` with `MountBackend`. What was `WinFspBackend` is now `Volume`, the drive alone. `drivemount-win`: `set_drive_label`, `forget_drive_label`, and `notify_drive_added` and `notify_drive_removed` now also send Explorer the message. Tests: `tests/lifecycle.rs`, `tests/explorer.rs`, `tests/winfsp_tests.rs`, `tests/support/sftp_server.rs`. `scripts/get-winfsp-tests.ps1`, `scripts/install-winfsp.ps1`, `tests/winfsp-tests-exclusions.txt`, and a `drives` job in CI. `drivemount-winfsp` now depends on `drivemount-win` (spec §5.2 updated).
- **Decided by the owner, 2026-11-05: about 1.2 s to hide a drive is acceptable,** so FR-MNT-06's criterion now says so, with 1 s for showing as before. No more tuning is planned. The measurements: read from Explorer's own window through UI Automation, on a quiet machine, with the window already open and timed from when `mount` or `unmount` returned. One look at the window costs about 100 ms of that.
  - **Showing:** mostly 720–900 ms, with one 1462 ms. Within the limit, usually.
  - **Hiding:** mostly 1100–1340 ms, with a few near 550 ms. WinFsp's own `memfs` killed by script measured 585–810 ms with the same message, and why ours is slower was not found.
  - Tried without effect on hiding: `SHChangeNotify` before, after or not at all; `SHCNF_FLUSHNOWAIT`; 150 and 400 ms of waiting before telling Explorer; leaving the registry key; `SHCNE_UPDATEDIR` on "This PC".
  - `tests/explorer.rs` allows 3 s, so it catches Explorer not being told without failing on a slow moment, and prints what it measured.
  - **Twice, something much slower was seen, cause unknown.** Once Explorer did not answer UI Automation for 10–20 s (a round read 9982 and 20180 ms). Once `a_running_explorer_shows_the_name_and_hides_it_within_a_second` failed its 3 s limit, right after `winfsp-tests` had run; its details were not kept. The next 12 rounds were fine, and the owner saw nothing of the kind. Watch for it at H-07.
- **Explorer, settled (spec §5.8):**
  - **`WNetAddConnection2W` through `WinFsp.Np`, the plan's first candidate, does not work:** error 67 for `\\drivemount\<slug>`, as the provider only takes classes registered as launcher services under HKLM. That needs administrator rights, which the portable zip does not have.
  - **`SHChangeNotify` alone does nothing for an added drive,** agreeing with the spike. A `BroadcastSystemMessage` with `BSF_POSTMESSAGE` returns 0, as a message with a pointer cannot be posted.
  - **`SendMessageTimeoutW` to `Progman`, 500 ms, `SMTO_ABORTIFHUNG` works,** for open and new windows, and leaves no ghost. `Shell_TrayWnd` does nothing. It goes to one window, so a suspended program cannot hold it up as it did the spike's broadcast.
  - **`_LabelFromReg` works,** Polish included, and a renamed profile shows at its next mount. Removed on unmount, along with the key Explorer keeps.
  - **Gotcha: Explorer's `Folder.Items()` is not what the window shows.** Calling it makes Explorer learn of the drive, and then new windows list it after it has gone, until told. An early experiment was fooled by this. Measure with UI Automation, on a letter Explorer has not seen.
- **Known limits, not fixed:**
  - **After a crash nobody tells Explorer,** so an open window can list a dead drive until that letter is next mounted or unmounted, and the label stays until then. The letter itself goes (`a_killed_process_leaves_no_drive`).
  - **Windows set to open folders in a separate process** were not tried: the message reaches only the desktop's process.
  - **`##drivemount#t…` keys in `HKCU\…\MountPoints2`:** Explorer makes one for any drive it sees, so `Volume` tests, which do not remove them, leave some. Older ones from earlier sessions are still on this PC, deliberately not touched: they are harmless, and can be deleted by hand.
- **Choices the plan left open:**
  - **`Volume` is split from the backend** so that the 150-odd drive tests do not tell Explorer about each drive.
  - **Cancelling is dropping the future,** at any point. A drive started by then is in the blocking task's output, and goes with it unread.
  - **`Health` only follows the suspect signal.** A first attempt also raised suspect on `ConnectionLost`, which broke `other_errors_pass_through_without_suspicion`. That test is right, as FR-REC-01 keeps transport errors as a trigger of their own, so it was taken out. **So a dropped connection fails calls with the right error, and `Health` stays `Ok` until M2-01.**
  - **`unmount` never fails** over a flush or close: the drive has gone by then, and nobody is left to tell. The log has it.
- **The harness:** `DRIVEMOUNT_TEST_SERVER=sftp` runs `read_path`, `write_path` and `fsx` over `SftpFs`, SSH and a socket, to a `russh` server in the process, over the same `Probe` and `MemFs`. Almost everything passed at the first try. 6 tests skip themselves there with a reason, as their fault cannot cross the wire or a hung request stays at the head of a server that answers in order, as OpenSSH's does. 2 compare times to the second, as SFTP v3 has no less. It is not OpenSSH: things only a real server can show still wait for M2-09, such as rename and delete with handles open on Windows OpenSSH.
- **`winfsp-tests`** (2.2.26286, fetched with the owner's approval, pinned by hash, which matches what GitHub publishes): each test alone, in its own folder, 120 s at most. **MemFs 65 of 94; SFTP 63 of 94.**
  - Started from no exclusions. Each of the 29 was read against the assertion that fails, in WinFsp's source at v2.2B5: attributes SFTP cannot keep, allocation, per-file security, reparse points, EAs, streams. `wsl_stat_test`'s reason is the least examined, and says so. 2 more over SFTP only: whole-second times, and 200 created files held open against `MAX_OPEN_FILES` of 112.
  - Excluding `setfileinfo_test` for its hidden attribute also loses the rest of that test. `tests/write_path.rs` covers times and sizes.
  - Its README warns it can lock up a machine or leave unkillable processes. Neither happened here, and only `stream_dirnotify_test` hung, and was killed.
- **The tests are checked too:** 22 faults injected by script (kept out of the repository). 19 failed a test at once, the Explorer ones through `tests/explorer.rs`, which CI cannot run. Of the other 3: 2 were test gaps, now closed, and both faults now fail a test (the limit on closing many files at once, and dropping a mounted backend). 1 changed nothing, `threads + 0`, so what the setting does is only known to reach WinFsp by reading the code.
- **My own mistake, for whoever runs Explorer tests:** the first `tests/explorer.rs` killed its PowerShell, which left 8 "This PC" windows open on the owner's desktop, and made the times grow from run to run. All 8 were closed, and the script now ends through its input. Numbers above are from after that.
- **For later tasks:**
  - **H-07:** repeat spike M0-1's manual checks, as the drive's security descriptor changed in M1-12a (see there).
  - **M1-15:** the backend already tells Explorer, so the manager need not (spec §5.5 updated). Pass `read_only` and `threads` in `VolumeConfig`. `slug` must have no backslash: nothing checks it here.
  - **M1-18:** `drivemount.exe` needs `drivemount-winfsp`'s `build.rs` call (noted in M1-12a).
  - **M2-01:** add transport errors and keep-alive misses to `Health`. `close_left_open` is where handles end up today.
  - **M2-08:** creating a file holds a remote handle until it closes, so a program can hold 112 new files at most over SFTP.
  - **CI:** `scripts/install-winfsp.ps1` needs administrator rights on the runner unless WinFsp is already there. Only its "already installed" path has run: the install itself is untested, as it would have reinstalled WinFsp here. The hash is what GitHub publishes for the MSI.

## 2026-11-05: M1-12b `drivemount-winfsp` write path (branch `feat/m1-12b-winfsp-write`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `clippy` and `test` for `drivemount-vfs` and `drivemount-winfsp` also pass in a `rust:1.99.1` container, where `drivemount-winfsp` is empty. `drivemount-winfsp` has 179 tests: 23 unit tests and 156 that mount real drives through WinFsp: 51 in `tests/read_path.rs`, 103 in `tests/write_path.rs` and 2 in `tests/fsx.rs`. One is `#[ignore]`d, `a_gibibyte_round_trips`, for its memory; it passes. The mounted tests passed 30 runs of 30 in a row on the final code. The exerciser passed 100k operations on its usual seed, before the last small change, which removed a flag, and 10k on 5 other seeds earlier still; since that change it has run in those 30 runs at 10k. The workspace has 534 passing and 128 ignored. The ignored server tests were not run, as `drivemount-sftp` did not change. The exe size check was not run: `drivemount.exe` does not use this crate yet. `Cargo.lock` did not change.

- **Added:** all the write callbacks of spec §5.8, and `VolumeConfig::read_only`. `tests/write_path.rs` and `tests/fsx.rs`.
- **Not tried yet: a real `SftpFs` through a drive, and Explorer.** Everything here is `MemFs` through Win32 calls. M1-12c brings the SFTP harness; Explorer is H-06. Things only a real server can show: rename and delete with handles open on Windows OpenSSH, a rename that only changes the case on a case-insensitive server, and what the `fstat` after every write costs.
- **For the owner to check:**
  - **`fsx` is our own.** It has no ready Windows build and `winfsp-tests` is not on this machine, so `tests/fsx.rs` does the same operations through Win32, with `fsx`'s limits of 256 KiB and 64 KiB and mapped reads and writes, and checks every read against a copy in memory. It is not the original program, which the plan names. `FSX_OPS=100000` is what M2-09 needs. Building the original was not tried.
  - **`SetSecurity` gets `STATUS_NOT_SUPPORTED`.** Accepting it and doing nothing would leave someone believing a file was protected. `ReplaceFile` works either way (tested). If a real program turns out to give up over this, H-06 will show it, and accepting it is a one-line change.
  - **A failed delete looks like success,** as Windows has no way to hear about a failed `Cleanup`. The file is still there in the next listing, and the log has it. Spec §5.8 records this. An earlier check against the server is possible for permissions, but not reliable, so none was added.
- **Found in WinFsp, none of it visible from M1-12a:**
  - **The crate has no `CanDelete`,** only `SetDelete`, which the plan lists as an alternative. The driver remembers the flag and passes it to `Cleanup`, so nothing here keeps delete-pending state, as the plan's row suggested.
  - **`FILE_DELETE_ON_CLOSE` reaches `Cleanup` with no callback that can refuse,** also on a read-only drive, so `Cleanup` checks that itself. Without that the file would be removed. A test covers it.
  - **Moving a directory into itself and replacing a read-only file are refused by the driver,** as is a parent that is a file (`ERROR_DIRECTORY` for a rename). Guards for the last two were written and then taken out, when injecting faults showed they did nothing.
  - **Allocation seems to be rounded up to 4096 before it reaches us:** allocating 4 bytes on a 10-byte file does nothing, while allocating 4096 on a 10,000-byte file cuts it there. Seen from the outside only.
  - **Setting only times arrives with attributes `u32::MAX`,** not 0, going by a fault that read them as a change and made files read-only.
- **Gotcha for tests:** `File::create` and `fs::write` on an existing file use `OPEN_ALWAYS` and then set the length, so they never reach `Overwrite`. Use `create_always` in `write_path.rs`. The first overwrite tests were testing something else because of this.
- **Choices the plan left open (now in §5.8):**
  - **Two remote handles per Windows handle at most,** one to read and one to write, rather than one opened for both. A program opening for both can use a file the server only lets it read or only write, with no retry. A file read and written through one handle costs two of the 112 a mount can hold. This settles M1-12a's question about a read-only handle for a file later written.
  - **Readers are marked rather than discarded.** A change sets a flag on each handle of the path, and the next read drops what it fetched, so a write never waits for a read. A `discard()` on the write path would have needed either a wait or a limit that could leave stale data behind.
  - **`Overwrite` is `set_attr(size = 0)` by path,** not `open(truncate)`: no remote handle is needed unless the program goes on to write.
  - **A name that exists in another case is taken,** for `Create` and `Rename`, and replacing it keeps the name already there. `Ambiguous` still means not found, as M1-04 decided.
  - **Allocation only shortens a file.** `GetFileInformationByHandle` shows the allocation from the size, not what was asked for.
- **For later tasks:**
  - **M1-12c:** the harness should check that closing a handle whose `Cleanup` failed leaves the mount usable. Open files are now also in `Adapter::open_files`, so **`stop` not calling `Close`** (noted in M1-12a) leaves them there too. They go with the `Adapter`.
  - **M1-15:** pass the profile's read-only setting to `VolumeConfig::read_only`.
  - **M2-01:** a remote handle lost on reconnect is in `OpenFile::reader` and `writer`, both of which can be taken and opened again, by the path that follows renames.
  - **M2-08:**
    - **Every `Write` waits for `fstat`, one more round trip,** on top of what spec §5.6 expects from having no write-behind. The size could be worked out instead, but a guessed size is the bug class to avoid, so this needs thought along with write-behind.
    - **Each `Create` lists the parent** to look for the name in any case, and each change empties the cached listing, so creating N files lists a directory N times. `Cleanup` adds an fsync per written file. Both will show in NFR-PERF-07.
    - Overlapping reads and `GetFileInfo` on one handle now take turns.
- **Known limits, not tested:**
  - **A callback that runs out of time can leak a remote handle:** if `open` was on its way, nobody closes what it returns. The same was true of reads. It lasts until the session ends, and counts against the limit of 112.
  - **A change through a symbolic link does not reach readers of its target,** until their 5 s limit.
  - **A create that fails after the server made the file** (`fstat` or `set_attr` failing) leaves the file there.
- **The tests are checked too:** 54 faults injected by script (kept out of the repository), then all run again on the code after the changes they led to. On the first pass 43 failed a test. Of the other 11:
  - 6 were test gaps, now closed: `Overwrite` not reaching readers (the test sought to 0, which resets read-ahead anyway), attributes `u32::MAX` read as a change, an empty change sent to the server, a taken name left for the server to refuse, and `GetFileInfo` and size changes not using the handle.
  - 2 were code that did nothing, now removed: the read-only target and file-as-parent guards.
  - 1 was a wrong claim: a comment said refusing `SetSecurity` would break `ReplaceFile`. It does not, which is why it is now refused.
  - 1 was a flag that made no difference, `written`, since the driver sends no `Cleanup` for an untouched handle. Removed.
  - 1 stays uncaught: never taking a closed file out of `open_files`. It is a small leak, and mounted tests cannot see it.
  - The last full run was before the flag went: 50 of 52 applied were caught, all but the leak and the flag. Removing the flag changed only `Cleanup` and a few lines beside it, so the 8 faults on those were run again and all were caught. That leaves 49 of 50 faults caught on the final code.
- **Next:** M1-12c.

## 2026-11-04: M1-12a `drivemount-winfsp` read path (branch `feat/m1-12a-winfsp-read`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `clippy` and `test` for `drivemount-vfs` and `drivemount-winfsp` also pass in a `rust:1.99.1` container, where `drivemount-winfsp` is empty. `drivemount-winfsp` has 70 tests: 19 unit tests and 51 in `tests/read_path.rs`, which mount real drives through WinFsp, none `#[ignore]`d since building the crate needs WinFsp anyway. Those 51 passed 30 runs of 30 in a row. The workspace has 426 passing and 127 ignored. Of the ignored server tests only `the_limit_on_open_files_is_clean_*` was run, as that is all that changed in `drivemount-sftp`. The exe size check was not run: `drivemount.exe` does not use this crate yet. `Cargo.lock` gained `winfsp`, `winfsp-sys` and what they need.

- **Added:** `WinFspBackend` with `start`, `stop` and `suspect`, and `VolumeConfig`. All the read callbacks of spec §5.8. In `drivemount-vfs`: `RemoteFs for Arc<F>`, `DeadlineFs::mark_suspect` and `FsError::TooManyOpenFiles`, which `SftpFs` now returns at its limit.
- **Not tried yet: a real `SftpFs` through a drive, and Explorer.** Everything here is `MemFs`, plus a test layer for links, delays and failures, through Win32 calls. M1-12c brings the SFTP harness; Explorer is H-06.
- **For the owner to check:**
  - **The security descriptor gives the mounting user alone full control,** as the plan and §5.6 say, rather than §5.8's Everyone from spike M0-1. `\\drivemount\<slug>` can be reached by other users of the PC, who would act with this user's server login. §5.8 is updated. **SYSTEM is left out too,** so a service running as SYSTEM, some antivirus perhaps, cannot open files on the drive. Only this descriptor's form was checked, not another account being refused, and the manual checks of spike M0-1 ran with the old one, so H-06 should repeat them.
  - **`paste` (RUSTSEC-2024-0436) is ignored in `deny.toml`, with a reason.** This was the open item from M1-01. The narrow ignore was chosen over `unmaintained = "workspace"`, which would hide other crates' advisories. `cargo audit` only warns about it.
- **Found in WinFsp, none of it visible from the spike:**
  - **`ReadOnlyVolume` only sets a flag.** The driver still passes changes down, so every drive refuses them in its callbacks with `STATUS_MEDIA_WRITE_PROTECTED`. Opening for write succeeds, and the write fails, so that `MAXIMUM_ALLOWED` is not turned away. There is no `read_only` in `VolumeConfig` yet, since every drive is read-only until M1-12b.
  - **The driver upper-cases the name before `GetDirInfoByName`,** so the case asked for is gone. Only the listing can answer, and if several entries match, the first by name is shown. So with `FILE.TXT` and `file.txt`, a search for `file.txt` finds `FILE.TXT`, while opening it opens the right one.
  - **`FindNextFileW` after a search for one name reads the directory** through `ReadDirectory`, which follows every link in it.
  - **`FileInfoTimeout` other than `u32::MAX` means no Windows file cache,** so every read reaches us, and a closed handle reaches `Close` at once.
  - **A file's trailing backslash gets `ERROR_INVALID_NAME` from the driver,** so listing a file as a directory is 123, not 267.
- **Choices the plan left open (now in §5.8):**
  - **A callback has `op_timeout_secs` in all.** Its limit can run out just before `DeadlineFs`'s, so it marks suspect itself.
  - **After a failed read the reader drops what is in flight,** or the next read met the same failure moments later. Waiting for that adds at most 50 ms to a callback, and only if a read overlaps. Strictly, that is over NFR-REL-03 by that much.
  - **`GetFileInfo` uses `fstat` once a remote handle is open,** so a growing file's size is not up to a TTL old.
  - **The file id is a hash of the path,** as `Attr` has no inode. It changes on rename.
  - **A broken link, or one the user may not follow, is listed as a file with the link's own details.** Only `Timeout` and `ConnectionLost` fail a listing.
  - **A name over 255 UTF-16 units is left out of listings;** a lone surrogate gets `STATUS_OBJECT_NAME_INVALID`.
- **For later tasks:**
  - **M1-12b:** the write callbacks are stubs returning write-protected. `OpenFile::path` is fixed for now and has to follow renames. Call `discard()` on every reader of a path after a change (see M1-06's note). A remote handle opened read-only for a file later written needs thought. `read_only` goes in `VolumeConfig` then.
  - **M1-12c:** map WinFsp's `STATUS_OBJECT_NAME_COLLISION` from `mount` to `MountError::LetterTaken`: it reads as `Other` now. **Check that `stop` closes what is open:** by reading the crate, `FspFileSystemDelete` calls no `Close`, so open `OpenFile`s and their remote handles may leak until the session ends. Not tested. A mounted drive's tests need `MAX_DRIVES` kept low: 24 threads ran out of letters.
  - **M1-18:** `drivemount.exe` needs its own `build.rs` calling `winfsp_link_delayload()`. The one in this crate reaches only this package's tests.
  - **CI:** the Windows runner now needs LLVM and WinFsp's Developer feature just to build, and has to be able to mount (noted in `ci.yml`). The install steps are still for M1-12c.
  - **M2-08:**
    - A directory of 10,000 or more entries is never cached, so each lookup of a missing name, and each search for one name, lists all of it. Creating many files in such a folder will feel this.
    - One read has one `op_timeout_secs`. A large read on a slow link could run out, though `CopyFile` uses 1 MiB.
- **Known limit, not tested:** WinFsp's driver treats `notes` and `NOTES` as one name, so having both open at once may mix them up. The test reads them one after the other.
- **The tests are checked too:** 30 faults injected by script (kept out of the repository). 24 failed a test on the first pass. Of the other 6:
  - 2 were test gaps, now closed and re-run, and both fail a test: restarting a listing on one handle, and whether search by name is in use.
  - 1 was a second `start` on another letter. A test was added, but the prefix collides anyway, so the guard only gives a clearer message.
  - 3 stay uncaught and are harmless: reading a directory (the driver refuses first), not cutting the label (the crate cuts it too, and `fit_label` has its own tests), and not reporting end of file (`ReadFile` looks the same).
  - The other 24 were not run again after these last test changes. `cargo test` stops at the first failing binary, so a fault caught by a unit test did not show whether the mounted tests catch it as well.
- **Next:** M1-12b.

## 2026-11-04: M1-11 `drivemount-win` helpers (branch `feat/m1-11-win-helpers`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `check` and `clippy` for `drivemount-win` also pass in a `rust:1.99.1` container, where the crate is empty. `drivemount-win` has 34 tests: 31 that always run and 3 `#[ignore]`d, which passed here with `cargo test -p drivemount-win -- --ignored --test-threads=1`. The exe size check was not run: `drivemount.exe` does not use `drivemount-win` yet. No faults were injected to check the tests, as was done for M1-10. `Cargo.lock` gained `uuid` and the `windows` 0.61 family; `pageant` still brings in 0.62, so there are two versions (`cargo deny` only warns).

- **Added:** `credentials` (`store`, `load`, `delete`, `delete_all`, `SecretSlot`), `drives::is_letter_free`, `shell` (`notify_drive_added`, `notify_drive_removed`, `open_in_explorer`) and `winfsp::detect`.
- **Not shown: that `SHChangeNotify` reaches anyone.** The code follows the documentation, but the test only shows the call returns at once. A test listener (`SHChangeNotifyRegister`, on a hidden window, for all events, new and old delivery) received nothing, not even a flushed `SHCNE_UPDATEDIR` for a real folder from its own process, so it was removed. The cause was not found: it may be the listener, or something about how this session's processes run. Spike M0-1 also saw no effect from `SHChangeNotify`, from another process, so **M1-12c should not count on it**, and should try it in the running app, with H-06 as the check.
- **For the owner to check:**
  - **A secret over 1280 UTF-16 units cannot be remembered,** a limit of Credential Manager. Spec §6.2 now says so; `store` returns `InvalidInput`.
  - **If the Workstation service is stopped, every letter may read as taken.** FR-MNT-03 says anything but `ERROR_NOT_CONNECTED` is taken, so `ERROR_NO_NETWORK` is too, and that is what the code does. Not tried, as it needs admin rights. If it matters, the fallback from spike M0-1 is reading `HKCU\Network`.
- **Choices the plan left open:**
  - **Errors are `io::Error`,** with the Win32 code. M1-14's `SecretStore` can wrap them as it likes.
  - **`open_in_explorer` starts `explorer.exe` by full path,** as FR-MNT-12 says, rather than opening `Z:\` with the default folder handler, and because `ShellExecuteW` would look in the current directory first.
  - **A DLL with no version reads as `Missing`,** as there is one banner for missing and too old. WinFsp's DLL has the version in its file version (2.2.26286 here), not in its product version ("2026 Beta5").
  - **`is_letter_free` is only the definition.** Skipping A, B and C is the allocator's (M1-15).
- **For later tasks:**
  - **M1-14:** the Windows `SecretStore` is `credentials::{store, load, delete}`. They take a `Uuid`, which `drivemount-win` now depends on.
  - **M1-15:** `DriveLetters` is `is_letter_free`, which takes one letter, so it is two system calls per letter.
  - **M1-16:** `winfsp::detect()` for the banner. `https://winfsp.dev/rel/` still needs a helper to open it: `shell` opens drives only.
  - **CI:** the credential tests are not `#[ignore]`d. They need a logon session with a loaded profile, and a Windows runner started as a service may fail with `ERROR_NO_SUCH_LOGON_SESSION`. If so, run it as a user. The 3 `#[ignore]`d tests run in no CI job.
- **Tests that touch this user's settings:** the credential tests use random UUIDs and remove their entries. `a_remembered_mapping_that_is_down_is_taken` writes `HKCU\Network\<letter>` for a moment and refuses a letter that has a key already. After the runs here, no `subst` drive, `DriveMount` credential or extra mapping remained.
- **Gotcha:** `GetLogicalDrives` does list some disconnected mappings: `Z:`, marked disconnected by `net use` here, is in it. So the remembered-mapping test makes its own, on an unlisted letter.
- **Next:** M1-12a.

## 2026-11-04: M1-10 `SftpFs` (branch `feat/m1-10-sftpfs`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `fmt`, `clippy` and the server tests also pass for `drivemount-sftp` in a `rust:1.99.1` container. `drivemount-sftp` now has 220 tests on Windows: 96 that need no server and 124 that do, 27 of those in the new `tests/sftpfs.rs`. The server tests passed 3 runs of 3 in a row on Windows. The exe size check was not run: `drivemount.exe` does not use `drivemount-sftp` yet.

- **Added:** `drivemount_sftp::fs::SftpFs`, `Connector for SftpConnector` with `probe`, `SftpSession::key_exchanges`, and `examples/sftpfs_throughput.rs`. The rules are in spec §5.7.
- **The contract suite passes, 1 GiB file included, on OpenSSH 9.2 and on ProFTPD 1.3.8 with every extension off.**
- **Throughput, 1 GiB, MiB/s, VM IP, medians of 3 unless noted.** All meet the done-when:

| | LAN now | LAN M0-2 | WAN now | WAN M0-2 |
|---|---|---|---|---|
| Download, `ReadAhead`, 1 MiB reads | 227 (5 runs, 210–279) | 230.7 (AES-GCM) | 50.8 | 49.6 (chacha20) |
| Upload, 1 MiB per call | 207 | 151.8 (chacha20) | 18.2 | 17.2 (chacha20) |

  - `SftpFs` negotiates AES-GCM, and M0-2's WAN and per-call rows used chacha20, so those two are not like for like. M0-2 has no per-call figure for AES-GCM.
  - LAN downloads are noisy: a first batch of 3 gave a median of 197. The spike's own binary, alternating with `SftpFs` on the same day, gave 190–341 with a median of 214, so the spread is not `SftpFs`'s.
- **Found in `russh-sftp` 3.0.1, none of it visible from the spike. For the owner to decide:** spec §12.1's fallback, our own small SFTP v3 client, would remove all three. It was not started: it is a change of plan, and everything here passes without it.
  - **File handles are decoded as lossy UTF-8.** OpenSSH's are 4-byte indexes, so the 129th open at once is garbled and useless (`russh_sftp_garbles_the_129th_openssh_handle`). **A mount can hold 112 files open, and the next open fails** with `FsError::Other`. The other 16 slots are for listings. Whether that is enough depends on M1-12a's lazy handles and on what programs do; robocopy with `/MT:128` could reach it. A server with binary handles from the start cannot be used at all, whatever its other merits (FR-SSH-15's "other SFTP v3 servers").
  - **A status code above 8 ends the whole session** (`russh_sftp_loses_the_session_over_proftpds_rename_refusal`). ProFTPD sends one for a rename onto a taken name, so a rename without `posix-rename` looks first, at the cost of 2 requests. Another client taking the name in between costs a reconnect, not data.
  - **Names that are not UTF-8 are lost.** This settles the question open since M1-02, as far as this crate allows: such a name is listed with U+FFFD and cannot be opened, renamed or removed. It stays listed, so the folder does not look empty when it cannot be removed.
- **Differs from the plan or spec, for the owner to check:**
  - **A rename by hand moves the target aside, rather than removing it first as §5.7 said.** Removing first breaks `RemoteFs::rename`'s promise, and loses the target if the source cannot move: `a_failed_rename_by_hand_gives_the_target_back`. §5.7 is updated.
  - **Windows servers are not detected,** though §5.7 said they would be. A check on `realpath` turned out to change nothing, so it was removed: a server that is not Windows has no `/C:/data`, which is E-PATH-NOT-FOUND either way.
  - **`Limited` is not `ConnectionLost`,** though the plan says every error that is neither a status nor a timeout is. It comes from this side, and a reconnect would not help.
  - **`keepalive_max` is 2,** as the plan says, now that M0-2's 60 s is confirmed: 3 intervals, 45 s at the default. Only 2 keep-alives are sent in that time, which reads differently from FR-SSH-12's "three unanswered"; the 60 s criterion is what it meets.
- **Choices the plan left open:**
  - **`SftpFs`'s `/` is the profile's remote path,** since the trait has no way to hand over a root. M1-12a just maps `\a\b` to `/a/b`.
  - **`request_timeout_secs` stays at `op_timeout_secs` for the session,** so the backend's limit and `DeadlineFs`'s are the same. Time spent waiting for the in-flight limit counts only against `DeadlineFs`.
  - The in-flight limits are per handle and shared by reads and writes. `ReadAhead` stays within them by itself, so they matter only for overlapping calls.
  - Read and write access is checked here before anything is sent, so every server behaves the same. Flushing a read handle does nothing, as it has nothing to flush; this also avoids asking a server to fsync a handle it may not allow that on. Not tried on Windows OpenSSH.
- **For later tasks:**
  - **M1-12a:** show a link as its target by `stat`ing each `Symlink` entry of a listing (§5.6); `read_dir` reports the link, as the trait says. Opening a directory as a file is untested and may succeed on some servers, so stat first. A file that cannot be opened because of the limit should read as "too many open files".
  - **M2-01:** `probe` needs `connect` to have run, and reads as `ConnectionLost` after the file system is dropped. An open abandoned by a deadline stays open on the server until the session ends, using up a slot, and enough of those make handles garbled, which are then refused.
  - **M2-08:** per-call uploads on WAN are still 18 MiB/s, as OD-4 expected. Through a jump host is still unmeasured.
  - **§10.4:** **real Windows OpenSSH has never run.** `sshd-winpaths` shows the paths as Windows does, on Linux, and that is all. OpenSSH 7.4 has not run either.
- **Rekey:** tested both ways. The server asks after every MiB in `a_transfer_survives_rekeying`, which requires at least 19 rekeys in 64 MiB, and `russh` asks after 1 GiB in the OpenSSH contract run. Pipelined requests pass through both, and the data comes back the same.
- **S-03 changes (run `servers.ps1 up`):** `proftpd` on 2230, `sshd-rekey` on 2231, `sshd-winpaths` on 2232; `/srv/fixture` and a 1 MiB `tmpfs` at `/srv/small` on `sshd`. CI's `integration` job needs no change.
- **Gotchas:**
  - `TimeoutIdle 0` made `mod_sftp` drop every connection at once, logging polls that timed out after 0 s, rather than turning the limit off. It cannot log to `/dev/stderr` either, as that is a link.
  - Through the Windows `localhost` relay, the 1 GiB case on ProFTPD takes many minutes: 32 KiB writes one at a time meet M0-2's stall. Set `DRIVEMOUNT_TEST_HOST` to the VM's IP.
- **The tests are checked too:** 33 faults injected by script (kept out of the repository). All 33 seemed to fail a test, but **that count was wrong**: one fault left the `tmpfs` full, and `a_full_disk_is_no_space` then failed in every later run, so 4 faults had no other test behind them. That test now clears the disk first, and those 4 and the first were run again. Of the 4: 1 was caught, 1 was a test gap, now closed (`a_probe_in_flight_when_the_connection_ends_says_so`), and 1 was the Windows check above, now removed. The last stays uncaught and is harmless: not stopping for a missing source in a rename by hand, as the target moves aside and back and the error is the same. The other 28 were not run again after these changes.
- **Not measured:** memory, including against NFR-PERF-04. NFR-PERF rows stay open until M2-08.
- **Next:** M1-11.

## 2026-11-04: M1-09 jump host (branch `feat/m1-09-jump-host`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, the server tests and both script checks also pass for `drivemount-sftp` in a `rust:1.99.1` container. `drivemount-sftp` now has 173 tests on Windows (27 unit, 45 `auth`, 7 `auth_script`, 35 connector, 28 `jump`, 22 `known_hosts`, 9 against OpenSSH). The server tests passed 3 runs of 3 in a row on Windows. `Cargo.lock` did not change.

- **Added:** `SftpProfile::jump` with `JumpHost`, and `SftpConnector::take_remembered_jump`. The jump host is a second `SftpConnector` inside the first, so it gets the same key check and login. The rules are in spec §5.7.
- **For the owner to check:**
  - **A jump host's key passphrase cannot be remembered.** NFR-SEC-01 has `jump-password` but no `jump-passphrase`, so it is asked for once per mount, without *Remember*. Adding a target would be a small change if that is wrong.
  - **A jump host that does not allow forwarding reads as E-HOST-UNREACHABLE for the target**, and its hint to check the network does not fit that case. The reason is in the log. §7.8 has no better code; a new one could be added.
  - **`Auth::Ask` works on a jump host**, although FR-SSH-11 lists only agent, key file and password. Nothing prevents it at this level; the profile format (`agent | key | password`) and M1-17 do not offer it.
- **Found in `russh`:** a channel holds its own sender to the session, so dropping the jump host's `Handle` does not end the connection. The tunnel keeps it going until the target's session ends. `SftpSession` needs no field for it; `the_jump_connection_stays_for_the_session_and_ends_with_it` shows if that changes at a `russh` upgrade.
- **For later tasks:**
  - **M1-15:** after a successful connect, also call `take_remembered_jump` and store the result as `DriveMount:<uuid>:jump-password`. Pass a stored one as the `JumpHost`'s `Auth::Password`.
  - **M1-17:** the password dialog names the host, so it already shows which of the two is asked for. `known_hosts` dialogs arrive in order: jump host, then target.
  - **M2-08:** throughput through a jump host was not measured, and data is encrypted twice. It does pass: 40 MiB both ways in `more_than_a_channel_window_of_data_passes_both_ways`.
- **S-03 changes (run `servers.ps1 up`; existing keys are kept):** `sshd-bastion` on 2228, `sshd-target` with no published port and an RSA host key, `sshd-noforward` on 2229. All are in the existing compose file rather than a separate one, so CI's `integration` job needs no change.
- **Known limits:**
  - **A target that accepts TCP and then stays silent is untested through a jump host**, since no test server behaves that way on the Docker network. It uses the same handshake limit as a direct connection, tested in `tests/connector.rs`.
  - A jump host that hangs while opening the channel reads as E-HOST-UNREACHABLE for the target, not E-TIMEOUT for the jump host: the two cannot be told apart.
- **The tests are checked too:** 15 faults injected by script (kept out of the repository). 11 failed a test. Of the other 4, 2 showed that a `jump` field on `SftpSession` did nothing, so it was removed, and that led to the two tests that the jump connection ends with the session or a failed login. 1 was a test gap, now closed and re-run: the jump host's own timeout. The last stays uncaught and is harmless: turning off the jump host's keep-alive, because the target's keep-alives cross the same link and notice the same stall.
- **Next:** M1-10.

## 2026-11-04: M1-08b SFTP connector: authentication (branch `feat/m1-08b-sftp-auth`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and the server tests also pass for `drivemount-sftp` and `drivemount-vfs` in a `rust:1.99.1` container. `drivemount-sftp` now has 143 tests on Windows (27 unit, 43 `auth`, 7 `auth_script`, 35 connector, 22 `known_hosts`, 9 against OpenSSH), of which 70 need the S-03 servers. Two more run on Linux only. The server tests passed 3 runs of 3 in a row on Windows.

- **Added:** `drivemount_sftp::connector::auth`, behind `log_in`: `Auth::{Password, KeyFile, Agent, Ask}` and `AgentSource`. `SftpConnector::take_remembered`. `Prompter::login`, with `LoginRequest` and `LoginAnswer`, for FR-SSH-05's prompt, which `secret` could not express. The rules are in spec §5.7.
- **Not run: Pageant and the real Windows OpenSSH agent.** **The owner should try both at M1-19.**
  - The Windows agent's service is disabled on this PC. `ssh-agent -d` needs admin rights (`cannot create agent root reg key`), and enabling the service is a system setting, so nothing was changed.
  - PuTTY is not installed. Pageant's pipe name comes from a private function of the `pageant` crate, so it cannot be faked.
  - What did run: an in-process `russh` agent on a real named pipe on Windows; real `ssh-agent` on a Unix socket on Linux, with keys and certificates; `AgentSource::System` once on this PC with neither running (E-AUTH in 0.1 s, test not kept); and a unit test of the order.
- **Differs from the plan or the spec, for the owner to check:**
  - **Two kinds of key file are E-KEY-FORMAT, though FR-SSH-02 says PEM:** encrypted legacy `EC PRIVATE KEY` PEM (`russh` decrypts it, then reads it as RSA), and encrypted PKCS#8 with PBKDF2-HMAC-SHA1, which is what `ssh-keygen -m PKCS8` writes **on Windows** (LibreSSL). `ssh-keygen`'s defaults are unaffected, and PKCS#8 from OpenSSL works. Both would otherwise show a right passphrase as wrong. RSA PEM with AES-256 (`openssl rsa -aes256`) should land in the same place, by reading the code; not tried. Supporting them means crypto dependencies of our own.
  - **`.ppk` is recognised by content, not by file name** here. A real OpenSSH key that happens to be named `.ppk` works. M1-13 and M1-17 can still look at the name for FR-SSH-03's hint.
  - **The first `password` prompt of a *Password* profile with nothing stored uses the password dialog, not the server's text**, as FR-SSH-07 reads, so that §7.4.1's *Remember* can be offered.
  - **A wrong passphrase is E-AUTH with no second prompt**, like a wrong password. `ssh` asks three times. The spec does not say.
- **Choices the plan left open (now in spec §5.7):** the server's method list decides what is tried. A refused key never leads to a password prompt, and a refused password is not sent again through keyboard-interactive, because a second failure can count against a lockout. After a partial success, a profile continues with the password method or keyboard-interactive.
- **Found in `russh`, none of it visible from the spike:**
  - **`authenticate_openssh_cert` names an RSA certificate with SHA-1**, so OpenSSH refuses it. `authenticate_certificate_with` and a small local signer (`KeySigner`) do it properly.
  - **Encrypted PKCS#8 without a passphrase is not `KeyIsEncrypted`**, but a parse error. The header is checked first.
  - **The unsupported PKCS#8 algorithm's error type is out of reach** without a direct dependency on its crate, so it is matched in the `Debug` text. **At each `russh` upgrade:** the fixture test `pkcs8_with_a_sha1_key_derivation_…` shows if that stops working. The failure would be E-AUTH instead of E-KEY-FORMAT, not a security problem.
- **For later tasks:**
  - **M1-15:** after a successful connect, call `take_remembered` and store the result (`DriveMount:<uuid>:password` or `:passphrase`, by the profile's method). Keep one `SftpConnector` for a whole mount: its memory is what makes a reconnect silent, and dropping it is what clears the key (NFR-SEC-03). A secret that has already been stored is not reported again.
  - **M1-09:** the jump host needs `Auth` for its own login. `log_in` takes a `Handle` and reads the connector's profile, so the jump host will need its own connector or a split.
  - **M1-17:** `allow_remember` is decided here, so the dialog only follows it. `Prompter::login` is new and needs its dialog.
- **S-03 changes (run `servers.ps1 up`; existing keys are kept):** five more login keys, of which two have a passphrase; an RSA certificate; a key whose certificate has the wrong principal; a 1024-bit RSA key; users `keytotp` (key, then keyboard-interactive) and `kbdpass` (keyboard-interactive, then password). See `tests/docker/README.md`.
- **Known limits:**
  - **A long dialog can outlast the server's `LoginGraceTime`**, as with the trust dialog. A passphrase is kept once it has opened the key, so mounting again does not ask for it. A typed password is not kept, so it is asked again.
  - **An agent holding more keys than `MaxAuthTries` (6 by default) can get the connection closed before the right key is tried, which reads as E-CONN-LOST**, not E-AUTH, so a reconnect would keep retrying. `IdentitiesOnly` has no counterpart here.
  - Passwords and keyboard-interactive answers pass through `russh` as plain `String`s, whose copies are not zeroed. Decrypted keys rely on `ssh-key` zeroing them on drop; that was not checked.
  - **That RSA logins avoid SHA-1 rests on the server:** OpenSSH 9.2 refuses `ssh-rsa` by default, so a login proves it. The traffic was not captured.
- **The tests are checked too:** 49 faults injected by script (kept out of the repository). 37 failed a test on the first pass. Of the other 12, 11 were test gaps, now closed and re-run, and all fail a test. The last one was the `.ppk` file name check, which nothing depended on: removed. Closing the gaps needed `auth_script.rs`, an in-process `russh` server that follows a script, because OpenSSH will not ask a question before the password, or ask for ever. Before that, the tests found two real bugs: *Ask each time* stored a passphrase if the dialog said *Remember* anyway, and encrypted PKCS#8 was reported as a bad format.
- **Next:** M1-09.

## 2026-11-04: M1-08a SFTP connector: transport and host keys (branch `feat/m1-08a-sftp-connector`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and the server tests also pass for `drivemount-sftp` and `drivemount-vfs` in a `rust:1.99.1` container. The script checks ran under WSL. `drivemount-sftp` now has 78 tests (12 unit, 35 connector, 22 `known_hosts`, 9 against OpenSSH), of which 28 need the S-03 servers and are `#[ignore]`d. The server tests passed 4 runs of 4 in a row on Windows. The size check says nothing yet: `drivemount.exe` is still empty (0.20 MB). `Cargo.lock` gained `russh`, `russh-sftp` and about 150 crates they need.

- **Added:** `drivemount_sftp::connector`: `SftpConnector::new(SftpProfile)`, `connect_session(&dyn Prompter)` and `SftpSession` (`root`, `limits`, `has_extension`, `sftp`, `is_closed`). Also `ConnectError::NoCommonAlgorithm` and code E-ALGORITHMS, because spec §8 wants a clear message and §7.8 had none; **the owner may want to reword its text.**
- **Decided by the owner: RUSTSEC-2023-0071 is ignored, with a record** ([ADR-0004](adr/0004-rustsec-2023-0071.md)), in `deny.toml` and `.cargo/audit.toml`. Revisit at each `russh` or `rsa` upgrade. The `paste` and Linux-only advisories in the M1-01 notes still arrive with `winfsp` and `slint`.
- **Differs from the plan:**
  - **`Connector` is not implemented yet.** It must return an `Arc<dyn RemoteFs>`, and `SftpFs` is M1-10. **M1-10:** implement it, with `probe`, around `connect_session`.
  - **Logging in supports a given password only** (`Auth::Password`), since nothing past the login can be tested without one. **M1-08b:** add to `Auth`; `log_in` is the one place to change. Prompting and *Remember* are not there. `russh` takes the password as a plain `String`, so its copy is not zeroed.
- **Found in `russh`, none of it visible from the spike:**
  - **The handler must be `'static`, so it cannot hold the `&dyn Prompter`.** It sends the key over a channel to the future that holds the prompter. This also keeps dialog time out of the timeout, and dropping that future answers "no".
  - **`request_subsystem` does not wait for the reply**, though it takes `want_reply`. The spike's code would hang on a refused subsystem until the request timeout. The connector waits for `Success` or `Failure`.
  - **The default host key list includes SHA-1 `ssh-rsa`**, against spec §8, so the list is set here. An RSA key on file is still called `ssh-rsa` in `known_hosts`, and maps to `rsa-sha2-512` and `-256`.
  - **`check_server_key` runs for the first key exchange only**, so a rekey is not checked against the key that was trusted.
- **Certificate branch settled:** host certificates are not requested, and one that arrived anyway would be refused. That path cannot be reached with a test.
- **Choices the plan left open (now in spec §5.7):** each stage gets `op_timeout_secs`, since the spec gave no connect timeout. No TCP in time is E-HOST-UNREACHABLE and silence after TCP is E-TIMEOUT. *Trust once* also reads the file again, like *Trust and save*.
- **Verified on the wire, once by hand:** `curve25519-sha256`, `aes256-gcm@openssh.com`, and `ssh-ed25519`, or `rsa-sha2-512` with an RSA key on file. The test suite checks only the preference lists. The negotiated names are logged at Debug.
- **For later tasks:**
  - **M1-09:** `handshake` is generic over the stream, so it can run over a `direct-tcpip` channel. `connect_session` still needs splitting for that, and each hop needs its own key check.
  - **M1-10:** **M0-2's 60 s is confirmed in code and by test:** `russh` closes when the count passes `keepalive_max`, so a dead link is noticed 4 intervals after the last reply (`unanswered_keep_alives_close_the_connection`: about 4 s at 1 s). That is on FR-SSH-12's limit at the default 15 s. `keepalive_max = 2` means 3 intervals, but only 2 keep-alives are actually sent, which reads differently from "three unanswered". Decide there.
  - **M1-10:** `request_timeout_secs` is set to the connect timeout and stays for the session; choose the value for file operations. Windows path normalisation is not here: `C:/data` is E-PATH-NOT-FOUND for now, and FR-SSH-13's Windows case is untested. Non-UTF-8 names are still open.
  - **M1-10:** add ProFTPD: **the path for a server without `limits@openssh.com` has never run**, because every S-03 server has it.
  - **M1-17:** the dialogs can use `ChangedHostKey` and `RevokedHostKey` as they are. Set `known_hosts` to `%USERPROFILE%\.ssh\known_hosts`.
- **S-03 changes:** five more services from the same image, on ports 2223 to 2227 (see `tests/docker/README.md`): no subsystem, two host keys, SHA-1 only, a subsystem that exits and one that hangs. A new RSA host key comes from `gen-keys.sh`. `MaxStartups 100`, because parallel tests could otherwise be dropped at random. **CI:** a new `integration` job runs the `#[ignore]`d `drivemount-sftp` tests, including those from M1-07; its runner needs Docker Engine and Compose v2.
- **Known limits:**
  - **A long trust dialog can outlast the server's `LoginGraceTime`** (120 s by default). The user then gets E-CONN-LOST, but a *Trust and save* answer is already on file, so mounting again works. A retry could hide this; none was added.
  - A web server that answers with an error page and closes gives E-CONN-LOST, not E-SFTP-UNAVAILABLE: the two cannot be told apart without reading the stream ourselves.
  - A folder this user may not look at gives E-PATH-NOT-FOUND; §7.8 has no permission code.
  - `localhost` is the only name tried with two addresses, so the time-sharing between addresses is not tested with a dead first address that stays silent, only with one that refuses.
  - That no data follows a refused key rests on `russh` ending the session when the check says no. Tests check only the error; nobody captured the traffic.
- **The tests are checked too:** 42 faults injected by script (kept out of the repository). 37 failed a test. 3 of those were found only on the first pass as gaps and closed: a dead first address, a clean close rather than a reset, and a hung subsystem (new server variant). 5 stay uncaught:
  - Three are one redundancy: the setup limit and the SFTP request limit cover for each other. Removing **both** fails `a_subsystem_that_never_answers_times_out`, checked.
  - The limit after the dialog: the data that a stall could hold back has normally arrived already, so the login limit fires instead. Kept as a safety net.
  - Treating an abandoned call as trusted changes nothing observable, as the connection ends anyway.
- **Gotcha:** in PowerShell, `-match` ignores case, so `'0 failed' -match 'FAILED'` is true. It marked every fault as caught on the first pass; only the empty list of failing tests gave it away. Use `-cmatch`. Also, `2>&1` or `*>` on `servers.ps1` throws at the first line of `docker compose` output (the known 5.1 trap): run it in a child `powershell -File`.
- **Next:** M1-08b.

## 2026-11-04: M1-07 `known_hosts` (branch `feat/m1-07-known-hosts`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and both script checks also pass for `drivemount-sftp` and `drivemount-vfs` in a `rust:1.99.1` container. `drivemount-sftp` now has 38 tests (7 unit, 22 fixture and append, 9 against OpenSSH, of which 4 need the S-03 server and are `#[ignore]`d). `Cargo.lock` gained `base64`, `hmac`, `sha1`, `sha2` and what they need; `getrandom` is a new direct pin, at the version already locked.

- **Added:** `drivemount_sftp::known_hosts`: `HostKey::from_wire`, `KnownHosts::{load, parse, check, known_key_types, uses_hashing}`, `append_if_unknown`. Nothing calls them yet. Also `ConnectError::HostKeyRevoked` and code E-HOSTKEY-REVOKED, the gap the M1-02 notes left; its hint text is new in §7.8, so the owner may want to reword it.
- **The rules come from running `ssh`, not from memory**, and two surprised me (now in spec §6.3):
  - **A known key of another type counts as changed.** With FR-SSH-10's no-override rule, that is a refusal.
  - **A plain `host` line also serves other ports**, but only for its exact key; a different key there is just unknown.
  - `ssh` reports the last offending line, and the Windows build skips a UTF-8 byte order mark. Both are followed.
- **For M1-08a:**
  - **Must ask the server for the key types on file first** (`known_key_types`), as `ssh` does. Otherwise a server with RSA on file and a newer ed25519 key is refused with no way out. The plan row now says so.
  - **`append_if_unknown` returns a status, and `Changed` or `Revoked` must still refuse.** The file is read again under the lock, because the dialog may have been open for minutes.
  - It blocks, for up to 5 s on the lock: use `spawn_blocking`. Treat every `KnownHostsError` as not trusted.
  - `HostKey` takes the wire blob. The spike's `check_server_key` receives `&PublicKeyOrCertificate`: **a certificate branch needs a decision**, since `@cert-authority` lines are ignored here. Getting the blob from `russh` is untested.
  - The caller resolves `%USERPROFILE%\.ssh\known_hosts`.
- **One deliberate difference from OpenSSH:** a `@revoked` line under plain `host` wins even if the key is good under `[host]:port`. OpenSSH accepts that. Tested.
- **Host names are checked before saving.** A host with a newline, space, comma or pattern character is refused, or a profile could make the file trust a key for another host.
- **`known_hosts.lock` stays behind, empty.** It uses an operating-system lock, so a crash cannot leave it stuck. Removing it safely would need a second lock.
- **Known limits:**
  - Only the one file is read, as §6.3 says. A `@revoked` line in `known_hosts2` or the system-wide file has no effect here.
  - A UTF-16 file (what `>` writes in PowerShell 5.1) is not handled and was not tested: it would read as empty, and an append would add UTF-8 to it.
  - A line with a valid type but a truncated key is kept, so it can report `Changed`, where `ssh` probably skips the line (not tried). The result is a refusal naming the line to remove.
  - The concurrency tests use threads, each with its own handle on the lock file. Two separate processes were not tested.
  - The comparison with real `ssh` ran on OpenSSH 9.5 on Windows only. On Debian's 9.2 only a few cases were tried by hand (plain-name fallback, another curve counting as changed), and they agreed.
- **For CI:** the `ssh-keygen` tests fail if it is missing, on purpose, so runners need it (noted in `ci.yml`). The `#[ignore]`d `ssh` tests do not run in CI yet. **M1-08a:** run them where it starts the S-03 server. To run them now: `tests/docker/servers.ps1 up`, then `cargo test -p drivemount-sftp --test known_hosts_openssh -- --ignored`.
- **The tests are checked too:** 46 faults injected by hand. 41 failed a test at once. 2 hung rather than failed (a broken glob loop, a lock that never times out); they are noticed, but only by a time limit. 3 were test gaps, now closed and re-run. The script was not kept.
- **Next:** M1-08a.

## 2026-11-04: M1-06 `DeadlineFs` and `ReadAhead` (branch `feat/m1-06-deadline-readahead`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `fmt`, `clippy`, `test` and both script checks also pass for `drivemount-vfs` in a `rust:1.99.1` container. The size check was not run: nothing in `drivemount.exe` uses this yet. `drivemount-vfs` now has 229 tests (78 unit, 60 cache, 41 read-ahead, 31 contract, 12 deadline, 3 `dyn` trait, 4 doc). `Cargo.lock` did not change.

- **Added:** `DeadlineFs::new(inner, op_timeout)` and `ReadAhead::new(fs, handle)` in `drivemount_vfs`. Nothing uses them yet.
- **Order settled:** the M1-05 note said the plan leaves this open, but M1-12a says `CachedFs<DeadlineFs<…>>`. A test covers that order: a `mkdir` that timed out after the server acted shows in the next listing.
- **Suspect signal:** `DeadlineFs::suspect()` gives a `watch::Receiver<u64>` counting timeouts. A count, so nobody has to clear it. A `Timeout` from the backend counts too, since M1-10 will produce its own. **M2-01:** probe on each change.
- **`ReadAhead` owns the handle.** Its requests are tasks that outlive the read, and `RemoteHandle` cannot be cloned. Other calls use `reader.handle()`; `reader.close()` stops the tasks and closes the handle. It must run inside the runtime, which `block_on` on the dispatcher threads provides.
- **For M1-12a/b:**
  - **Call `discard()` after any change to the file**, however the change ended. That includes changes through **another handle** on the same file: the reader cannot see those, and until then it can return data up to 5 s old. M1-12b needs a way to reach the other readers of a path.
  - `ReadAhead::read` returns the full length unless the file ends, unlike `RemoteFs::read`, so the adapter does not need its own loop.
  - **A read fails as a whole**, even if part of its range arrived.
- **Choices the plan left open** (now in spec §5.6): the first read does not fetch ahead, so reading a header costs nothing; the window doubles per window consumed, not per read; chunks never exceed 4 MiB; speculative requests wait until a chunk or half a window is due, or small reads become small requests.
- **Added beyond the plan: a 5 s limit on data and errors fetched ahead.** Without it, a reader that pauses would later get bytes or an error from any time in the past. A reader that hits the limit returns to a 128 KiB window, so a slow consumer does not keep refetching 4 MiB.
- **Known limits:**
  - An `open` dropped by the deadline can leave a handle open on the server until the session ends.
  - **Small files cost a second round trip:** a short answer must be asked for again under the `RemoteFs::read` contract, so a read past the end of a small file takes two. **M2-08:** measure; the adapter's known size could avoid it.
  - Only an exact continuation counts as sequential. Slightly out-of-order reads from the kernel would reset the window. **M1-12a/M2-08:** check real traces.
  - `Arc<dyn RemoteFs>` does not implement `RemoteFs`, so `DeadlineFs<Arc<dyn RemoteFs>>` as M1-12a describes needs a small impl. `ReadAhead<dyn RemoteFs>` works.
- **The tests are checked too:** 31 faults injected by hand. 25 of the first 30 were caught at once. Of the other 5, 3 were test gaps, now closed and re-run (retrying at the same offset after an error, over-long answers, top-ups in a small window); one showed a redundant condition, now removed, and its replacement fault is caught; one remains uncaught and is harmless: `>` for `>=` at exactly 5 s. The script was not kept.
- **Gotcha for fault runs on Windows:** killing a shell does not kill its children. The first run hung for 40 minutes on one fault because the hung test binary kept the output pipe open; use `taskkill /T` and write output to a file. A test that waits on a signal needs its own time limit, or a broken signal hangs it instead of failing it.
- **Not measured:** real throughput and memory. NFR-PERF rows stay open until M1-10 and M2-08. Spike M0-2's rates were for a free-running pipeline, not this reader.
- **Next:** M1-07.

## 2026-11-04: M1-05 `CachedFs` (branch `feat/m1-05-cachedfs`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and both script checks pass on Windows; `fmt`, `clippy`, `test` and both script checks also pass for `drivemount-vfs` in a `rust:1.99.1` container. The size check was not run: nothing in `drivemount.exe` uses this yet. `drivemount-vfs` now has 176 tests (78 unit, 60 cache, 31 contract, 3 `dyn` trait, 4 doc).

- **Added:** `CachedFs::new(inner, ttl)` in `drivemount_vfs`. Nothing wraps a backend with it yet. The profile's `cache_ttl_secs` becomes `ttl` where the mount is put together. `tokio`'s `test-util` is a dev-dependency only; `Cargo.lock` did not change.
- **Spec §5.6 tightened, because the table's rules alone leave stale data.** See the bullets added under it:
  - **Subtrees:** rename, `remove_dir` and `mkdir` clear everything below the path. Without this, `/d/f` stays visible after `/d` is renamed.
  - **Failed and dropped calls invalidate too:** a timeout says nothing about whether the server acted. It runs from a drop guard, so **M1-06 can put `DeadlineFs` above or below `CachedFs`**; the plan does not say which.
  - **Overlapping lookups:** an answer overtaken by a change to its path is returned but not stored. Paths share 256 generation counters, plus one for subtree changes, so memory stays fixed; a collision only loses one fill.
  - **Writes also invalidate the parent's listing**, since listings show size and time, and again on flush and close, since a server can update times that late. Handles that wrote nothing do not invalidate, or browsing would empty the caches. Handles follow local renames.
- **Choices the plan left open:**
  - **10k per cache, a listing weighing 1 + its entries.** Counting a listing as one entry would allow 10k huge listings, and expired entries stay until pushed out. So **a directory of 10,000 or more entries is never cached**, and its entries' attributes are not filled either. **M1-12a:** keep a snapshot per directory handle for paged `ReadDirectory`, or a big folder is listed again on each page. Worth a second look in M2-08 if that hurts.
  - Only `stat` is cached, not `lstat`; nothing in the spec's mapping needs `lstat` to be fast. `open` always goes to the server, so a negative entry can never stop a file being opened.
  - A TTL of 0 leaves the negative TTLs on, as the spec's table reads. So with TTL 0, a `desktop.ini` created by someone else can still look missing for up to 60 s, unless a listing or an open shows it.
  - Noise names match exactly as listed: `DESKTOP.INI` is an ordinary name.
- **Settled from M1-02:** `CachedFs` does not change what `read_dir` returns, so showing a link as its target is still for `SftpFs` or the adapter (M1-10/M1-12a). `CachedFs` only avoids filling `stat` from a symlink's entry.
- **Known limits:** a change that reaches a path through a symbolic link, and a rename that failed without saying whether it happened (a handle then keeps its old path), can leave attributes stale until the TTL runs out.
- **The tests are checked too:** 65 faults injected by hand, one per rule. 57 failed at least one test at once. Of the other 8, 6 were test gaps, now closed and re-run; one was a harmful line, now removed: an older "not found" arriving last wiped a newer positive answer. One remains uncaught and changes nothing observable: dropping the zero-TTL check, which only avoids a clone, since `insert` refuses expired entries anyway. The script was not kept.
- **Not measured:** memory. Three full caches may take several MiB, and entries are not removed on a timer (NFR-PERF-05 forbids wake-ups). **M2-08/M2-09:** check against NFR-PERF-04's 8 MiB per idle mount. NFR-PERF-08's "repeated listing < 20 ms" should hold but is untested. Each `mkdir` and rename walks up to 30k entries; this should be small next to a round trip, but it was not measured against NFR-PERF-07.
- **Next:** M1-06.

## 2026-11-04: M1-04 name mapping (branch `feat/m1-04-name-mapping`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and both script checks also pass in a `rust:1.99.1` container. `drivemount-vfs` now has 104 tests (66 unit, 31 contract, 3 `dyn` trait, 4 doc).

- **Added:** `remote_to_windows`, `windows_to_remote` and `resolve_name` in `drivemount_vfs`, working on one path component. Nothing calls them yet. **Plan gap:** no M1-12 row mentions name mapping, though the adapter is the only place that can call it; M1-12a needs to pick it up. No requirement names this behaviour, only spec §5.6, so `TRACEABILITY.md` has no row to update.
- **Spec §5.6 tightened, because it left these open:**
  - The whole trailing run is mapped, the plain reading of "trailing dots or spaces". **Not confirmed against NEO or SSHFS-Win:** Cygwin's manual says trailing dots and spaces are converted but gives no per-character rule, and WinFsp's source could not be fetched. If M1-12 finds that NEO shows `a..` differently, only `remote_to_windows` and its inverse change; nothing is stored.
  - `windows_to_remote` can fail. Without that, `` reaches the server as `..` and leaves the directory.
- **Choices the plan left open:**
  - A private-use dot or space is reversed only in the run at the end, and not if a real dot or space comes just before it. That is what makes every valid Windows name round-trip, including ones nobody would type, like `a.`.
  - U+F000 and U+F02F are ordinary characters both ways, so they can never become NUL or `/`.
  - Names with a literal U+F03A and the like are the one case that does not round-trip. `resolve_name` compares what Windows would show, so they still open. **M1-12a:** use the name it returns, not `windows_to_remote`, for anything that exists; use `windows_to_remote` only for creating.
  - Case folding is per-character upper-casing, like the upper-cased keys of spike M0-1: `ß` is not `SS`. Non-ASCII never folds to ASCII, so `file` does not open `fıle`. It uses Unicode's table, not NTFS's `$UpCase`; rare differences only affect the fallback.
- **The tests are checked too:** 12 faults, injected by hand, each failed at least one test. The script was not kept.
- **For later tasks:**
  - **M1-12a:** WinFsp names are UTF-16 and can hold lone surrogates, which a Rust `str` cannot; decide how to refuse them. `Ambiguous` means not found, so `NOTES` with `notes` and `Notes` listed makes a third file on create. The spec does not cover that case; it seems right, because it opens nothing by guesswork.
  - **M1-05:** `resolve_name` is O(n) over a listing and allocates only for names it has to map. Spec §10.5 wants a criterion benchmark for name mapping, not done here: no task has claimed it, and it is not in M1-04's done-when.
  - **M1-10:** the non-UTF-8 names question from M1-02 is still open.
- **Next:** M1-05.

## 2026-11-04: M1-03 `MemFs` and the contract suite (branch `feat/m1-03-memfs-contract`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and both script checks also pass in a `rust:1.99.1` container. `drivemount-vfs` now has 75 tests (39 unit, 31 contract, 3 `dyn` trait, 2 doc). The full suite with the 1 GiB file takes about 3 s in a debug build on Windows. Peak memory was not measured.

- **Differs from the plan:** `run_all(fs, root)` rather than `run_all(fs)`, because SFTP users cannot write to `/`. It works in a new directory under `root` and removes it if everything passes. `run_quick` is the same without the 1 GiB file, for extra configurations of a backend. Each call needs about 1 GiB of RAM on `MemFs`, so only one test uses `run_all`.
- **Trait docs tightened, because the suite tests them:** gaps and extensions read as zeros; a failed rename leaves both paths alone, including a missing source with `replace`; renaming a path onto itself with `replace` keeps the file; a file and a directory cannot replace each other; a missing parent may give `PathNotFound` or `NotFound`, since SFTP cannot tell them apart. **M1-10:** the §5.7 rename fallback (remove the target, then rename) has to check these first, or it loses data; the suite has cases for it.
- **Added:** `FsStats::PLACEHOLDER` (1 PiB, spec §5.7), for `SftpFs` too.
- **`MemFs` choices:** sparse 64 KiB pages, so writes past 4 GiB cost nothing. One lock for the tree and one per file, state before file. Handles keep removed files alive, as on POSIX. Reads are cut to `max_read`, and writes above `max_write` fail, to catch callers that do not split them. `statfs` counts written pages against a nominal 1 TiB, and writes never run out, so **`NoSpace` cannot be tested with it yet**.
- **`testing` feature:** `drivemount-vfs` has a dev-dependency on itself so plain `cargo test` covers it. Other crates should take the feature in `[dev-dependencies]` only. `cargo tree` shows it stays off in normal builds.
- **The suite is checked too:** `tests/contract.rs` wraps `MemFs` in 25 faults, each breaking one promise, and each must make the suite panic. `should_panic` cannot say why, so the panic sites were read by hand once; all were relevant. The fault-free wrapper must pass.
- **Not covered:**
  - **Symbolic links:** the `stat`/`lstat`/broken-link promises are untested, because `RemoteFs` cannot create links and `MemFs` has none. M1-10 needs a fixture on the Docker server, or a separate case taking a prepared link. Settle with the `DirEntry` question from M1-02.
  - **Rest of §10.2:** pipelined throughput, connection kill and deadline expiry belong to M1-06, M1-10 and M2-01.
  - **Running it for real:** the suite needs a non-root user and POSIX names, so Windows servers stay in the lab matrix. The `tester` Docker user fits, but nothing but `MemFs` has run it yet; expect real servers to find mistakes in the suite as well as in `SftpFs`.
- **Next:** M1-04.

## 2026-11-04: M1-02 `drivemount-vfs` types and traits (branch `feat/m1-02-vfs-types`)

**Status: done locally; the CI workflow has still never run** (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test`, the size check and both script checks pass on Windows; `fmt`, `clippy`, `test` and the secret check also pass in a `rust:1.99.1` container. The types have 32 tests (28 unit, 3 `dyn` trait, 1 doc); backends do not exist yet, so the traits' contract is first exercised in M1-03.

- **Decided (ADR-0001):** `async-trait`. It is a new dependency: `russh` does not use it. Native `async fn` still fails behind `dyn` on 1.99.1; boxing costs 95 ns per call by either method. `drivemount-vfs` re-exports `async_trait` and `Bytes`.
- **Differs from spec §5.4, spec updated:**
  - Added `RemoteFs::fstat`: §5.8 maps `GetFileInfo` to it, but the trait did not have it.
  - `AttrChanges::read_only` is a flag, not permission bits. The backend fetches the current permissions and calls `apply_read_only`, so a stale cache cannot overwrite the mode.
- **Choices the plan left open:**
  - `RemotePath`: a `..` above the root is an error, not clamped. `join` rejects absolute arguments rather than replacing the path as `std::path` does. NUL is rejected. Paths are UTF-8 `String`s, so `drivemount-sftp` must decide what to do with non-UTF-8 names from a server (M1-10); the spec does not say.
  - `OpenMode` constructors make nonsense like create-for-read impossible, so backends need no check.
  - `RemoteHandle` is a `u64` and not `Clone`, because `close` consumes it. `Secret` has no `Clone` either; add one only if M1-08b needs it.
  - `DirEntry::attr` does not follow symlinks. Showing a link as its target (§5.6) is left to the layer above, or to `SftpFs`; settle it in M1-05/M1-10.
- **For later tasks:**
  - **M1-07/M1-08a:** `ConnectError` has no variant for a `@revoked` host key, and §7.8 has no code. E-HOSTKEY-REJECTED's hint ("Mount again to see the prompt") would be wrong for it. Add both there.
  - **M1-08b/M1-17:** FR-SSH-05's *Ask each time* prompt offers "password, or a key file plus passphrase". `Prompter::secret` only returns a string, so it cannot pick a key file yet. `SecretRequest::allow_remember` covers the "stores nothing" half.
  - **M1-15/M1-16:** the variant docs name the §7.8 codes, but plan §11's one place mapping errors to codes and localised text does not exist yet. The `Display` text is English, for logs. E-NO-FREE-LETTER belongs to the allocator's own error. M3 and M4 add their E-SMB and E-NFS variants.
- **Secret check:** `scripts/check-secret-format.sh` finds `expose_secret()` inside formatting and logging macros, including multi-line calls. It cannot follow a value through a variable. `assert*` macros are excluded because tests compare secrets. Negative-tested with Git Bash's `awk` and with `mawk` in the container, the kind Linux runners have.
- `cargo deny` and `cargo audit` stay clean: the `russh`/`winfsp` problems in the M1-01 notes below still arrive with those crates.
- **Next:** M1-03.

## 2026-11-04: M1-01 workspace skeleton (branch `feat/m1-01-workspace`)

**Status: done locally; the CI workflow has never run.** It needs the Gitea runners (H-02, S-05). `fmt`, `clippy`, `deny`, `audit`, `build`, `test` and the header check pass on Windows and in a `rust:1.99.1` container; the size check passes on Windows (empty `drivemount.exe`: 0.20 MB).

- **Open, blocks M1-08a:** adding `russh` makes `cargo deny` and `cargo audit` fail. Its `rsa` feature pulls in `rsa` 0.10.0-rc.18, RUSTSEC-2023-0071 (Marvin timing attack, medium, no fixed version). FR-SSH-02 requires RSA keys, so dropping the feature would mean changing that requirement; the likely answer is a documented ignore in `deny.toml` and for `cargo audit`. Decide there, with the owner. Nothing is ignored yet. The workspace is clean today only because its crates have no third-party dependencies.
- **Open, blocks M1-12a:** `winfsp` pulls in `paste`, unmaintained (RUSTSEC-2024-0436). That also fails `cargo deny`. Add an ignore there, or set `unmaintained = "workspace"`, which only checks direct dependencies.
- **`deny.toml` targets take a union.** With both targets listed, Linux-only crates under Windows-gated `slint` and `tray-icon` are still checked: `ttf-parser`, `zvariant*` and `zbus_names` (via winit and accesskit), `proc-macro-error` (via gtk). Those five advisories fail too, though with `--target x86_64-pc-windows-msvc` only `rsa` and `paste` remain. Settle this when `slint` arrives (M1-16). `cargo audit` reads the whole `Cargo.lock` and ignores targets, but fails only on the `rsa` vulnerability.
- **Checked on the full pinned set in a scratch crate:** it resolves (772 crates) and compiles on Windows; the ADR-0003 licence list accepts all of it, including `ring`, Slint and `winfsp`. `winfsp` and `winfsp-sys` declare the deprecated id `GPL-3.0`: a warning only, accepted by the allow-list.
- **Pins:** the latest stable of everything, except `windows` =0.61.3, which is the version spike M0-1 tested with `winfsp`. Slint and winfsp feature sets come from the spikes. `sha2`, `hmac` and `sha1` are one major version newer than the spikes used; they compile, but M1-07 is their first real use.
- **Negative tests run (scratch copy):** `unwrap`/`expect` outside tests fail clippy and pass inside `#[cfg(test)]`; `unsafe` fails outside `drivemount-win`/`drivemount-winfsp`, and without a `// SAFETY:` comment inside them; a missing header fails, including on new untracked files; an exe over the limit fails; a `GPL-2.0-only` crate fails `deny`.
- **For later tasks:**
  - Linux needs the Windows-only crates to stay empty: keep their third-party dependencies under `[target.'cfg(windows)'.dependencies]`. `drivemount-win`, `drivemount-winfsp` and `drivemount-smb` start with `#![cfg(windows)]`.
  - `clippy.toml`'s test exemption covers `#[test]` and `#[cfg(test)]` code. Helper functions in `tests/*.rs` may need `#![allow(clippy::unwrap_used, clippy::expect_used)]`.
  - When `winfsp` is added, CI runners need LLVM/libclang and the WinFsp MSI with `ADDLOCAL=ALL` (M0-1), and `drivemount` needs a `build.rs` calling `winfsp_link_delayload()`.
  - `Secret` arrives in M1-02; add the CI grep check for `format!` of its contents (plan §11) there.
  - The workflow is in `.github/workflows/`, which Gitea also reads. It has no Docker or WinFsp steps yet (plan §9.1 adds them with M1-10 and M1-12c).
- The root `.cargo/config.toml` and `rust-toolchain.toml` also apply to `spikes/*` when built from there. Spikes now get `+crt-static`, so old size numbers may not reproduce exactly. Spike sources gained SPDX headers, so the check has no exclusions.
- **Next:** M1-02.

## 2026-11-04: M0-3 UI spike (branch `spike/m0-3-ui`)

**Status: done, go with open items.** Report: `docs/spikes/m0-3-ui.md`; logs and screenshots in `spikes/m0-3-ui/results/`. Start 160 ms, `--tray` 50 ms, working set 17.6 MiB (25.7 after a toast), exe 9.31 MiB. Plan, spec and analysis updated.

- **Decided:** toasts through `windows` directly. The app writes `HKCU\Software\Classes\AppUserModelId\<id>` at start. On this PC, a shortcut with an AUMID alone showed no toast even after 5 min (cause not found); the key alone or both together work.
- **Open for M2-04:** a toast clicked in Action Center does nothing, whether or not the app runs, so FR-NOT-04 is unmet on that path. COM activator and protocol activation not tried.
- **Open for M2-02/H-08:** real sleep/resume not tested; the owner deferred it. Only sent messages reached the hidden window. Do it first in M2-02.
- **Open for M2-08:** idle CPU with the window visible bursts past 0.1% in some 60 s windows, sometimes with no redraw; cause not found. Hidden: 0.000% every time.
- **Owner accepted** the go verdict on 2026-11-04 and considers the open items very minor, to be dealt with later.
- **Exe size:** UI + SFTP spikes total 12.13 MiB, leaving about 2.2 MiB under 15 MB. `opt-level = "s"` saves 1.3 MiB (speed not measured). M1-01 gets a CI size check.
- **Don't trust:** `Show()`, `History` and `Setting` for whether a toast appeared, `tray.rect()` (flaky), `tray-icon`'s `build()` (ignores `NIM_ADD` failure). Screen captures of the corner gave the toast results.
- **Compare manual results with the logs:** the first H-05 report and the logs disagreed on toast clicks and sleep; a short retest cleared it up.
- Run: `cargo build --release`, then `checks.ps1 all` (actions at the top of the file). It shows the window, tray icon and toasts on the desktop. `checks.ps1 cleanup` removes the shortcut and registry keys.
- PowerShell 5.1 traps met: `$null` to a .NET `string` parameter arrives as `""` (use `[NullString]::Value`); a GUI exe called with `&` doesn't block and loses its exit code.
- **Next:** G1, then M1-01.

## 2026-11-04: M0-2 SFTP spike (branch `spike/m0-2-sftp`)

**Status: done, go.** At the SFTP layer, reads and free-running writes reach 102–261% of `sftp.exe` on LAN and WAN (50 ms). Report: `docs/spikes/m0-2-sftp.md`; raw data in `spikes/m0-2-sftp/results/`. Spec §5.6, §5.7, OD-4 and plan M1-10 updated.

- **Decided:** OD-4 write-behind on, because per-call writes reach only 49% on WAN. Bound changed from the spec's 8 MiB to 4 MiB: same rate, half the metadata delay. Built in M2-08; the spike only measured an equivalent pipeline. The owner has not reviewed the 8 → 4 MiB change or the AES-GCM-first preference yet.
- **Decided:** `ring` backend (default `aws-lc-rs` needs NASM), 16 MiB window, at most 4 MiB in flight per handle, one SFTP channel.
- **Gotcha: use the WSL VM's IP for performance tests.** The `localhost:2222` relay (`wslrelay`) stalls single writes of 16–64 KiB by about 44 ms each. `bench.ps1` does this by default.
- **Open:** downloads at 64 × largest chunk intermittently run at half speed; cause not found (not the channel window). Not seen at 16 in flight.
- **Open for M1:** a hung server is detected at 58–60 s, right on FR-SSH-12's limit (`keepalive_max` = 2 should fix it; untested). Rekey during transfer untested. `cargo deny` must accept `ring`'s licence.
- Run: `cargo build --release`, `target\release\m0-2-sftp.exe prepare`, then `bench.ps1` (actions at the top of the file). `tests\docker\servers.ps1 check` first, for the key copy `sftp.exe` needs.
- PowerShell 5.1 traps met: `Tee-Object` has no `-Encoding`; `{0:F2}` uses the Polish decimal comma unless given InvariantCulture; `R` is an alias, and aliases beat functions.
- **Next:** M0-3 (UI spike), then G1.

## 2026-11-03: M0-1 WinFsp spike (branch `spike/m0-1-winfsp`)

**Status: done, go.** Scripted checks 32/32, owner's H-04 checks 6/6. Report: `docs/spikes/m0-1-winfsp.md`. Spec §5.8, FR-MNT-05/06 and plan M1-12c updated.

- **Open for M1-12c:** a running Explorer did not show the new `M:` until Explorer was restarted. `SHChangeNotify` from another process did nothing, and synchronous `WM_DEVICECHANGE` broadcasts hung on a suspended Store app. Try `WNetAddConnection2W` via `WinFsp.Np` first. Explorer also names the drive "spike (\\drivemount)" (from the UNC path), not the volume label; use `_LabelFromReg`.

- Build the spike: `cargo build --release --features system --target-dir target/system` in `spikes/m0-1-winfsp`. Run the checks: `checks.ps1` (unelevated; mounts `Q:`).
- **Decided:** `winfsp` crate with the `system` feature (installed DLL found via the registry; bundled mode fails at runtime with 1285). `FileInfoTimeout` = 1000 ms confirmed.
- **New prerequisite:** LLVM/libclang for `bindgen`, installed via winget. CI needs it, plus the WinFsp MSI with `ADDLOCAL=ALL`.
- Use `windows` 0.61 alongside `winfsp` 0.13 (error conversions), or the crate's `windows-62` feature.
- The owner's PC has remembered drive mappings `W:`–`Z:` (`Y:` → `\\wsl$\Ubuntu-22.04` is disconnected but remembered). Don't mount tests there. FR-MNT-03's check is needed for real.
- **Next:** M0-2 (SFTP throughput with russh against the S-03 server), then M0-3 (UI spike).

## 2026-11-03: Setup (S-01 to S-05)

**Status:** setup complete except S-05 (deferred to Gitea). G0 is met.

**Done**
- **S-04:** git repository (`main`), `.gitignore`, first commit of `docs/`.
- **S-01:** Rust stable 1.99.1 (`x86_64-pc-windows-msvc`, with clippy and rustfmt) via rustup; VS 2022 Build Tools 17.14 with the C++ workload; `cargo new hello && cargo run` links. Cargo tools: `cargo-deny`, `cargo-audit`, `cargo-wix`, `cargo-about` (needs `--features cli`).
- **S-02:** WinFsp 2.2 Beta5 (2.2.26286) re-installed with `ADDLOCAL=ALL`: `inc`, `lib`, `opt`, `samples` present.
  - Installers and test suites for 2.2.26286 and 2.1.25156 (minimum version, PLAT-02) are in `C:\marcin\tools\winfsp`. The MSIs are Authenticode-signed by Navimatics LLC; the test exes are unsigned.
  - `winfsp-tests-x64.exe` needs `C:\Program Files (x86)\WinFsp\bin` on PATH (otherwise it fails with STATUS_DLL_NOT_FOUND). It has no `--help`; use `--list`.
- Also installed: GitHub CLI (`gh`). It is not needed now; see below.

**Decisions (owner)**
- **No Docker Desktop.** Test servers run on Docker Engine inside WSL2 Ubuntu-22.04 (confirmed by owner).
- **No GitHub for now.** The repository stays local; it will later be pushed to the owner's LAN Gitea instance. S-05 is deferred: CI will be a GitHub-Actions-compatible workflow for Gitea Actions (self-hosted `act_runner`s, one on Windows). G0 no longer waits on S-05.

- **S-03:** after enabling Virtual Machine Platform and rebooting, WSL2 runs. Docker Engine 24.0.6 + Compose v2.21 were already installed in Ubuntu-22.04 with systemd on, so nothing was installed.
  - `tests/docker-compose.yml` (project `drivemount-test`) builds `tests/docker/sshd`: a Debian OpenSSH server on `localhost:2222` with users `tester` (password/key), `keyonly`, `certuser` (OpenSSH cert) and `totpuser` (keyboard-interactive: password + TOTP). Credentials are in `tests/docker/README.md`.
  - `tests/docker/servers.ps1 up|down|check`. `check` runs the key and cert logins from Windows (proves the WSL port forward) and the password, passphrase and TOTP logins inside the container with `expect` + `oathtool`. All six pass.
  - Keys are generated by `tests/docker/gen-keys.sh` into `tests/docker/keys/` (git-ignored).
- Added `.gitattributes`: LF everywhere except `*.ps1` (CRLF), so the shell scripts survive checkout on Windows.

**Gotchas found**
- expect: `(?i)` inside `-re` is defeated by expect's case-sensitive "gate keeper" glob optimization; use `-nocase -re`.
- Windows PowerShell 5.1: piping text to a native exe adds a BOM (sftp says "Invalid command."), and stderr from a native exe under `ErrorActionPreference=Stop` with `2>&1` throws. Use files and `LogLevel=ERROR` instead.
- Windows OpenSSH rejects private keys with inherited ACLs. `servers.ps1` copies them to `%TEMP%\drivemount-test-keys` with owner-only full control (read-only owner ACL blocks later deletion).
- PAM modules log to syslog, which the container lacks. To debug, install `busybox-syslogd` in the running container and add `debug` to the PAM line.

**Open / next**
- VirtualBox 7.0.10 and Hyper-V coexistence is being handled in a separate session (owner's request); WSL2 stays on.
- Docker Engine in WSL is from 2023 (24.0.6); upgrade if anything needs a newer API.
- Next: G0 (S-01 to S-04 done; S-05 deferred) → M0 spikes, starting with M0-1 (WinFsp in-memory drive).
