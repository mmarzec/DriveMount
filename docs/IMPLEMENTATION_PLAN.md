# DriveMount: Implementation Plan

| | |
|---|---|
| Document | Implementation plan |
| Status | Draft 3: all implementation work is done by an AI coding agent (Claude); RAM disks (M5, M6) folded in as §8a after M5-02 |
| Date | 2026-12-12 (Draft 2: 2026-11-03) |
| Inputs | [SPECIFICATION.md](SPECIFICATION.md) (what to build), [ANALYSIS.md](ANALYSIS.md) (why) |

This plan turns the specification into ordered, testable tasks.
- Every task has an ID (`M1-08a`), a "done when" check, a **You** column saying what the project owner must do (if anything), and a status box.
- Requirement IDs (FR-…, NFR-…) refer to the specification.

---

## 1. Working model

### 1.1 Roles

| Role | Does |
|---|---|
| **AI agent** | Writes all code, tests, CI workflows, scripts and docs. Runs builds, tests and benchmarks. Updates this plan's status boxes and `docs/TRACEABILITY.md`. |
| **Project owner (you)** | Makes decisions (OD-1 to OD-12). Approves admin/UAC prompts and permissions. Runs the short manual checks the AI cannot do. Tests on real hardware (second PC, NAS). Owns accounts: GitHub, code-signing certificate. |

### 1.2 What the AI cannot do alone

The AI works through a terminal and files. In this setup it cannot see the screen. Anything that needs eyes, hands, admin rights or accounts becomes a **human checkpoint** (H-xx, §1.5). This plan keeps those checkpoints few and short:

- **Automate first.** Anything checkable by script must be scripted, so the AI can verify it itself:
  - file integrity (hashes, `fsx`);
  - Win32 file operations;
  - WinFsp's test suite;
  - benchmarks;
  - log assertions;
  - UI logic through Slint's testing back-end.
- **Observable behaviour.** Every state transition is logged (spec NFR-MAINT-04), so the AI can verify reconnect, tray and lifecycle behaviour from logs after a manual step.
- **Short manual checklists.** Each checkpoint is a list that takes minutes, with a clear pass/fail per item. The owner reports the results back in the session.

### 1.3 Session protocol (work spans many AI sessions)

1. **Start:** read this plan (status boxes), `docs/TRACEABILITY.md` and the relevant spec sections. Pick the first unchecked task whose dependencies are done.
2. **Implement:** write the task's code and tests. Run `cargo fmt`, `cargo clippy -D warnings` and the test suites locally, the same steps CI runs.
3. **Close:**
   - tick the task's status box;
   - update `docs/TRACEABILITY.md`;
   - update the spec if behaviour differs;
   - add notes for the next session to `docs/PROGRESS.md`: decisions, open issues, anything half-done.
4. **Commit** each task on its own branch, as the owner allows: standing permission to commit to feature branches is recommended. The owner merges or approves pushes.

Tasks are sized to fit in one session, or a few. Large items are split (`a`/`b`/`c`).

### 1.4 State of the development machine (checked 2026-11-03)

| Item | State | Action |
|---|---|---|
| OS | Windows 10 Home 22H2, 24 logical CPUs | Also the main manual test target (PLAT-01) |
| Git | Installed | `C:\marcin\fs-manager` is not a repository yet → S-04 |
| Rust toolchain | **Not installed** | S-01 |
| MSVC build tools / Windows SDK | Not verified | S-01 |
| WinFsp | **2.2 beta installed** (`winfsp-x64.dll` 2.2.26286, "2026 Beta5"), runtime only: no Developer files, no test tools | S-02 |
| Docker | Docker Engine 24.0.6 + Compose v2.21 already inside WSL2 Ubuntu-22.04 (found during S-03); no Docker Desktop | S-03 ✅ |
| WSL | WSL 2 (3.0.3); Virtual Machine Platform enabled 2026-11-03; systemd on. VirtualBox 7.0.10 also used on this PC and must coexist with Hyper-V | S-03 ✅ |
| GitHub CLI (`gh`) | Installed, but unused: the remote will be the owner's LAN Gitea | S-05 |
| LLVM / libclang | LLVM 23.1.4 (`C:\Program Files\LLVM`), installed in M0-1: `winfsp-sys` runs `bindgen` on every build. CI runners need it too | M0-1 ✅ |

### 1.5 Human checkpoints

| ID | When | What you do | Time needed |
|---|---|---|---|
| H-01 | Setup | Approve UAC prompts for the Rust/VS Build Tools, WinFsp Developer and Docker/WSL installs; reboot if asked | ~30 min (mostly waiting) |
| H-02 | Later | Create the repository on the LAN Gitea instance, register Gitea Actions runners (Linux + Windows), give the AI a way to push | ~30 min |
| H-03 | Before M1 | ✅ **OD-1 decided 2026-11-03: GPLv3 open source** ([ADR-0003](adr/0003-licence-gplv3.md)) | done |
| H-04 | M0-1 | Explorer checklist on the spike drive (drag-drop, Office save, Network locations…) | ~20 min |
| H-05 | M0-3 | Check the tray, close-to-tray, toast click and sleep/resume on the UI spike | ~15 min |
| H-06 | M1-16/17 | Look at the main window and dialogs (100% and 150% scaling) and report anything wrong | ~20 min per round |
| H-07 | M1-19 | Manual items of the M1 exit checklist (§9.2) | ~45 min |
| H-08 | M2-02/03/04/06 | Sleep/resume, Wi-Fi switch, sign-out with mounts, tray and toast behaviour | ~45 min. Done 2026-11-13: two fixes (tray clicks after the first were dropped; the Drive list called another profile's letter free) |
| H-09 | M2-09 | Start the 4 h soak (shortened from 72 h by the owner, 2026-11-13); keep the PC on, and don't use it for anything else during the run | 4 h of wall clock. Done 2026-11-13 (failed, fixed; not repeated by the owner's decision) |
| H-10 | M2-11 (before M4-07) | **Decide OD-3** and obtain the code-signing certificate / Azure Trusted Signing account | account setup. OD-3 decided 2026-11-14: SignPath; `drivemount.exe` has a version resource (2026-11-18); the SignPath Foundation application and project setup are still to do. Needed only for v1.0.0 (end of M4); v0.2.0 ships unsigned |
| H-11 | M2-10 (before M4-07) | Install, upgrade and uninstall the MSI on a clean Windows 11 Pro machine (or VM) | ~30 min. Skipped for v0.2.0 (owner, 2026-11-16). **Done 2026-11-18:** the owner tested 0.2.0 on Windows 11 Pro, no issues |
| H-12 | M3-05 | SMB tests against your real servers (NAS, Windows share) | ~30 min |
| H-13 | M4-06 | NFS tests against your real servers (NAS) | ~30 min |
| H-14 | M5-02 | Review and approve the RAM disk spec changes and ADR-0006 | ~30 min. **Done 2026-12-12:** approved |
| H-15 | M5-09 | With a 2 GiB mode 2 RAM disk holding files, sign out and in, then restart Windows, and check the files are back; repeat with the timer on and a forced shutdown | ~30 min |
| H-16 | M5-10 | Approve release 0.4.0 | ~10 min |
| H-17 | M6-01 | Approve the ADR-0006 addendum and the spec changes for continuous mode | ~20 min |
| H-18 | M6-08 | Optional: a hard reset (hold the power button) while a continuous drive is being written, then check what recovered | ~15 min |
| H-19 | M6-09 | Approve release 0.4.x | ~10 min |

### 1.6 Gates

Work does not pass a gate until its conditions hold.

| Gate | Before | Conditions |
|---|---|---|
| **G0** | M0 | Setup tasks S-01 to S-04 done (S-05 deferred until the Gitea remote exists) |
| **G1** | M1 | All three spikes are "go" (or a fallback is chosen); OD-1 licence decided ✅ (ADR-0003); OD-4 (write-behind) decided |
| **G2** | M2 | M1 exit checklist passes |
| **G3** | M3 | M2 tasks done, except M2-11 (signing), which moves to the v1.0.0 release. No release at the end of M2 (owner, 2026-11-16) |
| **G4** | v0.2.0 release (end of M3) | M3 exit criteria and the v0.2.0 checklist (§9.3) pass. **Unsigned** pre-release |
| **G5** | v1.0.0 release (after H-10) | M4 exit criteria and the v1.0.0 checklist (§9.4) pass. First **signed** release. From OD-6 it also includes RAM disks, so it follows G6 and G7 |
| **G6** | v0.4.0 release (end of M5) | M5 tasks done, H-14 to H-16 passed, the 0.4.0 checklist (§9.5) passes, including an upgrade from 0.3.0 that keeps the existing profiles. **Unsigned** pre-release (§8a.3) |
| **G7** | v0.4.x release (end of M6) | M6 tasks done, H-17 to H-19 passed (H-18 optional), the §9.5 checklist passes. **Unsigned** pre-release (§8a.4) |

### 1.7 Refinement of the specification found while planning

**SC-1: crate layering.** Spec §5.2 places the `Prompter` trait and the mount manager in `drivemount-core`. But `drivemount-sftp` also needs `Prompter`, and `drivemount-core` would need to know every backend. That creates a dependency cycle and ties `drivemount-core` to Windows. The fix:

- The shared traits move to the lowest crate, `drivemount-vfs`: `RemoteFs`, `Connector`, `MountBackend`, `Prompter` and `Secret`.
- `drivemount-core` depends only on `drivemount-vfs`. It gets backends from a factory that the app supplies, so it stays platform-independent and its tests run on Linux.

```
drivemount-vfs ◀── drivemount-sftp, drivemount-nfs                 (portable)
drivemount-vfs ◀── drivemount-core                          (portable: profiles, config, MountManager)
drivemount-vfs ◀── drivemount-winfsp, drivemount-smb, drivemount-win      (Windows)
apps/drivemount ──▶ all of the above; BackendFactory: Profile → Box<dyn MountBackend>
```

Spec §5.2 now matches (M1-01).

---

## 2. Overall sequence and timing

```
Setup ─▶ M0 spikes ─▶ G1 ─▶ M1 core mount ─▶ G2 ─▶ M2 SSH complete ─▶ G3 ─▶ M3 SMB ─▶ G4 (v0.2.0, unsigned) ─▶ M4 NFS (v0.3.0, unsigned)
 H-01      H-04         H-03     H-06, H-07           H-08, H-09               H-11, H-12                      H-13
 H-02      H-05

  ─▶ M5 RAM disk ─▶ G6 (v0.4.0, unsigned) ─▶ M6 continuous ─▶ G7 (v0.4.x, unsigned) ─▶ G5 (v1.0.0, signed)
     H-14, H-15, H-16                         H-17, H-18, H-19                          H-10
```

**Rough calendar for AI-driven work:**

