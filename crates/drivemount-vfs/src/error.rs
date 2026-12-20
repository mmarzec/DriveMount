// SPDX-License-Identifier: GPL-3.0-or-later

//! The error model. [`FsError`] is what file operations return and maps to NTSTATUS (spec §5.8).
//! [`ConnectError`] and [`MountError`] map to the user-facing codes of spec §7.8, which each variant
//! names. Error text must never contain a secret (NFR-SEC-02).

use std::path::PathBuf;

use thiserror::Error;

use crate::DriveLetter;

/// The result of a file operation.
pub type FsResult<T> = Result<T, FsError>;

/// Why a file operation failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum FsError {
    /// The file does not exist.
    #[error("not found")]
    NotFound,
    /// A parent directory of the path does not exist.
    #[error("path not found")]
    PathNotFound,
    /// The server refused access.
    #[error("permission denied")]
    PermissionDenied,
    /// The target already exists.
    #[error("already exists")]
    Exists,
    /// The directory is not empty.
    #[error("directory not empty")]
    NotEmpty,
    /// The server or backend cannot do this.
    #[error("not supported")]
    NotSupported,
    /// The volume is read-only.
    #[error("read-only volume")]
    ReadOnly,
    /// The operation deadline passed.
    #[error("timed out")]
    Timeout,
    /// The session is gone.
    #[error("connection lost")]
    ConnectionLost,
    /// The remote disk is full.
    #[error("no space left")]
    NoSpace,
    /// The session cannot hold another open file. Another open may work once one has closed.
    #[error("too many open files")]
    TooManyOpenFiles,
    /// Anything else, with details for the log.
    #[error("{0}")]
    Other(String),
}

/// The details of a refused changed host key (FR-SSH-10), for the dialog in spec §7.4.3.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangedHostKey {
    /// The host name as the profile gives it.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// SHA256 fingerprint of the key in `known_hosts`, formatted like `ssh-keygen -l`.
    pub old_fingerprint: String,
    /// SHA256 fingerprint of the key the server presented.
    pub new_fingerprint: String,
    /// The `known_hosts` file holding the old key.
    pub known_hosts: PathBuf,
    /// The 1-based line of the old key in that file.
    pub line: u32,
}

/// The details of a refused revoked host key (FR-SSH-08).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RevokedHostKey {
    /// The host name as the profile gives it.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// SHA256 fingerprint of the key the server presented.
    pub fingerprint: String,
    /// The `known_hosts` file holding the `@revoked` line.
    pub known_hosts: PathBuf,
    /// The 1-based line of the `@revoked` entry in that file.
    pub line: u32,
}

/// The other connection to a server that E-SMB-1219 names, as Windows lists it (spec §5.9).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OtherSmbConnection {
    /// Its drive letter. `None` for a share opened by its `\\server\share` path.
    pub letter: Option<DriveLetter>,
    /// The user it was made as, `DOMAIN\user` when Windows gives a domain.
    pub user: String,
}

/// The details of E-SMB-1219 (FR-SMB-06).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbCredentialConflict {
    /// The server as the profile gives it.
    pub server: String,
    /// The connection to that server that holds other credentials, if the app found it.
    pub other: Option<OtherSmbConnection>,
}

/// Why a connection could not be set up.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ConnectError {
    /// The user cancelled a prompt. Not shown as an error: the mount returns to *Disconnected*.
    #[error("cancelled")]
    Cancelled,
    /// E-AUTH.
    #[error("authentication failed for {user}@{host}")]
    Auth {
        /// The user name tried.
        user: String,
        /// The host.
        host: String,
    },
    /// E-HOSTKEY-CHANGED. There is no way to override this.
    #[error("server key has changed: connection refused")]
    HostKeyChanged(Box<ChangedHostKey>),
    /// E-HOSTKEY-REVOKED. There is no way to override this.
    #[error("server key has been revoked: connection refused")]
    HostKeyRevoked(Box<RevokedHostKey>),
    /// E-HOSTKEY-REJECTED: the user did not trust an unknown key.
    #[error("server key not trusted")]
    HostKeyRejected,
    /// E-DNS.
    #[error("host {host} not found")]
    Dns {
        /// The host.
        host: String,
    },
    /// E-HOST-UNREACHABLE.
    #[error("cannot reach {host}:{port}")]
    HostUnreachable {
        /// The host.
        host: String,
        /// The TCP port.
        port: u16,
    },
    /// E-TIMEOUT.
    #[error("{host} did not respond in time")]
    Timeout {
        /// The host.
        host: String,
    },
    /// E-PATH-NOT-FOUND: the profile's remote path.
    #[error("remote path {path} not found")]
    PathNotFound {
        /// The path as the profile gives it, which may be unresolved, such as `~/data`.
        path: String,
    },
    /// E-PATH-NOT-DIR: the profile's remote path.
    #[error("remote path {path} is not a folder")]
    PathNotDir {
        /// The path as the profile gives it.
        path: String,
    },
    /// E-SFTP-UNAVAILABLE.
    #[error("the server does not provide SFTP")]
    SftpUnavailable,
    /// E-ALGORITHMS: the server offers only algorithms that spec §8 leaves out.
    #[error("no encryption method in common with the server")]
    NoCommonAlgorithm,
    /// E-KEY-FORMAT.
    #[error("unsupported key file format")]
    KeyFormat,
    /// E-SMB-1219: Windows holds a connection to this server with other credentials (FR-SMB-06).
    /// Retrying cannot help until that connection goes.
    #[error("Windows is already connected to {} as a different user", .0.server)]
    SmbCredentialConflict(Box<SmbCredentialConflict>),
    /// E-SMB-SHARE-NOT-FOUND.
    #[error("share {share} not found on {server}")]
    ShareNotFound {
        /// The share.
        share: String,
        /// The server.
        server: String,
    },
    /// E-NFS-ACCESS: the NFS server refused this PC or this user the export (FR-NFS-05).
    #[error("the NFS server refused access to {export}")]
    NfsAccess {
        /// The export path, as the profile gives it.
        export: String,
    },
    /// E-CONN-LOST: the connection dropped during setup, or a probe found it gone.
    #[error("connection lost")]
    ConnectionLost,
    /// E-INTERNAL, with details for the log.
    #[error("{0}")]
    Other(String),
}

