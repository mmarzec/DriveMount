// SPDX-License-Identifier: GPL-3.0-or-later

//! Memory, paging and file replacement through the Windows API.

use std::ffi::c_void;
use std::io::BufRead;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use windows::Win32::Foundation::{CloseHandle, HANDLE};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::Win32::System::Memory::{
    MEM_COMMIT, MEM_RELEASE, MEM_RESERVE, PAGE_READWRITE, VirtualAlloc, VirtualFree, VirtualLock,
    VirtualUnlock,
};
use windows::Win32::System::ProcessStatus::{
    K32GetProcessMemoryInfo, K32QueryWorkingSetEx, PROCESS_MEMORY_COUNTERS,
    PROCESS_MEMORY_COUNTERS_EX, PSAPI_WORKING_SET_EX_INFORMATION,
};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessWorkingSetSize, OpenProcessToken, SetProcessWorkingSetSize,
};
use windows::core::PCWSTR;

pub const FILE_FLAG_NO_BUFFERING: u32 = 0x2000_0000;
const PAGE: usize = 4096;
const GIB: u64 = 1 << 30;

pub fn is_elevated() -> Result<bool> {
    let mut token = HANDLE::default();
    // SAFETY: the pseudo handle needs no closing; `token` receives a handle we close below.
    unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)? };
    let mut elevation = TOKEN_ELEVATION::default();
    let mut size = 0;
    // SAFETY: the buffer is a TOKEN_ELEVATION of the size given.
    let result = unsafe {
        GetTokenInformation(
            token,
            TokenElevation,
            Some((&raw mut elevation).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        )
    };
    // SAFETY: opened above.
    unsafe { CloseHandle(token)? };
    result?;
    Ok(elevation.TokenIsElevated != 0)
}

/// Committed (private) memory and working set of this process, and the machine's free memory.
pub fn process_memory() -> Result<String> {
    let mut counters = PROCESS_MEMORY_COUNTERS_EX {
        cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        ..Default::default()
    };
    // SAFETY: the EX struct starts with the plain one, and `cb` says which it is.
    unsafe {
        K32GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut counters).cast::<PROCESS_MEMORY_COUNTERS>(),
            counters.cb,
        )
        .ok()?;
    }
    let machine = machine_memory()?;
    Ok(format!(
        "private {:.2} GiB, working set {:.2} GiB; machine: {:.1} of {:.1} GiB available, commit {:.1} of {:.1} GiB",
        counters.PrivateUsage as f64 / GIB as f64,
        counters.WorkingSetSize as f64 / GIB as f64,
        machine.ullAvailPhys as f64 / GIB as f64,
        machine.ullTotalPhys as f64 / GIB as f64,
        (machine.ullTotalPageFile - machine.ullAvailPageFile) as f64 / GIB as f64,
        machine.ullTotalPageFile as f64 / GIB as f64,
    ))
}

fn machine_memory() -> Result<MEMORYSTATUSEX> {
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: `dwLength` is set as the call requires.
    unsafe { GlobalMemoryStatusEx(&mut status)? };
    Ok(status)
}

/// Committed memory from `VirtualAlloc`, page-aligned, freed on drop.
pub struct Region {
    base: *mut u8,
    len: usize,
}

impl Region {
    pub fn new(len: u64) -> Result<Self> {
        let len = usize::try_from(len)?;
        // SAFETY: a fresh reservation and commit; failure gives null.
        let base = unsafe { VirtualAlloc(None, len, MEM_COMMIT | MEM_RESERVE, PAGE_READWRITE) };
        if base.is_null() {
            return Err(anyhow!(
                "VirtualAlloc of {} GiB: {}",
                len as u64 / GIB,
                std::io::Error::last_os_error()
            ));
        }
        Ok(Self {
            base: base.cast(),
            len,
        })
    }

