// SPDX-License-Identifier: GPL-3.0-or-later

//! Replacing a file in one step, for RAM disk images (spec §5.11, ADR-0006).

use std::io;
use std::path::Path;

use windows::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};
use windows::core::PCWSTR;

use crate::{os_error, wide};

/// Moves `from` over `to`, replacing it, and returns only once the move is on the disk
/// (`MoveFileExW` with `MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH`). Until it returns, `to`
/// is the old file, whole. Both must be on one volume.
///
/// # Errors
///
/// What Windows says: `from` missing, `to` open without sharing delete, access denied.
pub fn replace(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (wide(from), wide(to));
    // SAFETY: both are nul-terminated UTF-16 strings that live through the call.
    unsafe {
        MoveFileExW(
            PCWSTR(from.as_ptr()),
            PCWSTR(to.as_ptr()),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    }
    .map_err(|error| os_error(&error))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    #[test]
    fn a_file_is_replaced_and_the_old_one_goes() {
        let dir = tempfile::tempdir().unwrap();
        let (from, to) = (dir.path().join("new.tmp"), dir.path().join("image"));
        fs::write(&to, b"old").unwrap();
        fs::write(&from, b"new").unwrap();
        replace(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"new");
        assert!(!from.exists());
        // Also when nothing was there.
        fs::write(&from, b"newer").unwrap();
        fs::remove_file(&to).unwrap();
        replace(&from, &to).unwrap();
        assert_eq!(fs::read(&to).unwrap(), b"newer");
    }

    #[test]
    fn a_missing_file_is_an_error_and_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let to = dir.path().join("image");
        fs::write(&to, b"old").unwrap();
        let error = replace(&dir.path().join("gone"), &to).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert_eq!(fs::read(&to).unwrap(), b"old");
    }
}