| Phase | Calendar (rough) | What sets the pace |
|---|---|---|
| Setup | hours | Your installs (H-01, H-02) |
| M0 spikes | 1–3 days | The Explorer and tray checks (H-04, H-05) |
| M1 core mount | ~1½–2½ weeks | Rust compile/test loops, WinFsp debugging, UI review rounds (H-06) |
| M2 SSH complete | ~1½–2 weeks | 4 h soak (H-09) |
| M3 SMB → **v0.2.0 (unsigned)** | ~1 week | Installer check (H-11), tests on your real servers (H-12) |
| M4 NFS → **v0.3.0 (unsigned)** | ~1–1½ weeks | Tests on your real servers (H-13) |
| M5-01 spike | 1 day | The paging and local-disk questions |
| M5-02 to M5-06 (mode 1 usable) | 3–4 days | `RamFs` rework; H-14 and H-06 rounds |
| M5-07 to M5-10 (mode 2, **v0.4.0**) | 2–3 days | Shutdown behaviour; H-15 needs reboots |
| M6 (mode 3b, **v0.4.x**) | 1–1½ weeks | Crash testing and recovery |
| **v1.0.0 (signed)** | days, once H-10 is done | The signing account (H-10) |

These are rough ranges, not commitments:
- They assume checkpoints are answered within about a day.
- Waiting on checkpoints, wall-clock tests and accounts dominate the schedule more than writing code does.
- Low-level Windows file system work can need several debugging rounds.

**Critical path:** S-01 → M0-1 → M1-12a–c (WinFsp adapter) → M1-19 → M2-01 (reconnect) → M2-09 (reliability, soak) → M3-06 (v0.2.0) → M4-07 (v1.0.0, needs H-10 for signing). For RAM disks: M5-02 → M5-03 → M5-05 → M5-06 → M5-09 → M5-10 (§8a.3).

---