    pub fn as_slice(&self) -> &[u8] {
        // SAFETY: committed, read-write and ours for the region's life.
        unsafe { std::slice::from_raw_parts(self.base, self.len) }
    }

    #[allow(clippy::mut_from_ref)]
    pub fn as_mut_slice(&self) -> &mut [u8] {
        // SAFETY: as above; the spike never holds two of these at once.
        unsafe { std::slice::from_raw_parts_mut(self.base, self.len) }
    }

    /// Random contents, in parallel (8 GiB takes a few seconds on one thread).
    pub fn fill_random(&self) {
        let slice = self.as_mut_slice();
        let chunk = slice.len().div_ceil(16).max(PAGE);
        std::thread::scope(|scope| {
            for part in slice.chunks_mut(chunk) {
                scope.spawn(|| fastrand::fill(part));
            }
        });
    }

    /// Writes one byte in each page, so every page is really there.
    pub fn touch(&self, round: u8) {
        let slice = self.as_mut_slice();
        for page in slice.chunks_mut(PAGE) {
            page[0] = round;
        }
    }

    /// Reads one byte from each page: what a pass over a paged-out disk costs.
    pub fn read_all(&self) -> u64 {
        self.as_slice()
            .chunks(PAGE)
            .map(|page| u64::from(page[0]))
            .sum()
    }

    /// The share of the region's pages in the working set, from every `step`th page.
    pub fn resident(&self, step: usize) -> Result<f64> {
        let mut info: Vec<PSAPI_WORKING_SET_EX_INFORMATION> = (0..self.len / PAGE)
            .step_by(step)
            .map(|page| PSAPI_WORKING_SET_EX_INFORMATION {
                // SAFETY: inside the region.
                VirtualAddress: unsafe { self.base.add(page * PAGE) }.cast::<c_void>(),
                ..Default::default()
            })
            .collect();
        // SAFETY: the buffer holds `info.len()` entries with their addresses set.
        unsafe {
            K32QueryWorkingSetEx(
                GetCurrentProcess(),
                info.as_mut_ptr().cast(),
                (info.len() * size_of::<PSAPI_WORKING_SET_EX_INFORMATION>()) as u32,
            )
            .ok()?;
        }
        // SAFETY: Flags is the union's plain view; bit 0 is Valid (resident).
        let valid = info
            .iter()
            .filter(|entry| unsafe { entry.VirtualAttributes.Flags } & 1 == 1)
            .count();
        Ok(valid as f64 / info.len() as f64)
    }

    pub fn lock(&self) -> windows::core::Result<()> {
        // SAFETY: the whole committed region.
        unsafe { VirtualLock(self.base.cast(), self.len) }
    }

    pub fn unlock(&self) -> windows::core::Result<()> {
        // SAFETY: as above.
        unsafe { VirtualUnlock(self.base.cast(), self.len) }
    }
}

impl Drop for Region {
    fn drop(&mut self) {
        // SAFETY: allocated by VirtualAlloc above; MEM_RELEASE takes size 0.
        let _ = unsafe { VirtualFree(self.base.cast(), 0, MEM_RELEASE) };
    }
}

fn working_set_limits() -> Result<(usize, usize)> {
    let (mut min, mut max) = (0, 0);
    // SAFETY: two out values.
    unsafe { GetProcessWorkingSetSize(GetCurrentProcess(), &mut min, &mut max)? };
    Ok((min, max))
}

fn set_working_set(min: usize, max: usize) -> windows::core::Result<()> {
    // SAFETY: plain values for our own process.
    unsafe { SetProcessWorkingSetSize(GetCurrentProcess(), min, max) }
}

/// Raises the minimum working set to the region plus a margin, then locks the region.
fn lock_region(region: &Region) -> Result<Duration> {
    let margin = 512 << 20;
    set_working_set(region.len + margin, region.len + 2 * margin)
        .map_err(|error| anyhow!("SetProcessWorkingSetSize: {error}"))?;
    let started = Instant::now();
    region
        .lock()
        .map_err(|error| anyhow!("VirtualLock: {error}"))?;
    Ok(started.elapsed())
}