/// Why a mount or unmount failed.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MountError {
    /// The connection could not be set up.
    #[error(transparent)]
    Connect(#[from] ConnectError),
    /// E-LETTER-TAKEN: the letter was taken by the time the mount ran.
    #[error("drive {0} is already in use")]
    LetterTaken(DriveLetter),
    /// E-NO-FREE-LETTER.
    #[error("no free drive letter")]
    NoFreeLetter,
    /// E-WINFSP-MISSING.
    #[error("WinFsp 2.1 or later is required")]
    WinFspMissing,
    /// E-RAM-IMAGE: a RAM disk's saved image could not be loaded, so the drive did not mount and
    /// the image was left as it was (FR-RAM-07, OD-12).
    #[error("the saved image of {letter} could not be loaded: {problem}")]
    RamImage {
        /// The letter the drive was to have.
        letter: DriveLetter,
        /// What is wrong.
        problem: RamImageProblem,
        /// The image, `<id>.dmram`, which *Mount empty* sets aside as `<id>.dmram.bad`.
        image: PathBuf,
    },
    /// E-RAM-FULL: a RAM disk's saved image holds more than the disk's size (FR-RAM-07).
    #[error("the image of {letter} needs {needs} bytes, more than its size of {size}")]
    RamFull {
        /// The letter the drive was to have.
        letter: DriveLetter,
        /// What the image takes once loaded, in bytes.
        needs: u64,
        /// The disk's size, in bytes.
        size: u64,
    },
    /// Files are open on the drive, so it was not removed: the cue to ask the user before a
    /// [forced unmount](crate::MountBackend::unmount_forced) (FR-SMB-04). The drive is as it was.
    #[error("files are open on drive {0}")]
    FilesOpen(DriveLetter),
    /// E-RAM-SAVE: a RAM disk's image could not be saved, so the previous one stays, and the drive
    /// stays mounted (FR-RAM-06). From an unmount it is the cue to ask the user, as
    /// [`FilesOpen`](Self::FilesOpen) is.
    #[error("{letter} could not be saved: {reason}")]
    SaveFailed {
        /// The disk's letter.
        letter: DriveLetter,
        /// Windows' words for it, as "there is not enough space on the disk".
        reason: String,
    },
    /// What was asked does not apply to this drive, as *Save now* on a drive that is not a RAM
    /// disk keeping an image, or not mounted. E-INTERNAL.
    #[error("this drive cannot do that")]
    NotSupported,
    /// E-INTERNAL, with details for the log.
    #[error("{0}")]
    Other(String),
}

/// Why a RAM disk's image could not be loaded (E-RAM-IMAGE).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum RamImageProblem {
    /// It failed its checks: cut short, a CRC that does not match, or not an image. *Mount empty*
    /// sets it aside.
    #[error("it is damaged")]
    Damaged,
    /// A newer DriveMount made it. *Mount empty* sets it aside too.
    #[error("a newer DriveMount made it")]
    Newer,
    /// The chosen image folder, the image's, is not there, as on a removed USB disk. Mounting an
    /// empty disk would replace the image at its next save, so the drive does not mount.
    #[error("its folder is not available")]
    FolderMissing,
}

impl RamImageProblem {
    /// Whether *Mount empty* is offered: the image is there but cannot be used.
    #[must_use]
    pub const fn can_mount_empty(self) -> bool {
        matches!(self, Self::Damaged | Self::Newer)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_carry_their_details() {
        let auth = ConnectError::Auth {
            user: "deploy".to_owned(),
            host: "10.0.4.21".to_owned(),
        };
        assert_eq!(
            auth.to_string(),
            "authentication failed for deploy@10.0.4.21"
        );

        let letter = DriveLetter::new('z').map(MountError::LetterTaken);
        assert_eq!(letter.unwrap().to_string(), "drive Z: is already in use");
    }

    #[test]
    fn connect_errors_pass_through_mount_errors() {
        let error = MountError::from(ConnectError::SftpUnavailable);
        assert_eq!(error, MountError::Connect(ConnectError::SftpUnavailable));
        assert_eq!(error.to_string(), "the server does not provide SFTP");
    }

    #[test]
    fn smb_errors_name_the_server() {
        let conflict = ConnectError::SmbCredentialConflict(Box::new(SmbCredentialConflict {
            server: "nas".to_owned(),
            other: None,
        }));
        assert_eq!(
            conflict.to_string(),
            "Windows is already connected to nas as a different user"
        );
        let share = ConnectError::ShareNotFound {
            share: "media".to_owned(),
            server: "nas".to_owned(),
        };
        assert_eq!(share.to_string(), "share media not found on nas");
    }

    #[test]
    fn errors_stay_small() {
        // The host key details are boxed so the Result of every connect call stays small.
        assert!(size_of::<ConnectError>() <= 64);
        assert!(size_of::<MountError>() <= 64);
    }
}