## 3. Setup

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| S-01 | **Rust toolchain:** install `rustup` with the stable `x86_64-pc-windows-msvc` target, then Visual Studio Build Tools with the "Desktop development with C++" workload (MSVC linker + Windows 10/11 SDK), both via `winget`. Then `cargo install cargo-deny cargo-audit cargo-about cargo-wix`. | `cargo new hello && cargo run` works; `link.exe` found | H-01: approve UAC | ☑ |
| S-02 | **WinFsp for development:** re-run the WinFsp installer with the **Developer** feature (headers, import libraries, `fsext`). Download the matching `winfsp-tests` zip. Keep the latest stable 2.1.x installer, so tests also run on the minimum supported version (PLAT-02). | `winfsp-tests-x64.exe --list` runs (needs `C:\Program Files (x86)\WinFsp\bin` on PATH; installers and tests kept in `C:\marcin\tools\winfsp`); Developer files present under `C:\Program Files (x86)\WinFsp\inc` and `lib` | H-01: approve UAC | ☑ |
| S-03 | **Test servers:**<br>• **Option A (recommended):** Docker Engine (`docker-ce` + compose plugin) inside the WSL2 Ubuntu distro, driven from Windows with `wsl docker compose …`, so the same `docker-compose.yml` runs locally and in CI. **No Docker Desktop** (owner's decision, 2026-11-03).<br>• **Option B:** WSL2 Ubuntu with `openssh-server`, set up by script (`tests/wsl/setup-sshd.sh`).<br>• Either way, add users for password, key, certificate and keyboard-interactive (TOTP) logins. | `sftp -P 2222 tester@localhost` works from Windows for each auth method. Done: `tests/docker/servers.ps1 up` / `check` (see `tests/docker/README.md`) | H-01: approve installs, reboot | ☑ |
| S-04 | `git init`; `.gitignore` (target/, *.msi); first commit of `docs/`. | Repository with `docs/` committed | Approve commit | ☑ |
| S-05 | **CI skeleton (deferred):** the repository stays local for now; it will later be pushed to the owner's LAN Gitea instance, not GitHub. The GitHub-Actions-compatible workflow now exists (`.github/workflows/ci.yml`, M1-01; Gitea Actions runs it). Running it needs self-hosted `act_runner`s, including one on Windows. | Both jobs green on Gitea | H-02: set up the Gitea repo and runners | ☐ |

---

## 4. M0: Spikes

Spikes are throw-away code in `spikes/<name>/`, outside the main workspace. Each one ends with a report in `docs/spikes/<id>.md` covering:
- what was tried;
- the measured numbers;
- the settings chosen;
- go / no-go;
- the consequences for the spec.

### M0-1: WinFsp in-memory drive (risk: "network-drive mode from an unelevated process")

**Status: ☑ Go (2026-11-03).** Report: [spikes/m0-1-winfsp.md](spikes/m0-1-winfsp.md). Explorer-notification and label issues moved to M1-12c.

1. Create `spikes/m0-1-winfsp`, depending on the `winfsp` crate.
   - Add `build.rs` with `winfsp::build::winfsp_link_delayload()`.
   - Find out whether the default (bundled) link mode works, or whether the `system` feature plus S-02's Developer files are needed.
2. Implement a minimal in-memory file system with `FileSystemContext`. It needs these callbacks:
   - metadata and security: `get_security_by_name`, `get_file_info`, `set_basic_info`, `get_volume_info`;
   - handles: `create`, `open`, `overwrite`, `cleanup`, `close`, `flush`;
   - data: `read`, `write`, `set_file_size`;
   - directories, rename and delete: `read_directory`, `rename`, `set_delete` / `can_delete`.
3. Mount it as `Z:` from a **normal (unelevated)** console with `VolumePrefix = \drivemount\spike`, then repeat without a prefix.
4. **Scripted checks (AI):**
   - create, rename and delete files and folders through Win32 calls;
   - copy in and out a 1 GB file and 10,000 small files with hash checks;
   - `robocopy /MIR`;
   - `ReplaceFile`;
   - kill the process while mounted and check with `GetLogicalDrives` that the letter is gone (NFR-REL-04);
   - `FileInfoTimeout` = 0, 1000 ms and 5000 ms, compared by operation counts from logging.
5. **Manual checks (H-04):**
   - the drive shows under *Network locations* with its label;
   - drag and drop;
   - Notepad save;
   - Word/LibreOffice save;
   - delete confirmation (network drives delete permanently);
   - thumbnails.
6. Record the final volume parameter set. This becomes spec §5.8.

**Go:** all checks pass unelevated in network mode, and the letter disappears on kill.

**Fallbacks:**
- if only network mode fails → plain drive mount (no prefix);
- if the crate itself is unusable → a Dokany (`dokan` crate) spike.

### M0-2: SFTP throughput with russh (risk: "`russh-sftp` maturity and throughput"), fully automated

**Status: ☑ Go (2026-11-04).** Report: [spikes/m0-2-sftp.md](spikes/m0-2-sftp.md). OD-4 decided: write-behind on, 4 MiB bound (built in M2-08). Performance tests must connect to the WSL VM's IP, not `localhost`.

1. Create `spikes/m0-2-sftp`: connect with `russh` (key auth) to the S-03 server and open the SFTP subsystem with `russh-sftp`.
   - Check that its **low-level request API** (offset-based `read`/`write` on a handle, many requests in flight) is available, e.g. a raw session type.
   - Otherwise, plan the fallback client.
2. Benchmark downloads and uploads of a 1 GB file:
   - **Variables:** chunk size (32 KiB / 64 KiB / max from `limits@openssh.com`) × requests in flight (1, 8, 32, 64).
   - **Upload modes:** (a) "per-call": 1 MiB calls, each acknowledged before the next, as WinFsp writes would be in v1; (b) a free-running pipeline.
3. Baseline: Windows OpenSSH `sftp.exe` get/put of the same file (default settings).
4. Repeat on a WAN profile with 50 ms delay on the server side: `tc qdisc add dev eth0 root netem delay 50ms` in WSL/Docker.
5. Also measure the cost of listing 1,000 entries and of `stat`.
6. Check `keepalive@openssh.com` handling and that dropping the TCP connection is detected promptly.

**Go:** ≥ 90% of OpenSSH on LAN and WAN (NFR-PERF-06).

**Decides OD-4:**
- if per-call writes reach ≥ 90% on WAN → no write-behind;
- otherwise → bounded write-behind (spec §5.6).

**Fallback:** our own SFTP v3 client directly on a `russh` channel. It adds one extra work package to M1.

### M0-3: Slint window + tray + Windows messages (risk: "Slint/tray integration")

**Status: ☑ Go with open items (2026-11-04).** Report: [spikes/m0-3-ui.md](spikes/m0-3-ui.md). Toasts need a registry AUMID, not a shortcut. Open: Action Center toast clicks (M2-04), real sleep/resume deferred by the owner (M2-02, H-08), idle-CPU bursts with the window visible (M2-08).

1. Create `spikes/m0-3-ui`: a Slint window (winit back-end, software renderer, Fluent style) with a list of 20 fake rows.
2. Tray icon and menu with the `tray-icon` crate on the UI thread. Events go to Slint through `slint::invoke_from_event_loop`, with no polling timers.
3. Close-to-tray: the close request hides the window, `run_event_loop_until_quit()` keeps running, and the tray "Open" item shows the window again.
4. Add a **hidden top-level window** (not message-only, because message-only windows do not get broadcasts). Log its `WM_POWERBROADCAST` (sleep/resume) and `WM_QUERYENDSESSION` messages.
5. Toasts: show a toast from an unpackaged exe. Confirm that a Start-menu shortcut carrying an AppUserModelID is needed, and that a click on the toast activates the window.
6. **AI measures:** cold start to first frame (logged), working set after 60 s, release exe size.
7. **Manual checks (H-05):** tray menu, close-to-tray, toast click, sleep/resume. The AI then confirms the expected messages in the log.

**Go:** all items work; start < 250 ms; working set < 40 MB; exe size leaves room under 15 MB (raised to 30 MB by the owner on 2026-11-08).

**Fallbacks:**
- raw `Shell_NotifyIcon` in `drivemount-win`;
- if memory is too high, try another Slint renderer.

**G1 checklist:**
- three spike reports written ✅;
- OD-1 (licence) decided ✅ GPLv3 (ADR-0003);
- OD-4 decided ✅ write-behind on (M0-2);
- spec updated with the spike results (volume flags, write mode) ✅.

---

## 5. M1: Core mount

**Goal:** a user can add an SSH profile in the UI, mount it as a drive, use it in Explorer, and unmount it. Reconnect, tray and installer come in M2.

### WP 1.A: Workspace and shared types

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-01 | **Workspace skeleton**:<br>• root `Cargo.toml` with `[workspace]`, `[workspace.dependencies]` (versions pinned) and `[workspace.lints]`: `unsafe_code = "deny"` except in `drivemount-win`/`drivemount-winfsp`; clippy `unwrap_used` and `expect_used` denied outside tests;<br>• `rust-toolchain.toml`, `rustfmt.toml`, `deny.toml` (licence allow-list from ADR-0003);<br>• licensing per NFR-LIC-01: `LICENSE` (GPLv3 text), `license = "GPL-3.0-or-later"` in every crate, SPDX headers, plus a CI check for missing headers;<br>• empty crates from spec §5.2 and the `apps/drivemount` binary (`windows_subsystem = "windows"`);<br>• CI jobs: `fmt`, `clippy -D warnings`, `deny`, `test`, and an exe size check (M0-3 leaves about 2.2 MiB of margin);<br>• `docs/TRACEABILITY.md` and `docs/PROGRESS.md`;<br>• apply SC-1 to spec §5.2. | `cargo build --workspace` and CI green on Windows and Linux. **Done locally:** all CI steps pass on Windows and in a Linux container; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-02 | **`drivemount-vfs` types and traits**:<br>• `RemotePath` (normalised POSIX path: join, parent, file_name, no `..` escapes);<br>• `Attr`, `DirEntry`, `OpenMode`, `AttrChanges`, `FsStats`, `Capabilities`;<br>• `FsError` (NotFound, PathNotFound, PermissionDenied, Exists, NotEmpty, NotSupported, ReadOnly, Timeout, ConnectionLost, NoSpace, Other);<br>• the traits `RemoteFs`, `Connector`, `MountBackend`, `Prompter`;<br>• `Secret<T>` (zeroize on drop, `Debug` = `***`).<br>Write **ADR-0001**: `async-trait` vs boxed futures for `dyn` traits. | Types compile; doc comments on all public items; ADR committed. **Done:** `async-trait` chosen ([ADR-0001](adr/0001-async-traits.md)); the compiler enforces doc comments (`deny(missing_docs)`) | – | ☑ |
| M1-03 | **`MemFs` and the contract test suite**:<br>• `MemFs` (in-memory `RemoteFs`, behind the `testing` feature);<br>• a generic async suite `drivemount_vfs::contract::run_all(fs, root)` covering spec §10.2: offsets, truncate, rename ± replace, mkdir/rmdir non-empty, remove, set times and the read-only bit, statfs, 0 B…1 GiB sizes. | Suite passes against `MemFs` on Linux and Windows. **Done locally:** passes on Windows and in a Linux container; the workflow itself first runs with S-05/H-02 | – | ☑ |

### WP 1.B: VFS behaviour (portable)

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-04 | **Name mapping**: Windows ↔ remote names. `\ : * ? " < > \|`, 0x01–0x1F and trailing dot/space map to U+F000 + code and back. Add a case-insensitive resolver over a listing: exact match first, then a unique case-insensitive match. | Property tests (`proptest`) prove round-trips; ambiguity tests. **Done locally:** passes on Windows and in a Linux container; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-05 | **`CachedFs<F>`**: a `RemoteFs` wrapper with attribute, directory and negative caches.<br>• Bounded size (10k entries).<br>• TTL from the profile; negative TTL 1 s, or 60 s for the noise names.<br>• Invalidation rules from spec §5.6.<br>• Tests use `tokio::time::pause()`. | Each invalidation rule has a test; NFR-REL-02 test passes on `CachedFs<MemFs>`. **Done locally:** passes on Windows and in a Linux container; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-06 | **`DeadlineFs<F>`** and **read-ahead**.<br>• **Deadline wrapper:** applies `op_timeout`, maps expiry to `FsError::Timeout`, and signals "suspect" on a `watch` channel.<br>• **Read-ahead:** a per-handle reader that detects sequential access, grows its window from 128 KiB to 4 MiB, and splits reads into chunks with up to 64 in flight. | Tests: a slow `MemFs` produces Timeout at the deadline; a sequential read issues the expected chunk pattern. **Done locally:** passes on Windows and in a Linux container; the workflow itself first runs with S-05/H-02 | – | ☑ |

### WP 1.C: SFTP backend (portable; tests against Docker/WSL servers)

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-07 | **`known_hosts` module**:<br>• parse plain, hashed (`\|1\|` HMAC-SHA1), `[host]:port`, multiple keys per host and `@revoked`;<br>• match → Known / Unknown / Changed{line} / Revoked;<br>• append with a lock file; follow the existing file's hashing style;<br>• SHA256 fingerprint formatting identical to `ssh-keygen -l`. | Fixture tests, including one file shared with `ssh.exe`. **Done locally:** passes on Windows and in a Linux container, and real `ssh.exe` agrees on one file against the S-03 server; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-08a | **SFTP `Connector`: transport and host keys**:<br>• DNS resolution (→ `Dns` error), TCP connect with a timeout;<br>• the `russh` client config: algorithms per spec §8, channel window ≥ 16 MiB, keep-alive;<br>• `check_server_key` → known_hosts → `Prompter::host_key`; ask the server for the key types on file first (`KnownHosts::known_key_types`), as `ssh` does, or a server with a newer key type looks changed;<br>• SFTP subsystem (→ `SftpUnavailable`), `limits@openssh.com`, `realpath` for `~`;<br>• every failure classified into the §7.8 codes;<br>• settle RUSTSEC-2023-0071 with the owner: `russh`'s `rsa` feature makes `cargo deny` and `cargo audit` fail (M1-01, see `docs/PROGRESS.md`). | Integration tests for each error class and each host-key outcome against the S-03 server. **Done locally:** passes on Windows and in a Linux container against the S-03 servers, with [ADR-0004](adr/0004-rustsec-2023-0071.md) settling the advisory. `Connector` itself waits for `SftpFs` (M1-10), and login is a given password until M1-08b; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-08b | **SFTP `Connector`: authentication**:<br>• agent: `\\.\pipe\openssh-ssh-agent`, then Pageant;<br>• key file: OpenSSH/PEM; passphrase via `Prompter`; `-cert.pub` detection; `.ppk` → `KeyFormat`;<br>• password;<br>• keyboard-interactive, with automatic answering of password prompts. | Integration tests for each auth method (password, key, passphrase key, agent, certificate, TOTP). **Done locally:** passes on Windows and in a Linux container against the S-03 server. The agent tests use an in-process agent on a named pipe on Windows, and real `ssh-agent` on Linux; Windows' own agent and Pageant have not run (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-09 | **Jump host**: connect to the jump host, open a `direct-tcpip` channel, run the target session over the channel stream. Each host key is verified separately. | Test with a two-container compose file (bastion + target). **Done locally:** passes on Windows and in a Linux container against the S-03 servers, with bastion and target services in the existing compose file; the workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-10 | **`SftpFs`** (`RemoteFs` over SFTP):<br>• a handle table;<br>• pipelined chunked read/write (sizes from M0-2: 64 chunks and at most 4 MiB in flight);<br>• extensions with fallbacks: `posix-rename`, `fsync`, `statvfs` (1 PiB when absent);<br>• Windows OpenSSH path normalisation (`/C:/`);<br>• SFTP status → `FsError` mapping: every error that is neither a status nor a timeout is `ConnectionLost` (russh-sftp reports dead sessions as varying strings);<br>• `keepalive_max` = 2 if M0-2's 60 s for a hung server is confirmed (FR-SSH-12);<br>• a test that a rekey during a transfer works. | Contract suite passes against OpenSSH and ProFTPD `mod_sftp`; throughput within 5% of the M0-2 numbers. **Done locally:** passes on Windows and in a Linux container against the S-03 servers; throughput measured on Windows only (see `docs/PROGRESS.md`). Real Windows OpenSSH has not run, and `russh-sftp`'s limits need the owner's decision; the workflow itself first runs with S-05/H-02 | – | ☑ |

### WP 1.D: Windows layer

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-11 | **`drivemount-win` helpers** (windows-rs):<br>• Credential Manager wrapper (`CredWriteW`/`CredReadW`/`CredDeleteW`, targets from NFR-SEC-01) returning `Secret`;<br>• drive-letter queries (`GetLogicalDrives` + `WNetGetConnectionW`);<br>• `SHChangeNotify` drive add/remove;<br>• open Explorer (`ShellExecuteW`);<br>• WinFsp detection (registry `InstallDir` + DLL file version ≥ 2.1). | Windows-only tests: credential round-trip and delete; letter detection with a test `subst` drive; version parse. **Done locally:** passes on Windows, with the crate empty and building in a Linux container. `SHChangeNotify` reaching a listener could not be shown (see `docs/PROGRESS.md`); M1-12c settles what Explorer needs. The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-12a | **`drivemount-winfsp` adapter: read path**:<br>• `WinFspBackend` skeleton over `Arc<dyn RemoteFs>` wrapped as `CachedFs<DeadlineFs<…>>`;<br>• `block_on` with a deadline on the dispatcher threads;<br>• per-file context (path, lazily opened handle, is-directory, read-ahead state);<br>• `get_volume_info`, `get_security_by_name` (fixed security descriptor: full control for the current user), `open`, `read`, `get_file_info`, `read_directory`, `get_dir_info_by_name`, `close`;<br>• NTSTATUS mapping table. | Mounted `MemFs`: listing, reading and attribute queries pass scripted Win32 tests. **Done locally:** passes on Windows, with the crate empty and building in a Linux container. Every drive is read-only until M1-12b, and a real `SftpFs` through a drive waits for M1-12c (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-12b | **`drivemount-winfsp` adapter: write path**: `create`, `overwrite`, `write`, `flush`, `set_basic_info`, `set_file_size`, `can_delete`/`set_delete`, `cleanup` (delete-pending, flush), `rename`. | Mounted `MemFs` passes CopyFileEx, MoveFileEx, ReplaceFile, delete and attribute tests, and `fsx` 10k operations. **Done locally:** passes on Windows, with the crate empty and building in a Linux container. `fsx` is a Rust version with the same operations (`crates/drivemount-winfsp/tests/fsx.rs`), as it has no ready Windows build. A real `SftpFs` through a drive waits for M1-12c (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-12c | **`drivemount-winfsp` adapter: mount lifecycle and test harness**:<br>• volume parameters from M0-1; `MountBackend::mount`/`unmount`; thread count from settings;<br>• a Windows test harness that mounts `MemFs` and an in-process `russh` SFTP server;<br>• the agreed `winfsp-tests` subset, with exclusions and reasons in `tests/winfsp-tests-exclusions.txt`;<br>• the same tests wired into CI;<br>• **Explorer integration** (spike M0-1 §7): make a running Explorer show and hide the drive (try `WNetAddConnection2W` via `WinFsp.Np` first; never a synchronous broadcast), and the profile name as the Explorer label (`_LabelFromReg`). | Harness and `winfsp-tests` subset green locally and in CI; owner confirms a running Explorer shows "Name (X:)" within 1 s, without restarting Explorer. **Done locally:** passes on Windows, and the owner confirmed Explorer on 2026-11-05 through `tests/explorer.rs`. Hiding takes about 1.2 s, which the owner accepted (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | H-06 | ☑ |

### WP 1.E: Engine (portable)

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-13 | **Profile model and validation**:<br>• `Profile { id, name, protocol: Sftp(SftpProfile) /* Smb, Nfs later */, flags… }`;<br>• all spec §7.3 rules as pure functions returning field-level errors;<br>• paste parsing (FR-PROF-05). | One unit test per validation rule; paste-parsing tests. **Done locally:** passes on Windows and in a Linux container. The dialog that uses it is M1-17 (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-14 | **`ConfigStore`**:<br>• `config.toml` load and save with serde/toml;<br>• `schema_version` and a migration hook;<br>• unknown keys kept (`#[serde(flatten)] extra`);<br>• atomic write via temp file + persist, with `.bak`;<br>• a broken file → read-only mode (NFR-REL-05);<br>• a `SecretStore` trait (Windows implementation from M1-11; in-memory for tests). | Round-trip, unknown-key, corrupt-file and newer-schema tests. **Done locally:** passes on Windows and, for `drivemount-core`, in a Linux container (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-15 | **`MountManager` (without reconnect)**:<br>• one actor task per profile owning its state machine (spec §5.5, minus the Reconnecting rows);<br>• commands Mount, Unmount, Cancel (`CancellationToken`), Test, Save, Delete;<br>• `MountEvent` broadcast;<br>• a letter allocator over a `DriveLetters` trait (Auto from Z downwards; skip A, B and C; conflict policy);<br>• backends created through the app-supplied `BackendFactory`;<br>• profile delete also deletes its secrets (FR-PROF-07); connection fields are locked while mounted (FR-PROF-08). | State-machine tests with a mock backend cover every transition implemented in M1; allocator tests. **Done locally:** passes on Windows and, for `drivemount-core`, in a Linux container, along with the real factory through real drives against the S-03 server (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |

### WP 1.F: Application and UI

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M1-16 | **Main window (Slint)**:<br>• rows with status dot, name, address and letter, primary button, ⋯ menu;<br>• status bar and empty state;<br>• WinFsp banner (FR-APP-06);<br>• keyboard shortcuts (spec §7.7);<br>• System/Light/Dark theme;<br>• all strings in `@tr()`.<br>UI logic is tested with Slint's testing back-end. | UI logic tests pass; owner confirms the layout matches the spec §7.1 mock-up at 100% and 150% scaling; keyboard-only walkthrough works. **Search and groups were dropped by the owner on 2026-11-05.** **Done locally, and the owner confirmed H-06 on 2026-11-05:** `cargo run -p drivemount --example main_window` shows the window with made-up connections (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | H-06 | ☑ |
| M1-17 | **Profile dialog and prompts**:<br>• the Add/Edit dialog with an Advanced section;<br>• inline validation through Rust callbacks;<br>• drive dropdown that marks free letters;<br>• Test connection (FR-PROF-06);<br>• secret prompt, host-key trust prompt and changed-key dialog (spec §7.4);<br>• a `Prompter` implementation that serialises prompts and brings the window to the front. | Dialog logic tests pass; owner confirms the flows look right against the S-03 server. **Done locally, and the owner confirmed H-06 on 2026-11-06:** `cargo run -p drivemount --example connect -- --fresh` is the real engine with a scratch configuration (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | H-06 | ☑ |
| M1-18 | **App wiring**:<br>• `main.rs` builds the Tokio runtime, initialises `tracing` (file appender, rolling, level from config) and loads the config;<br>• `BackendFactory` (SFTP → WinFsp), which M1-15 has written, in `apps/drivemount`'s library: put it together with `MountManager` here;<br>• UI ↔ engine channels (`mpsc` commands; `broadcast` events through `invoke_from_event_loop`);<br>• a dev-only example `examples/mount_one.rs` (not shipped), so the AI can drive mounts without the UI. | `examples/mount_one.rs` mounts, verifies and unmounts a profile by script; `drivemount.exe` starts and shows saved profiles. **Done locally:** `tests/mount_one.rs` and `tests/drivemount_exe.rs` pass against the S-03 server (see `docs/PROGRESS.md`). The workflow itself first runs with S-05/H-02 | – | ☑ |
| M1-19 | **M1 exit verification**: run the automated part of the M1 checklist (§9.2), hand the manual part to the owner, fix what fails, write `docs/spikes/m1-exit.md` with the results. | All M1 checklist items pass. **Done locally:** every item passes, with H-07 done by the owner (one fix, H7-1); "in CI" waits for H-02. See `docs/spikes/m1-exit.md` | H-07 | ☑ |

---

## 6. M2: SSH completion

M2 makes the SSH feature set complete. It ends without a release (owner, 2026-11-16): the first published build is the unsigned v0.2.0 at the end of M3, and signing (M2-11) is needed only for v1.0.0 at the end of M4.

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M2-01 | **Reconnect** (FR-REC-01 to FR-REC-07):<br>• **Health:** `Connector` reports health from keep-alive misses, transport errors and the DeadlineFs suspect signal.<br>• **State and backoff:** the Reconnecting state uses backoff 1→2→4→8→16→32→60 s; auth failure or host-key change stops it.<br>• **Adapter during reconnect:** it holds the current session in an `ArcSwap` plus a `watch`, so calls during reconnect wait up to the deadline and then return `ConnectionLost` → `STATUS_NETWORK_UNREACHABLE`.<br>• **Handles:** each handle carries a session generation and is reopened by path (no truncation) on first use after a reconnect. | Automated tests: server kill/restart during a large read finishes with a matching hash; cable-pull simulation (iptables DROP) gives an error within 15 s and never hangs; a password change on the server → Error, no retries. **Done locally:** all three pass, the first and third against OpenSSH in S-03 (`apps/drivemount/tests/real_drive.rs`). The cable pull is a proxy in the test process that holds all data back with TCP open, which is what iptables DROP looks like to the client, at a 3 s timeout. The session sits in a `watch` alone (`SessionFs`), with no `ArcSwap`. See `docs/PROGRESS.md` | – | ☑ |
| M2-02 | **Windows events**: hidden top-level window (from M0-3) for `PBT_APMRESUMEAUTOMATIC` and `WM_QUERYENDSESSION`/`WM_ENDSESSION`; `NotifyIpInterfaceChange` callback → engine command `NetworkChanged` (immediate retry, keep-alive probe). | Owner runs sleep/resume, Wi-Fi switch and sign-out; logs show the drive working within 5 s of the network being up and an unmount within 5 s of sign-out (FR-APP-05). **Done locally:** the code and its automated tests; the window has a thread of its own, and IP address changes count too. H-08 done 2026-11-13. See `docs/PROGRESS.md` | H-08 | ☑ |
| M2-03 | **Tray** (FR-TRAY): first compare Slint's own `SystemTrayIcon` (Slint ≥ 1.18, not tested in M0-3) with `tray-icon`, which hides `NIM_ADD` failures; four icon variants (`.ico`, 16/20/24/32 px); tooltip with counts; left-click toggles the window; menu rebuilt on state events (spec §7.6). | Menu/tooltip logic unit-tested; owner confirms the look and behaviour | H-08 | ☑ |
| M2-04 | **Notifications** (FR-NOT): toasts for the four events through the `windows` crate; the app writes `HKCU\Software\Classes\AppUserModelId\<id>` at start (spike M0-3: a shortcut alone showed no toast); clicking a toast opens the window with the profile selected; **settle clicks from Action Center, which did nothing in M0-3** (COM activator, protocol activation, or the owner agrees to change FR-NOT-04); respects the setting. | Event → toast logic tested; owner confirms toast and click behaviour. **Done locally:** Action Center clicks go through a COM activator named by the AUMID key's `CustomActivator`, which needs no shortcut. H-08 done 2026-11-13. See `docs/PROGRESS.md` | H-08 | ☑ |
| M2-05 | **Settings page** (FR-SET): seven items (FR-SET-08's sound under notifications) plus About (version, GPLv3 notice and source link, WinFsp attribution, third-party licences button: NFR-LIC-02/03); changes apply immediately (log level through a `tracing` reload handle; theme live); Start with Windows writes or removes the HKCU Run value with `--tray`. | Persistence and Run-key tests; each setting takes effect without restart. **Done;** the source link goes to the public GitHub repository (owner confirmed 2026-11-13). See `docs/PROGRESS.md` | – | ☑ |
| M2-06 | **Lifecycle** (FR-APP):<br>• single instance: named mutex plus a registered "show" message to the existing window;<br>• `--tray` start; close to tray; quit confirmation;<br>• crash hook: panic hook writes `crash-*.txt`, then `panic = "abort"`; notice on next start. | Scripted tests (second instance exits, crash file written); owner confirms close-to-tray and quit dialog | H-08 | ☑ |
| M2-07 | **Bulk and start-up mounting**: mount on start (parallel, prompts queued); Mount all and Unmount all; letter-conflict auto-pick with row note and toast (FR-MNT-04). | FR-MNT-04/08/09 acceptance criteria pass | – | ☑ |
| M2-08 | **Performance pass**: measure every NFR-PERF budget on the spec §4.1 environment (the local machine + WSL/Docker server, with netem for WAN); profile with `tracing` spans and Windows Performance Recorder; tune cache TTLs, chunk sizes and thread count; implement write-behind if OD-4 says so (ADR-0002). | `docs/perf/v1.md` shows all budgets met | – | ☑ |
| M2-09 | **Reliability campaign**:<br>• `fsx` 100k operations on SFTP mounts;<br>• full `winfsp-tests` subset;<br>• NEO regressions (spec §10.3);<br>• kill test;<br>• **4 h soak** (72 h until the owner shortened it, 2026-11-13): 5 mounts; a PowerShell driver copies files in a loop while a WSL/Docker script toggles iptables DROP every 20 min and a wake-timer script sleeps and resumes the PC (`scripts/soak/`);<br>• working set logged. | No data mismatch; no stuck state; working-set growth < 10% (NFR-REL-06) | H-09 | ☑ Accepted by the owner, 2026-11-13: the 4 h soak failed on 3 files and +10.8% working set; the cause was fixed and a 20-minute soak with drops and sleeps passed on data. The 4 h soak was not repeated (too costly). [reliability/v1.md](reliability/v1.md) |
| M2-10 | **Installer** (`cargo-wix`, WiX):<br>• per-machine install;<br>• Start-menu shortcut with the AppUserModelID `DriveMount` (toasts rely on the HKCU keys from M2-04, not on this);<br>• uninstall removes those HKCU keys (spec §9) for the installing user;<br>• optional Start with Windows;<br>• WinFsp ≥ 2.1 check, then chain-install of the unmodified WinFsp MSI or a link (OD-5);<br>• uninstall with "Remove my settings";<br>• portable zip;<br>• `LICENSE` and `THIRD-PARTY-LICENSES.html` (generated with `cargo-about`) in both artefacts (NFR-LIC-04). | Install, upgrade and uninstall scripted on the dev machine; owner verifies on a clean Windows 11 Pro machine. **Done locally:** `scripts/package.ps1` builds the MSI, a setup exe (WiX Burn bundle: WinFsp chained, as an MSI cannot chain one) and the zip; `scripts/test-installer.ps1` passes all 33 checks on the dev machine. "Remove my settings" is a question the uninstall step asks (owner's choice). H-11 is still to do. See `docs/PROGRESS.md` | H-11 | ☐ |
| M2-11 | **Signing and release workflow**: GitHub Actions on tag builds, signs (OD-3), builds the MSI and zip, writes `sha256sums.txt` and drafts the release. | A signed test tag produces the artefacts; SmartScreen does not block. **Moved to the v1.0.0 release (M4-07)**; without SignPath settings the workflow builds unsigned, which v0.2.0 uses | H-10 | ☐ (workflow written 2026-11-14 for SignPath; waits on H-10; needed by M4-07) |
| M2-12 | **User guide** `docs/USER_GUIDE.md`: install, add a connection, auth methods, host keys, tray, troubleshooting (one entry per §7.8 error), data locations, licence and WinFsp attribution (NFR-LIC-02). | Reviewed against the UI and the error catalogue | – | ☑ |
| M2-13 | ~~**Release v1.0.0**~~ **Dropped** (owner, 2026-11-16): no release at the end of M2. Its work moves to M3-06 (v0.2.0, unsigned) and M4-07 (v1.0.0, signed). | – | – | – |

---

## 7. M3: SMB backend

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M3-01 | **Spike**:<br>• `WNetAddConnection2W` with `CONNECT_TEMPORARY`, explicit credentials, current-user credentials;<br>• reproduce error 1219;<br>• check behaviour after a server reboot;<br>• test `\\127.0.0.1\share` on the CI runner and Samba in WSL/Docker as test targets. | `docs/spikes/m3-01-smb.md`. **Done 2026-11-14: go.** Spec §5.9 updated: the provider is named in every call, a new error table, a timeout on the health check. The CI runner was not tried; that is left for M3-05 | – | ☑ |
| M3-02 | **`drivemount-smb`**:<br>• `SmbBackend: MountBackend`;<br>• WNet calls run under `spawn_blocking`;<br>• health check via `GetDiskFreeSpaceExW` on network events;<br>• WNet error mapping (spec §5.9);<br>• removes its mappings on quit (FR-SMB-07);<br>• `other_drives()` for FR-SMB-09: `WNetOpenEnumW` connected + remembered, status from `NetUseEnum`, the app's own letters and `\\drivemount\…` left out (spec §5.9, spike M3-01 §11). | FR-SMB-03/04/05/07 acceptance criteria pass; `other_drives()` unit-tested on its merge and filter, and run against `net use` mappings in a local test. **Done locally 2026-11-14:** the backend's part of each passes against Samba (`crates/drivemount-smb/tests/samba.rs`, 8 tests, the outage one included). FR-SMB-04's question and the app's factory for SMB profiles are UI and profile work, left to M3-03 and M3-04. See `docs/PROGRESS.md` | – | ☑ |
| M3-03 | **Profile and config**: `Protocol::Smb(SmbProfile)`, validation (UNC paste, domain\user), config keys from spec §6.1, `show_other_drives` (FR-SET-09) among them (additive; bump `schema_version` only if existing fields change), secrets. | Unit tests for validation and config round-trip. **Done locally 2026-11-14:** the SMB rules and pastes are in spec §7.3, the keys in §6.1; `schema_version` stays 1. Until M3-04 the app shows an SMB profile but cannot mount or edit it. See `docs/PROGRESS.md` | – | ☑ |
| M3-04 | **UI**: protocol selector (SSH \| SMB \| NFS, with NFS hidden until M4); SMB fields; the sub-path note; the E-SMB-1219 text, naming the other connection when found; SMB rows usable without WinFsp (FR-SMB-08);<br>• the factory makes an `SmbBackend` for an SMB profile; FR-SMB-04's question: a row that goes *Unmounting* → *Mounted* after Unmount had files open asks, and *Unmount anyway* sends `force_unmount`;<br>• the E-SMB-SHARE-NOT-FOUND text (both SMB errors show as E-INTERNAL until then);<br>• *External* rows for other network drives, polled every 5 s while the window is shown, and the FR-SET-09 setting (FR-SMB-09, spec §7.1). | FR-SMB-01/02/06/08/09 acceptance criteria pass; owner checks the form and the external rows. **Done 2026-11-14; the owner confirmed H-06 on 2026-11-16 (100% and 150%, both themes, no *Advanced* for SMB accepted):** everything in the row is built and unit- or window-tested (`ui/tests/external.rs`, the SMB tests in `ui/form.rs` and `ui/tests/dialog.rs`). *Test connection* maps the share without a letter. The SMB form has no *Advanced*: Windows reconnects a share itself and has no read-only mapping, so *Reconnect* and *Read-only* are not shown (owner accepted it at H-06). Network events do not list the other drives again; the 5 s poll covers them (owner accepted it, 2026-11-16; spec §5.9). See `docs/PROGRESS.md` | H-06 || ☑ |
| M3-04a | **Taking over an external SMB drive** (FR-SMB-10, owner's request 2026-11-14):<br>• `OtherDrive.smb` and `.remembered`; `release_other_drive` and `wnet::forget_connection` (`CONNECT_UPDATE_PROFILE`);<br>• *Manage with DriveMount…* on external SMB rows opens Add filled from the drive; Save asks, then `UiCommand::TakeOver` removes the drive, saves and mounts; open files ask again. | Unit, window and engine tests; `tests/samba.rs` `a_net_use_drive_is_taken_over_and_forgotten` against Samba. **Done 2026-11-14; the owner confirmed it at H-06 on 2026-11-16**, also on their real drives. See `docs/PROGRESS.md` | H-06 || ☑ |
| M3-05 | **Tests**: Windows CI against a local share; Samba in WSL/Docker; owner runs the real-server matrix (NAS, Windows share). | Matrix recorded. **Done 2026-11-16; the owner declared H-12 done on 2026-11-16 without recording the matrix row by row.** CI job `smb` and `tests/local_share.rs` against a share the job makes (`scripts/smb-test-share.ps1`), which passes on the dev machine but has not run in CI; Samba passes locally; the owner's matrix is `docs/lab/smb-v0.2.md`. See `docs/PROGRESS.md` | H-12 | ☑ |
| M3-06 | **Release v0.2.0 (unsigned pre-release)**: SSH and SMB.<br>• H-11 (installer on a clean Windows 11 Pro machine) first;<br>• workspace version 0.2.0; run the v0.2.0 checklist (§9.3); update the traceability table (*Verified in* 0.2.0);<br>• tag `v0.2.0`; the release workflow runs without SignPath settings, so it builds unsigned and its draft says so; the release is marked as a pre-release, and its notes say SmartScreen will warn. | G4 passed. **Done 2026-11-16:** the owner skipped H-11 for v0.2.0 and approved the release; tag `v0.2.0`, drafted as an unsigned pre-release. See `docs/PROGRESS.md` | H-11 (skipped); approve the release | ☑ |

---

## 8. M4: NFSv3 backend

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M4-01 | **Spike**:<br>• `nfs3_client` against Linux `knfsd` (Docker, privileged);<br>• check that the TCP socket can be bound to a reserved source port (≤ 1023): if the crate cannot take a caller-provided stream, plan our own ONC-RPC client;<br>• MOUNT v3 and portmapper with fixed ports;<br>• measure READ/WRITE throughput. | `docs/spikes/m4-01-nfs.md` with a crate-or-own decision. **Done 2026-11-16: the crate, with conditions** (our own reserved-port connector, a pool of 8 connections, drop a connection after a timeout). The crates are Unlicense, allowed by the owner in ADR-0005. Spec §5.10 updated. See `docs/PROGRESS.md` | – | ☑ |
| M4-02 | **Path → file-handle cache**: WinFsp is path-based and NFS is handle-based, so path lookups resolve through a LOOKUP chain with cached handles. Invalidate on local rename/remove; handle `NFS3ERR_STALE` by re-resolving. | Unit tests against a fake NFS server. **Done 2026-11-16:** `HandleCache` in `crates/drivemount-nfs/src/handles.rs`, 20 tests in `tests/handle_cache.rs` against a fake server. Not wired into an `NfsFs` yet (M4-03). See `docs/PROGRESS.md` | – | ☑ |
| M4-03 | **`NfsFs`** (`RemoteFs`): AUTH_SYS with the profile's UID/GID; READDIRPLUS feeds the attribute cache; READ; WRITE UNSTABLE + COMMIT on Flush/Cleanup; CREATE GUARDED; MKDIR, REMOVE, RMDIR, RENAME, SETATTR, FSSTAT; error mapping. | Contract suite passes against `knfsd`. **Done 2026-11-16:** `NfsFs` and its connection pool in `crates/drivemount-nfs/src/{fs,pool}.rs`; `contract::run_all` passes against knfsd's `insecure` export (`tests/nfsfs.rs`, with 5 NFS-specific tests), 20 unit tests. Connections from any port: the reserved-port dialer and MOUNT are M4-04's. See `docs/PROGRESS.md` | – | ☑ |
| M4-04 | **`NfsConnector`**: portmapper or fixed ports; reserved-port binding from 1023 down; reconnect without reopening handles (FR-NFS-04); `NFS3ERR_ACCES` → E-NFS-ACCESS. | FR-NFS-03/04/05 acceptance criteria pass. **Done 2026-11-16:** `NfsConnector` in `crates/drivemount-nfs/src/connector.rs`; FR-NFS-03/04/05 pass against knfsd (`tests/connector.rs`, 6 tests, the restart test stopping knfsd for 10 s). `SessionFs` keeps handles when a reconnect gives back the same file system; `NfsFs` keeps uncommitted writes and sends them again after a server restart. Not wired into the app's backend factory yet (M4-05). See `docs/PROGRESS.md` | – | ☑ |
| M4-05 | **Profile, config and UI**: NFS form (server, export, UID/GID, ports, reserved port), the AUTH_SYS note (spec §8), show NFS in the protocol selector. | FR-NFS-01 acceptance criterion passes; owner checks the form. **Done locally 2026-11-17:** `Protocol::Nfs(NfsProfile)`, its rules and `server:/export` paste (spec §7.3), the `nfs` record (§6.1), the factory makes a WinFsp drive over `NfsConnector` (`DM-NFS`); the form, connection page and row tag. FR-NFS-01 passes through the manager and the real factory against knfsd with the portmapper stopped (`apps/drivemount/tests/nfs_drive.rs`, 3 tests). The owner confirmed the form at H-06 on 2026-11-17, after the AUTH_SYS note was made one line. See `docs/PROGRESS.md` | H-06 | ☑ |
| M4-06 | **Tests**: Linux CI with an NFS container; `fsx` on an NFS mount; owner runs the real-server matrix (Synology/TrueNAS/knfsd) on **Windows 10 Home**. | Matrix recorded. **Automated part done 2026-11-17:** CI job `nfs` (`ubuntu-latest`, knfsd on the runner's kernel) runs `drivemount-nfs`'s suites, which pass in a Linux container run the same way, but has not run on GitHub; `fsx_over_knfsd_loses_nothing` (`apps/drivemount/tests/nfs_drive.rs`) passes 100,000 operations on Windows 10 Home. **H-13 done 2026-11-18:** the owner's matrix passed on knfsd (Ubuntu 26.04, `nfs-kernel-server`); Synology and TrueNAS not tested (`docs/lab/nfs-v1.0.md` §2). See `docs/PROGRESS.md` | H-13 | ☑ |
| M4-07 | **Release v1.0.0 (first signed release)**: SSH, SMB and NFS.<br>• M2-11 done first: H-10 (SignPath set up), a test-signing run by hand, then a signed test tag;<br>• workspace version 1.0.0; run the full v1.0.0 checklist (§9.4); update the traceability table;<br>• tag `v1.0.0`; the workflow signs through SignPath's `release-signing` policy. | G5 passed | H-10; approve the release | ☐ |

---

## 8a. M5 and M6: RAM disks

M5 and M6 add RAM disks: drives whose contents live in DriveMount's memory, mounted through WinFsp like SFTP and NFS. Each RAM disk has one of three **persistence modes**, chosen when it is created:

| Mode | Name in the UI | What is saved | Lost on a crash or power cut | Milestone |
|---|---|---|---|---|
| 1 | **None** | Nothing | Everything | M5 (0.4.0) |
| 2 | **Save on unmount** (+ optionally every N minutes) | A full image, at unmount, quit, sign-out and on the timer | Everything since the last save | M5 (0.4.0) |
| 3b | **Continuous** | Every change, written in the background within a set delay (default 1 s) | At most the last delay's worth | M6 (a later 0.4.x) |

The work starts now, before v1.0.0 (OD-6), so RAM disks ship in the unsigned 0.4.x releases and become part of v1.0.0's scope. M4-07 (v1.0.0) is unchanged apart from that, and still waits on H-10.

This section was RAMDISK_PLAN.md until the owner approved M5-02 (H-14, 2026-12-12). Tasks follow the definition of done (§11) and the session protocol (§1.3). The design is in spec §3.11, §5.11 and §6.5 and in [ADR-0006](adr/0006-ram-disk-persistence.md).

### 8a.1 What already existed at the start of M5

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

### 8a.2 Owner's decisions (2026-12-11; OD-7 and OD-10 again 2026-12-12)

| ID | Question | Decided | Applies in |
|---|---|---|---|
| OD-6 | When does this work start? | **Now, before v1.0.0.** M5 ships as 0.4.0 and M6 in a later 0.4.x, both unsigned pre-releases like 0.2.0 and 0.3.0. RAM disks join v1.0.0's scope | M5-02, M5-10, M6-09 |
| OD-7 | How do RAM disks show in Explorer? | **As a local disk by default**, with no network prefix, **and *Show as network drive* under *Advanced***, per disk. Decided again on 2026-12-12 after M5-01: a local disk mounts unelevated, but without a volume GUID, so programs that canonicalise paths fail or warn on it (Rust's `canonicalize`, strict `realpath`), and creating small files is about 3× slower (likely Defender). The user guide says so and when to switch | M5-02, M5-04, M5-05, M5-06, M5-10 |
| OD-8 | Where do images and logs go? | **Chosen per disk**, with the default `%LOCALAPPDATA%\DriveMount\ramdisks\<id>\` | M5-04, M5-06 |
| OD-9 | What happens at sign-out or shutdown when a mode 2 save will not fit in the time? | **(a):** save anyway and hold shutdown up with "Saving RAM disk R:". If the user forces it, the previous image stays. FR-APP-05's 5 s limit applies only to drives with no save to make. **Creating a RAM disk shows a warning about what each mode can lose** | M5-02, M5-06, M5-08 |
| OD-10 | How big can a RAM disk be, and should its memory be kept out of the page file? | **A warning above 50% of physical RAM and a hard limit at 80%. No page locking** (confirmed 2026-12-12): in M5-01 an idle 16 GiB stayed resident under heavy pressure, and locked memory would make everything else page harder. The user guide says Windows may page a RAM disk out when memory runs short | M5-03, M5-04, M5-10 |
| OD-11 | Continuous mode defaults | **1 s** delay and **256 MiB** of unsaved data, both under *Advanced* | M6-01, M6-07 |
| OD-12 | A saved image fails its checksum when the drive mounts | **(a):** refuse to mount with E-RAM-IMAGE and keep the file. The error offers *Mount empty*, which renames the file `.bad` and mounts an empty disk | M5-07 |

### 8a.3 M5: RAM disk, modes 1 and 2 → 0.4.0

**Sequence**

```
M5-01 spike ─▶ M5-02 spec + ADR ─▶ M5-03 RamFs ─┬─▶ M5-05 backend ─▶ M5-06 UI ─┐
                 (H-14)              M5-04 profile ┘                            ├─▶ M5-09 tests ─▶ M5-10 release
                                   M5-03 ─▶ M5-07 image ─▶ M5-08 save triggers ─┘      (H-15)      (H-16)
```

M5-03 and M5-04 touch different crates and can run in parallel. So can M5-07 and M5-05/06, once M5-03 is done.

**Tasks**

| ID | Task | Done when | You | ☐ |
|---|---|---|---|---|
| M5-01 | **Spike**, in `spikes/m5-01-ram/`:<br>• **Local disk** (OD-7 decided it): a WinFsp disk volume without a prefix, from an unelevated process. Check that it mounts and unmounts on a letter, how Explorer shows it, whether there is a Recycle Bin, whether `TEMP=R:\tmp` works for a build and an installer, and that a kill removes the letter as for the network drives (NFR-REL-04);<br>• **Speed:** `MemFs` behind WinFsp with 8 threads, one lock against per-file locks: sequential 1 MiB and random 4 KiB reads and writes, and creating and deleting 100,000 small files;<br>• **Paging:** whether a large RAM disk gets paged out under memory pressure, and whether `SetProcessWorkingSetSize` + `VirtualLock` work unelevated (OD-10). This part fills most of the PC's memory for a few minutes, so it runs only when the owner says the PC is free;<br>• **Saving:** time to write and read back a 1, 4 and 8 GiB image on the owner's disk, with `FlushFileBuffers` and an atomic `MoveFileExW` replace. | `docs/spikes/m5-01-ram.md` with the numbers and a go / no-go for each item; the paging choice of OD-10 made from them. If a local disk needs admin rights, OD-7 goes back to the owner. **Done 2026-12-12** ([report](spikes/m5-01-ram.md)): a local disk mounts unelevated, but canonical paths fail on it (no volume GUID without the mount manager, which needs admin) and small files are ~3× slower, so OD-7 goes back to the owner; one lock is enough; the stack needs changes (no `CachedFs`, kernel cache on); `VirtualLock` works unelevated; saves timed; under heavy memory pressure an unlocked 16 GiB stayed resident, so the report recommends no locking for OD-10. The owner decided OD-7 again (local disk by default, *Show as network drive* under *Advanced*) and confirmed OD-10 the same day | Read the report; decide OD-7 again; confirm OD-10 | ☑ |
| M5-02 | **Specification and ADR:**<br>• §1.2: add RAM disks to the scope (it lists what may not be added without changing the document) and to v1.0.0's, with 0.4.x as the releases that bring them (OD-6);<br>• new §3.11 **FR-RAM** (size, modes, the loss warning, save triggers, image errors), with acceptance criteria;<br>• new §5.11 architecture, §6.1 `protocol = "ram"` record, §7.2 form, §7.3 rules, §7.8 new error texts (E-RAM-FULL, E-RAM-IMAGE, E-RAM-SAVE);<br>• FR-APP-04/05 changed per OD-9: a mode 2 save may hold shutdown up, and the 5 s limit applies to the other drives;<br>• from M5-01: §5.8's `FileInfoTimeout` is `INFINITE` for RAM disks (WinFsp's kernel cache; safe because only the drive changes them); a RAM disk's image folder may not be on a drive DriveMount serves; the local disk's limits (no volume GUID, no Recycle Bin) and *Show as network drive* (OD-7);<br>• `docs/adr/0006-ram-disk-persistence.md`: the three modes, the image format, and why continuous mode adds a log rather than rewriting the image. | The owner approves the spec changes and ADR-0006. **Done 2026-12-12**, approved by the owner (H-14): [SPECIFICATION.md](SPECIFICATION.md) Draft 3 (§1.2, §3.11, FR-APP-04/05, §5.11, §6.5, §7.2–7.4.4, §7.8 and the sections they touch) and [ADR-0006](adr/0006-ram-disk-persistence.md) | **H-14:** review and approve (~30 min) | ☑ |
| M5-03 | **`RamFs`** in a new portable crate `drivemount-ram`, grown from `MemFs`. `MemFs` stays for tests:<br>• **Size limit:** writes past it fail with `NoSpace`. File data and directory entries both count, and `statfs` reports the real numbers;<br>• **Small files** take only the bytes they use: a file's last page is cut to fit. 100,000 1-KiB files use well under 1 GiB;<br>• **Pages are `Arc<[u8]>`**, changed with copy-on-write. A snapshot copies pointers, not data (needed by M5-07 and M6);<br>• **A change counter**, so a save can tell whether anything changed since the last one;<br>• **one lock** (M5-01: per-file locks were no faster); pages on the Rust heap, not locked (OD-10); no `max_write` limit;<br>• **case-insensitive name lookup in `RamFs` itself**, with an index per directory, so the drive needs no `CachedFs` (M5-01: its name indexes stop at 20,000 names in all, and past that every create lists the folder). | `contract::run_all` passes; tests for the limit (just under, exactly at and over), memory use for small files, and a snapshot taken during concurrent writes staying consistent; the M5-01 speed numbers hold or improve. **Done 2026-12-12** on branch `feat/m5-03-ramfs`: every test above passes, 100,000 1 KiB files take 132 MiB, and through a drive (`spikes/m5-01-ram`, `--lock ram`) every M5-01 row holds within run-to-run noise, with the kernel cache off and on | – | ☑ |
| M5-04 | **Profile and configuration:**<br>• `Protocol::Ram(RamProfile { size_mib, persistence, image_dir, network_drive })`, `network_drive` false by default (OD-7), with `Persistence::None`, `Persistence::Snapshot { every_mins: Option<u32> }` and `Persistence::Continuous { delay_ms }`. Continuous is refused by validation until M6;<br>• rules: size from 16 MiB to 80% of physical RAM, a warning above 50%, timer 5–1440 minutes, image folder writable and not on a drive DriveMount serves (M5-01: a process writing to its own drive cannot be killed). `image_dir` empty means the default `%LOCALAPPDATA%\DriveMount\ramdisks\<id>\` (OD-8);<br>• the `ram` record in the config file is additive, so `schema_version` stays 1;<br>• `manager/change.rs`: changing the size or the mode applies at the next mount, and shrinking below what is used is refused. | Unit tests for every rule and a config round-trip; an older DriveMount reading a file with a `ram` profile keeps the profile and ignores it (as M3-03 did for SMB). **Done 2026-12-13** on branch `feat/m5-04-ram-profile`: every rule has unit tests, the `ram` record round-trips (spec example, defaults, proptest), and v0.3.0 was checked against a file with a RAM profile: it lists it as unreadable and writes it back with every value. Reading what a real image holds (for the shrink rule) comes with M5-07 | – | ☑ |
| M5-05 | **Backend and engine:**<br>• `RamConnector` gives back the same `Arc<RamFs>` on every connect. It has no health watch, `probe` always answers, and *Reconnect* does not apply;<br>• the factory's `Protocol::Ram` branch, file system name `DM-RAM`, mounted as a local disk, or with the `\drivemount\<slug>` prefix when *Show as network drive* is on (OD-7). `VolumeConfig` gets that choice and the `FileInfoTimeout`;<br>• **the drive skips `CachedFs` and read-ahead**: the adapter asks the file system to resolve a Windows name (a new `RemoteFs` method whose default lists the directory, as today, and which `RamFs` answers from its index); **WinFsp's kernel cache on** (`FileInfoTimeout` = `INFINITE`), so random I/O is close to NTFS (M5-01: 6× faster);<br>• **loss warnings:** unmounting a mode 1 drive, *Unmount all*, Quit and deleting the profile say "The contents of R: will be lost" when the disk holds data, and these prompts name the RAM drives;<br>• the memory goes back to Windows at unmount. | Engine tests for each prompt; `apps/drivemount/tests/ram_drive.rs` mounts through the manager and the real factory and runs `fsx` 10,000 operations, in both modes; 100,000 1 KiB files created in one folder through the drive, at a steady rate; the process's memory falls back within 1 s of an unmount. **Done 2026-12-14** on branch `feat/m5-05-ram-backend`: engine and window tests for each prompt; `ram_drive.rs` runs fsx 10,000 operations as a local disk (6.7 s) and as a network drive (4.9 s), 100,000 1 KiB files at 508–551/s in every tenth, and private memory back from 1,036 to 9 MiB as the unmount returns. The drive also sets `FlushAndPurgeOnCleanup`, without which the 100,000-file test left Windows unstable (spec §5.11) | – | ☑ |
| M5-06 | **UI:**<br>• *RAM disk* in the protocol selector;<br>• fields: *Name*, *Size* (MiB or GiB), *Persistence* (None, Save on unmount, Save on unmount and every N minutes), *Image folder* (default shown, *Browse* to change it, per OD-8), *Drive*, *Mount on start*; under *Advanced*, *Show as network drive*, with a one-line note on why (programs that need real paths). No host, login, *Test connection*, *Reconnect* or *Read-only*;<br>• an image folder on one of DriveMount's own drives is refused;<br>• **a data-loss warning under *Persistence*** that changes with the mode (OD-9). *None:* "Everything on this drive is lost when it is unmounted, when DriveMount quits and when Windows restarts." *Save on unmount:* "Changes since the last save are lost if DriveMount or Windows stops without unmounting: a crash, a power cut or a forced shutdown." Saving a new mode 1 disk, or a mode 2 disk without the timer, needs the warning acknowledged once;<br>• row tag "RAM · 4 GB"; connection page card with *Size*, *Used*, *Persistence* and *Last saved*, plus a *Save now* button in mode 2;<br>• the warning under *Size* above 50% of RAM. | Window tests for the form, row, page and each mode's warning; screenshots at 100% and 150% in both themes | **H-06:** look at the form, row and page (~20 min) | ☑ |
| M5-07 | **Image format and snapshot (mode 2):**<br>• one file per disk, `<image_dir>\<id>.dmram`: a header (magic, version, size, generation, time), the tree with attributes, then file data, then a CRC32C trailer. Pages that are all zeros are left out;<br>• **saving:** take a copy-on-write snapshot under the lock in under 1 ms, write it outside the lock to `<id>.dmram.tmp` on a blocking thread, `FlushFileBuffers`, then `MoveFileExW(REPLACE_EXISTING \| WRITE_THROUGH)`. The previous image stays until the new one is complete;<br>• **loading at mount:** read in the background and check the CRC. A bad image refuses the mount with E-RAM-IMAGE and keeps the file; the error's *Mount empty* renames it `<id>.dmram.bad` and mounts an empty disk (OD-12). The drive appears when loading is done, and the row says *Loading… 40%* meanwhile;<br>• saving fails cleanly when the disk is full: the old image stays and E-RAM-SAVE says so. | Round-trip tests (empty disk, deep tree, sparse and 8 GiB files, odd names); a test that kills the process mid-save and still loads the previous image; tests for a corrupt and a truncated image; save and load times for 1, 4 and 8 GiB recorded. **Done 2026-12-19**, merged into `main`: every test above passes; a snapshot of 100,000 entries holds the lock for 8 µs; save 0.8 / 2.8 / 5.0 s and load 0.5 / 1.7 / 4.4 s for 1 / 4 / 8 GiB on NVMe (load from Windows' cache). E-RAM-SAVE's text is M5-08's, with the triggers | – | ☑ |
| M5-08 | **When mode 2 saves:**<br>• at unmount, *Unmount all*, Quit and the sign-out or shutdown of FR-APP-05. At session end a save is not cut off at 4 s: shutdown is held up with "Saving RAM disk R:" until it is done (OD-9). The other drives still unmount within the 4 s;<br>• every N minutes when the timer is on, and only if something changed (the M5-03 counter);<br>• *Save now*;<br>• a failed save is a toast plus an error on the row. An unmount whose save failed asks "Unmount anyway and lose the changes since hh:mm?";<br>• a periodic save never blocks file operations for longer than the snapshot takes. | Engine tests for each trigger, including "nothing changed, nothing written"; a test that writes during a periodic save and loses nothing; the session-end path tested as M2's tests do it. **Done 2026-12-20**, on `main`: each trigger is tested at the saver (`drivemount-ram`), the manager and the engine; a write during a save is not held up (under 100 ms) and is in the next save; the session end waits for a save and gives the other drives their 4 s, and Windows reads back the reason set. Two WinFsp tests (ignored) save at unmount, *Save now* and at the session's end. H-15 is still to do | – | ☑ |
| M5-09 | **Tests and speed:**<br>• `fsx` 100,000 operations on a RAM drive, then on a mode 2 drive with an unmount and mount every 10,000;<br>• `winfsp-tests` with the RAM file system and its exclusions listed;<br>• `docs/perf/ram-v1.md`: the RAM drive against an NVMe folder for sequential, random 4 KiB, and creating 100,000 small files;<br>• CI runs everything portable on Linux and the drive tests on Windows. | All pass; the perf report is committed | **H-15:** with a 2 GiB mode 2 disk holding files, sign out and in, then restart Windows, and check the files are back; repeat with the timer on and a forced shutdown (~30 min) | ☑ |
| M5-10 | **Docs and release 0.4.0 (unsigned pre-release):** a USER_GUIDE section (the modes, what each loses, sizing, where images go, that Windows may page a RAM disk out when memory runs short (OD-10), and the local disk's limits with when to choose *Show as network drive* (OD-7)), the README's list of drive types, TRACEABILITY rows for FR-RAM, version 0.4.0, the 0.4.0 checklist (§9.5), tag `v0.4.0`. | G6 passed | **H-16:** approve the release | ☐ |

**Gate G6 (0.4.0):** M5 tasks done, H-14 to H-16 passed, the §9.5 checklist passes on the 0.4.0 build, including an upgrade from 0.3.0 that keeps the existing profiles.

### 8a.4 M6: continuous persistence (mode 3b) → 0.4.x

**How it works** (detail goes in ADR-0006 at M6-01)

- **A change log beside the image:** `<id>.dmram` is the last checkpoint, and `<id>.dmlog` holds every change since, as records with a sequence number and a CRC32C each.
- **Group commit:** a background task wakes every *delay* (1 s by default, OD-11), or sooner when unsaved data passes half the limit. It takes the pages changed since the last commit as they are now, writes them with the metadata changes (create, rename, remove, size, attributes) and a commit record, then calls `FlushFileBuffers`.
  - A page rewritten 1,000 times in a second is written once.
  - A file created and deleted within the delay never reaches the disk.
- **Backpressure:** when unsaved data reaches the limit (256 MiB), writes wait until a commit frees room. Short bursts run at RAM speed, and long ones at the disk's speed.
- **Flushes from programs:** `FlushFileBuffers` on a file waits for a commit that includes that file's data. A volume flush waits for a full commit. Databases and Git rely on this.
- **Checkpoint:** when the log grows past twice the live data (or 1 GiB), a new image is written as in M5-07, and the log restarts. The old log is deleted only once the new image is safely on disk.
- **Recovery at mount:** load the image, then replay the log up to the last complete commit. A torn or corrupt tail is dropped, and the row says "Recovered up to 14:02:11".
- **Shutdown is quick:** only the last delay's worth of changes is left to save, which fits FR-APP-05's 5 s unlike mode 2.

**Tasks**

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
| M6-09 | **Docs and release 0.4.x (unsigned pre-release):** USER_GUIDE (continuous mode, what it costs the SSD, when to choose it), TRACEABILITY, the next 0.4.x version, the §9.5 checklist. | G7 passed | **H-19:** approve the release | ☐ |

**Gate G7 (0.4.x):** M6 tasks done, H-17 to H-19 passed (H-18 optional).

---

## 9. Testing and CI

### 9.1 CI pipeline (GitHub Actions)

| Job | Runner | When | Content |
|---|---|---|---|
| `lint` | windows-latest + ubuntu-latest | every push | `cargo fmt --check`, `clippy --all-targets -D warnings`, `cargo deny check`, `cargo audit` |
| `test-portable` | ubuntu-latest | every push | Unit tests for `drivemount-vfs`, `drivemount-sftp`, `drivemount-core` (and `drivemount-nfs` in M4, `drivemount-ram` in M5); `docker compose up` (OpenSSH ×2, ProFTPD `mod_sftp`; NFS from M4) → integration and contract suites. In `ci.yml` these are `test`, `integration` (SFTP) and `nfs` (knfsd on the runner's kernel, M4-06) |
| `test-windows` | windows-latest | every push | Install WinFsp (silent MSI); all unit tests; mount tests with `MemFs` and an in-process `russh` SFTP server; `fsx` 10k operations; the `winfsp-tests` subset; Slint UI logic tests |
| `nightly` | windows-latest | nightly | `fsx` 100k operations; longer contract runs |
| `perf` | local machine | on demand / before release | NFR-PERF measurements → `docs/perf/` |
| `release` | windows-latest | tag `v*` | Build, sign (from v1.0.0; v0.2.0 is unsigned), MSI, zip, checksums, licence notices |

### 9.2 M1 exit checklist

**Automated (AI):**
- [ ] Each SSH auth method mounts and unmounts (through `examples/mount_one.rs` and integration tests).
- [ ] Unknown host key → prompt path taken; Trust and save → `ssh.exe -o BatchMode=yes` accepts the host; changed key → refused.
- [ ] Jump-host profile mounts.
- [ ] Copy 1 GB in and out and 10,000 small files through Win32 calls; hashes match (NFR-REL-01).
- [ ] New file visible in the next listing (NFR-REL-02).
- [ ] Kill `drivemount.exe` → no drive left (NFR-REL-04).
- [ ] Read-only profile rejects writes (FR-MNT-07).
- [ ] `fsx` 10k and the `winfsp-tests` subset pass in CI.

**Manual (owner, H-07):**
- [ ] Add a profile in the UI, mount it, open it in Explorer, unmount it.
- [ ] Explorer: drag and drop, rename, delete, Notepad save, Office save.
- [ ] Host-key prompt and changed-key dialog look right.
- [ ] The drive shows under *Network locations* with the profile name.

### 9.3 v0.2.0 release checklist (end of M3, unsigned)

- [x] All FR-PROF, FR-SSH, FR-MNT, FR-REC, FR-TRAY, FR-NOT, FR-APP, FR-SET and FR-SMB acceptance criteria verified and ticked in `docs/TRACEABILITY.md` (*Verified in* 0.2.0, 2026-11-16; FR-SMB rests on H-12 declared without a recorded matrix).
- [x] All NFR-PERF budgets met (`docs/perf/v1.md`, measured 2026-11-10/11, before M3).
- [x] Soak (NFR-REL-06): accepted by the owner, 2026-11-13 (see §9.4).
- [ ] MSI and setup exe install, upgrade and uninstall cleanly on a clean Windows 11 Pro machine (H-11). Skipped before the v0.2.0 release (owner, 2026-11-16); **done afterwards, 2026-11-18**, on 0.2.0 on Windows 11 Pro, no issues. Not repeated for the v1.0.0 build, which also has to upgrade from 0.2.0 (§9.4); `scripts/test-installer.ps1` passed on the dev machine (Windows 10 Home) at M2-10, not run again at 0.2.0. Not signed: SmartScreen's warning is expected and the release notes say so.
- [x] Licence obligations met (NFR-LIC-01 to NFR-LIC-06), as in §9.4; the release notes link to the tag's source (NFR-LIC-06).
- [x] User guide complete, and says the 0.x builds are unsigned.
- [x] GitHub release marked as a pre-release (the workflow drafts a 0.x tag with `--prerelease`).

### 9.4 v1.0.0 release checklist (signed, after G6 and G7)

- [ ] All FR-PROF, FR-SSH, FR-MNT, FR-REC, FR-TRAY, FR-NOT, FR-APP, FR-SET, FR-SMB, FR-NFS and FR-RAM acceptance criteria verified and ticked in `docs/TRACEABILITY.md`.
- [ ] All NFR-PERF budgets met (`docs/perf/v1.md`).
- [x] Soak (NFR-REL-06): accepted by the owner, 2026-11-13, on the fix and a 20-minute run with drops and sleeps; the 4 h run failed before the fix and was not repeated ([reliability/v1.md](reliability/v1.md)).
- [ ] Manual matrix (spec §10.4: SSH, SMB and NFS rows) passed on Windows 10 Home 22H2 and Windows 11 Pro.
- [ ] MSI installs, upgrades (also from 0.2.0) and uninstalls cleanly; binaries signed (M2-11, H-10); SmartScreen does not block.
- [ ] Licence obligations met (NFR-LIC-01 to NFR-LIC-06): `cargo deny` clean, About shows the GPLv3 notice and WinFsp attribution, licence files shipped, release tag public with source link.
- [ ] User guide complete.

### 9.5 0.4.0 and 0.4.x release checklist (end of M5 and M6, unsigned)

The §9.3 checklist, with these changes:
- [ ] FR-RAM acceptance criteria verified and ticked in `docs/TRACEABILITY.md` (*Verified in* 0.4.0; the continuous-mode ones in 0.4.x), as well as the earlier groups.
- [ ] `docs/perf/ram-v1.md` committed (M5-09); for 0.4.x, `docs/perf/ram-continuous.md` (M6-08).
- [ ] H-15 passed (sign-out, restart and a forced shutdown with a mode 2 disk); for 0.4.x, the crash harness's 200 rounds (M6-08).
- [ ] The MSI and setup exe upgrade 0.3.0 (0.4.0 for 0.4.x) and keep every existing profile.
- [ ] User guide: the RAM disk section (M5-10, M6-09).
- [ ] GitHub release marked as a pre-release; the notes say it is unsigned.

---

## 10. Requirement → task traceability

| Requirement group | Tasks |
|---|---|
| FR-PROF | M1-13, M1-14, M1-15, M1-17 |
| FR-SSH-01…07 (auth) | M1-08b, M1-17 |
| FR-SSH-08…10 (host keys) | M1-07, M1-08a, M1-17 |
| FR-SSH-11 (jump host) | M1-09 |
| FR-SSH-12 (keep-alive) | M1-08a, M2-01 |
| FR-SSH-13…15 (paths, extensions, servers) | M1-08a, M1-10 |
| FR-MNT | M1-11, M1-12a–c, M1-15, M2-07 |
| FR-REC | M2-01, M2-02 |
| FR-TRAY | M0-3, M2-03 |
| FR-NOT | M0-3, M2-04 |
| FR-APP | M1-11, M2-02, M2-06 |
| FR-SET | M2-05 |
| FR-SMB | M3-01 … M3-05 |
| FR-NFS | M4-01 … M4-06 |
| FR-RAM | M5-01 … M5-10, M6-01 … M6-09 (§8a) |
| NFR-PERF | M0-2, M0-3, M1-06, M1-10, M2-08 |
| NFR-REL | M1-05, M1-12a–c, M2-01, M2-09 |
| NFR-SEC | M1-02 (`Secret`), M1-07, M1-11, M2-11, CI `deny`/`audit` |
| NFR-UX | M1-16, M1-17 |
| NFR-MAINT | M1-01, CI |
| NFR-LIC | M1-01, M2-05, M2-10, M2-11, M2-12, CI `deny` |

`docs/TRACEABILITY.md` (created in M1-01) has one row per requirement, with columns for task, test and verified-in-version.

---

## 11. Engineering conventions

- **Errors:** `thiserror` enums in library crates; `anyhow` only in `apps/drivemount`. User-facing errors map to the §7.8 codes in one place.
- **Panics:** no `unwrap`/`expect` in library code (clippy-enforced). Panics are bugs; the crash hook records them.
- **`unsafe`:** only in `drivemount-win` and `drivemount-winfsp`, each block with a `// SAFETY:` comment. Everything else is `#![forbid(unsafe_code)]`.
- **Async:** Tokio everywhere. Blocking Win32 calls (WNet, Credential Manager) run under `spawn_blocking`. Nothing blocks the UI thread (NFR-PERF-10).
- **Secrets:** only inside `Secret<T>`. Never formatted or logged; zeroed on drop. A grep check in CI rejects `format!` of `Secret` contents.
- **Logging:** `tracing` with one span per profile (`profile_id`, `name`). Info for state transitions, Debug for operations, Trace for protocol detail. The logs are also the AI's main way to verify behaviour after a manual step.
- **Tests:** each task lands with its tests. Backends must pass the shared contract suite. Prefer scripted checks over manual ones whenever possible.
- **Decisions:** architecture decisions go in `docs/adr/NNNN-title.md` (ADR-0002 write mode; ADR-0001 async traits, ADR-0003 licence, ADR-0004 `rsa` advisory, ADR-0005 Unlicense and ADR-0006 RAM disk persistence are accepted).
- **Version control:** one task per branch; Conventional Commits (`feat:`, `fix:`, `test:`…); `main` always green; the owner approves merges and pushes.
- **Versioning:** `0.x` during M1–M3: `0.1.0` (local tag, M1), `0.2.0` at G4, the first published build, unsigned. `0.3.0` at the end of M4, unsigned. `0.4.0` at G6 and `0.4.x` at G7, unsigned (OD-6). `1.0.0` at G5, the first signed release. Changed by the owner on 2026-11-16 (was: `1.0.0` after M2, `1.1.0` after M3, `1.2.0` after M4) and on 2026-12-11 (OD-6).

### Definition of done (every task)

1. The code builds on Windows (and on Linux for portable crates), with no clippy warnings.
2. Tests for the task are written and pass locally and in CI.
3. The linked requirements' acceptance criteria are verified (by script, or by the owner at the listed checkpoint) and recorded in `docs/TRACEABILITY.md`.
4. The spec is updated if behaviour or design differs from it.
5. The status box is ticked and `docs/PROGRESS.md` has the hand-over notes for the next session.

---

## 12. Risks during implementation

| Risk | Early warning | Response |
|---|---|---|
| `russh-sftp` lacks a usable low-level API or is too slow | M0-2 | Own SFTP v3 client on a `russh` channel (one extra work package). The `RemoteFs` boundary keeps the rest unchanged. |
| `winfsp` crate build or soundness problems | M0-1, M1-12a | Use the `system` feature with Developer files; report upstream. Last resort: switch to Dokany behind the same `MountBackend`. |
| Problems the AI cannot observe (visual glitches, Explorer quirks) | H-04, H-06, H-07 | Owner reports with a screenshot or exact steps; the AI turns each report into a scripted regression test where possible. |
| Context lost between AI sessions | Any session | Status boxes, `docs/PROGRESS.md`, `docs/TRACEABILITY.md` and ADRs carry the state; each session starts by reading them (§1.3). |
| Explorer too chatty over WAN | M2-08 | Tune TTLs; extend the noise list; consider longer `FileInfoTimeout` for directories only. |
| Toasts clicked in Action Center do nothing (M0-3); a fix may need a shortcut the portable zip lacks | M2-04 | M2-04: a COM activator registered in HKCU, no shortcut needed; reaching it from a real click is H-08. Worst case, the error is still in the row and tray tooltip, and FR-NOT-04 is narrowed with the owner's agreement. |
| Soak test needs sleep/resume automation on Windows 10 Home | M2-09 | `rundll32 powrprof.dll,SetSuspendState` with a wake timer, or run the soak on a second machine. |
| NFS crate cannot bind reserved ports | M4-01 | Own ONC-RPC/NFSv3 client (the protocol is well documented, RFC 1813). |
| Windows pages the RAM disk's memory out to the page file under pressure, so it is no faster than a disk and wears the SSD anyway | M5-01: did not happen at 0.6 GiB available for 2 minutes | No locking (OD-10); document it, with the 50% warning and 80% limit |
| A local-disk volume (OD-7) needs admin rights, or behaves differently from the network drives (Explorer refresh, removal after a kill) | M5-01: no admin rights needed, a kill removes the letter; canonical paths fail and small files are slower | *Show as network drive* under *Advanced* (OD-7); the user guide names the limits |
| A large mode 2 save does not fit in the shutdown time, and the user forces shutdown | M5-01 timings | The previous image stays (OD-9); the setup warning, the periodic timer, and pointing users with big disks to continuous mode |
| Defender scans every image and log write, which costs CPU and slows saving | M5-09: about 1 CPU-second over 13 GiB of images, saves no slower; small files on a local-disk RAM drive at half a network drive's rate (`docs/perf/ram-v1.md` §3). M6-08 | Measure it; the user guide explains how to exclude the image folder (DriveMount cannot, without admin rights) |
| The single lock limits speed with 8 dispatcher threads | M5-01: no difference from per-file locks. M5-03: 8 threads writing 1 MiB blocks were 20% slower until pages were copied before the lock | One lock in M5-03, a reader-writer lock, with big writes copied outside it |
| Many small files use far more memory than their size | M5-03 tests | Pages cut to fit (M5-03); the size limit counts real memory |
| A bug in recovery loses data that users believed was saved | M6-05, M6-08 | The fuzz test and crash harness, the CRC on every record, and keeping the previous image until the new one is safe |

---

## Appendix A: Initial dependency set

Versions are pinned in M1-01 to the latest stable releases at that time. Any change later goes through `cargo deny`.

| Area | Crates |
|---|---|
| Async and utilities | `tokio` (rt-multi-thread, net, time, sync, macros), `tokio-util` (CancellationToken), `bytes`, `arc-swap`, `futures` |
| SSH / SFTP | `russh`, `russh-sftp` (key parsing through russh's key module) |
| WinFsp | `winfsp` (+ `winfsp-sys`), GPL-3.0, allowed by ADR-0003 |
| Windows API | `windows` (Win32: Credentials, NetworkManagement::WNet, Storage::FileSystem, UI::Shell, System::Power, NetworkManagement::IpHelper, Threading) |
| UI | `slint` (+ `slint-build`; testing back-end for UI logic tests), `tray-icon` |
| Toasts | `windows` (`UI::Notifications`), decided in M0-3 |
| Config and data | `serde`, `toml`, `uuid` (v4, serde), `tempfile` |
| Crypto helpers | `sha2`, `hmac` + `sha1` (hashed known_hosts), `base64`, `zeroize` |
| Logging | `tracing`, `tracing-subscriber` (fmt, with `reload` at M2-05), `tracing-appender` |
| Errors | `thiserror`, `anyhow` (app only), `async-trait` (ADR-0001) |
| Dev and test | `proptest`, `criterion`, `tokio` test-util, `russh` server side (in-process SFTP test server), `sha2` for integrity checks |
| Tooling | `cargo-deny`, `cargo-audit`, `cargo-about`, `cargo-wix`; `winresource` (build only: the exe's version resource, H-10) |