pub fn lock_test(gib: u64) -> Result<()> {
    let (min, max) = working_set_limits()?;
    println!(
        "default working set limits: min {} KiB, max {} KiB",
        min / 1024,
        max / 1024
    );
    let region = Region::new(gib * GIB)?;
    region.touch(1);
    println!("allocated and touched {gib} GiB; {}", process_memory()?);

    match region.lock() {
        Ok(()) => println!("VirtualLock without raising the working set: OK (unexpected)"),
        Err(error) => println!("VirtualLock without raising the working set: {error}"),
    }
    region.unlock().ok();
    let took = lock_region(&region)?;
    let (min, max) = working_set_limits()?;
    println!(
        "SetProcessWorkingSetSize(min {} MiB, max {} MiB): OK; VirtualLock of {gib} GiB: OK in {} ms",
        min >> 20,
        max >> 20,
        took.as_millis()
    );
    println!("resident after lock: {:.1}%", region.resident(64)? * 100.0);
    println!("{}", process_memory()?);
    region
        .unlock()
        .map_err(|error| anyhow!("VirtualUnlock: {error}"))?;
    println!("unlocked");
    Ok(())
}

pub fn hold(gib: u64, lock: bool, seconds: u64) -> Result<()> {
    let region = Region::new(gib * GIB)?;
    region.fill_random();
    if lock {
        let took = lock_region(&region)?;
        println!("locked {gib} GiB in {} ms", took.as_millis());
    }
    let started = Instant::now();
    let time = || std::hint::black_box(region.read_all());
    let pass = Instant::now();
    let _ = time();
    println!(
        "holding {gib} GiB (locked: {lock}); read pass {} ms; {}",
        pass.elapsed().as_millis(),
        process_memory()?
    );
    while started.elapsed() < Duration::from_secs(seconds) {
        std::thread::sleep(Duration::from_secs(5));
        println!(
            "t={:>4}s resident {:5.1}%  {}",
            started.elapsed().as_secs(),
            region.resident(64)? * 100.0,
            process_memory()?
        );
    }
    let resident = region.resident(64)?;
    let pass = Instant::now();
    let _ = time();
    let took = pass.elapsed();
    println!(
        "end: resident {:.1}% before a read pass; the pass took {} ms ({:.0} MiB/s); resident after {:.1}%",
        resident * 100.0,
        took.as_millis(),
        (gib * 1024) as f64 / took.as_secs_f64(),
        region.resident(64)? * 100.0
    );
    println!("press Enter to exit");
    let _ = std::io::stdin().lock().lines().next();
    Ok(())
}

pub fn pressure(gib: u64, seconds: u64) -> Result<()> {
    let mut regions = Vec::new();
    for _ in 0..gib {
        match Region::new(GIB) {
            Ok(region) => {
                region.touch(1);
                regions.push(region);
            }
            Err(error) => {
                println!("stopped at {} GiB: {error}", regions.len());
                break;
            }
        }
    }
    println!("pressure: {} GiB taken; {}", regions.len(), process_memory()?);
    let started = Instant::now();
    let mut round = 2u8;
    while started.elapsed() < Duration::from_secs(seconds) {
        for region in &regions {
            region.touch(round);
        }
        round = round.wrapping_add(1);
        if round % 16 != 0 {
            continue;
        }
        println!(
            "pressure t={}s; {}",
            started.elapsed().as_secs(),
            process_memory()?
        );
    }
    Ok(())
}

/// The atomic replace of a saved image: `MoveFileExW` with replace and write-through.
pub fn replace_file(from: &Path, to: &Path) -> Result<()> {
    let wide = |path: &Path| -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    };
    let (from, to) = (wide(from), wide(to));
    // SAFETY: two nul-terminated paths, read during the call.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )?;
    }
    Ok(())
}
