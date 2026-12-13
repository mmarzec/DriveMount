// SPDX-License-Identifier: GPL-3.0-or-later

//! This PC's physical memory, which a RAM disk's size is measured by (FR-RAM-02, OD-10).

use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

/// `GlobalMemoryStatusEx`'s `ullTotalPhys`: the physical memory Windows can use, in bytes, which is
/// a little less than what is installed. `None` if Windows will not say.
#[must_use]
pub fn physical() -> Option<u64> {
    let mut status = MEMORYSTATUSEX {
        dwLength: u32::try_from(size_of::<MEMORYSTATUSEX>()).ok()?,
        ..MEMORYSTATUSEX::default()
    };
    // SAFETY: the pointer is to a local that lives through the call, with its length set as the
    // function requires.
    unsafe { GlobalMemoryStatusEx(&raw mut status) }.ok()?;
    Some(status.ullTotalPhys)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pc_has_more_than_a_gib_and_it_does_not_change() {
        let memory = physical().unwrap();
        assert!(memory > 1 << 30, "{memory}");
        assert_eq!(physical(), Some(memory), "it does not change");
    }
}
