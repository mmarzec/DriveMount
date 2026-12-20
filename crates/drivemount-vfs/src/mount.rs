// SPDX-License-Identifier: GPL-3.0-or-later

//! What the mount manager drives.

use std::fmt;
use std::time::SystemTime;

use async_trait::async_trait;
use tokio::sync::watch;

use crate::{MountError, Prompter, Secret, SecretSlot};

/// A Windows drive letter, always stored in upper case.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct DriveLetter(char);

impl DriveLetter {
    /// Accepts `A`–`Z` in either case. Any other character gives `None`.
    #[must_use]
    pub const fn new(letter: char) -> Option<Self> {
        if letter.is_ascii_alphabetic() {
            Some(Self(letter.to_ascii_uppercase()))
        } else {
            None
        }
    }

    /// The upper-case letter.
    #[must_use]
    pub const fn as_char(self) -> char {
        self.0
    }
}

/// Shows the letter with its colon, as in `Z:`.
impl fmt::Display for DriveLetter {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:", self.0)
    }
}

/// The state of a mount's connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Health {
    /// The connection is working.
    Ok,
    /// The connection is gone, with the reason for the log.
    Lost(String),
}

/// What a RAM disk says about itself (spec §5.4), for the questions of spec §7.4.4, the row and the
/// connection page: from when its backend is made, while it loads, and while it is mounted.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RamStatus {
    /// Whether anything is on the disk: a file or folder, even an empty one. Unmounting a disk in
    /// mode *None* that holds data asks first (FR-RAM-04).
    pub holds_data: bool,
    /// While its image loads, how far it has got, 0 to 100: the row's *Loading… 40%* (FR-RAM-07).
    pub loading: Option<u8>,
    /// While its image is being saved, how far it has got, 0 to 100: the row's *Saving… 40%*
    /// (FR-RAM-05).
    pub saving: Option<u8>,
    /// When the image on the disk was saved: the one loaded at mount, then each save. `None` when
    /// it has none: *Last saved* reads "Never" (FR-RAM-05).
    pub last_saved: Option<SystemTime>,
    /// Why the last save failed, in Windows' words ("there is not enough space on the disk"), until
    /// one works: E-RAM-SAVE on the row (FR-RAM-06).
    pub save_failed: Option<String>,
}

/// A mount the manager can start and stop. There are two kinds: a WinFsp drive hosting a
/// [`RemoteFs`](crate::RemoteFs) (SFTP, NFS, RAM), and a native Windows mapping (SMB, M3).
#[async_trait]
pub trait MountBackend: Send + Sync + 'static {
    /// Connects and makes the drive appear on `letter`.
    async fn mount(&self, letter: DriveLetter, prompter: &dyn Prompter) -> Result<(), MountError>;

    /// Flushes and removes the drive. A backend may refuse while files are open on it, with
    /// [`MountError::FilesOpen`] and the drive left as it was, for the user to be asked first
    /// (FR-SMB-04); [`unmount_without_saving`](Self::unmount_without_saving) is what comes after a
    /// yes. A RAM disk saves its image first if anything changed, and refuses with
    /// [`MountError::SaveFailed`] if that fails, for the same (FR-RAM-06).
    async fn unmount(&self) -> Result<(), MountError>;

    /// Removes the drive even with files open on it, which lose their handles, and saves a RAM
    /// disk's image whether or not the save works: wherever there is nobody to ask (Quit, sign-out,
    /// a lost connection). Never [`MountError::FilesOpen`] or [`MountError::SaveFailed`]. The
    /// default is [`unmount`](Self::unmount), for a backend that never refuses.
    async fn unmount_forced(&self) -> Result<(), MountError> {
        self.unmount().await
    }

    /// Removes the drive as [`unmount_forced`](Self::unmount_forced) does, but saves nothing: after
    /// the user said yes to FR-SMB-04's question or to "Unmount anyway and lose the changes"
    /// (FR-RAM-06), and when the profile is deleted, image and all. The default is
    /// `unmount_forced`, for a backend that saves nothing.
    async fn unmount_without_saving(&self) -> Result<(), MountError> {
        self.unmount_forced().await
    }

    /// Saves a RAM disk's image now, whether or not anything changed, and gives the time it was
    /// saved at: *Save now* (FR-RAM-05). The default is [`MountError::NotSupported`].
    ///
    /// # Errors
    ///
    /// [`MountError::SaveFailed`]: the previous image stays (FR-RAM-06).
    async fn save_now(&self) -> Result<SystemTime, MountError> {
        Err(MountError::NotSupported)
    }

    /// Connects again once [`health`](Self::health) has said the connection is lost, keeping the
    /// drive on its letter (FR-REC-02). Files open on the drive carry on over the new connection
    /// (FR-REC-05), and `health` is `Ok` again. On failure the drive stays as it was, for another
    /// try or an unmount. Dropping the future gives up this try.
    async fn reconnect(&self, prompter: &dyn Prompter) -> Result<(), MountError>;

    /// Follows the connection's health. It goes to `Lost` once, and stays there until a
    /// [`reconnect`](Self::reconnect) works.
    fn health(&self) -> watch::Receiver<Health>;

    /// Asks the connection whether it still answers, as after Windows resumed or the network changed
    /// (FR-REC-03). The answer comes as [`health`](Self::health): `Lost` if it did not. This returns
    /// without waiting for it. The default does nothing, for a backend whose connection Windows looks
    /// after (SMB).
    async fn check_connection(&self) {}

    /// Whether the system reconnects this drive by itself, as Windows' SMB client does (FR-SMB-05).
    /// Then the manager never unmounts it for a lost connection: it waits in *Reconnecting*, whatever
    /// the profile's auto-reconnect flag says, and [`reconnect`](Self::reconnect) only checks whether
    /// the connection is back. The default is `false`.
    fn reconnects_itself(&self) -> bool {
        false
    }

    /// Follows what a RAM disk holds, and how far its image has loaded. The manager asks for it as
    /// soon as the backend is made, so it may be asked before [`mount`](Self::mount). `None` for
    /// every other drive.
    fn ram_status(&self) -> Option<watch::Receiver<RamStatus>> {
        None
    }

    /// Takes what the user asked to remember during [`mount`](Self::mount), for the manager to store
    /// (NFR-SEC-01). Each secret is handed over once. A backend that logs in some other way has none.
    fn take_remembered(&self) -> Vec<(SecretSlot, Secret<String>)> {
        Vec::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters_are_upper_case() {
        assert_eq!(DriveLetter::new('z').unwrap().as_char(), 'Z');
        assert_eq!(DriveLetter::new('A').unwrap().as_char(), 'A');
        assert_eq!(DriveLetter::new('q').unwrap().to_string(), "Q:");
        assert_eq!(DriveLetter::new('q'), DriveLetter::new('Q'));
    }

    #[test]
    fn other_characters_are_not_letters() {
        for c in ['1', ':', ' ', 'ą', 'Ż', '\0'] {
            assert_eq!(DriveLetter::new(c), None, "{c:?}");
        }
    }
}
