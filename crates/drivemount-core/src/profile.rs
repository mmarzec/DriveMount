// SPDX-License-Identifier: GPL-3.0-or-later

//! What a saved connection or RAM disk is (spec §6.1), its rules (the `validate` submodule, spec §7.3)
//! and splitting pasted text (the `paste` submodule, FR-PROF-05, FR-SMB-01; `nfs_paste`, M4).
//!
//! A profile holds no secrets. They are in Credential Manager, under the profile's [`id`](Profile::id)
//! (NFR-SEC-01), and `remember` only says whether one is meant to be there.

mod nfs_paste;
mod paste;
mod unc;
mod validate;

use std::env;
use std::path::{Path, PathBuf};

use drivemount_vfs::DriveLetter;
use uuid::Uuid;

pub use self::nfs_paste::{PastedExport, parse_pasted_export};
pub use self::paste::{PastedHost, parse_pasted_host};
pub use self::unc::{PastedUnc, SmbUser, parse_pasted_unc, split_smb_user};
pub use self::validate::{
    DriveWarning, Field, FieldError, JumpTarget, Problem, SizeWarning, Surroundings, Validation,
    bytes_text_up, check_cache_secs, check_domain, check_drive, check_export, check_host,
    check_image_dir, check_keepalive_secs, check_key_file, check_name, check_nfs_server,
    check_persistence, check_port, check_ram_size, check_remote_path, check_server, check_share,
    check_smb_user, check_sub_path, check_user, drive_warning, max_ram_mib, memory_text,
    parse_cache_secs, parse_drive, parse_id, parse_jump_host, parse_keepalive_secs, parse_nfs_port,
    parse_port, probe_image_dir, ram_size_warning, read_key_head, size_text, validate_profile,
};

/// The SSH port.
pub const DEFAULT_PORT: u16 = 22;
/// The user's home directory (FR-SSH-13).
pub const DEFAULT_REMOTE_PATH: &str = "~";
/// Seconds attributes and listings stay cached.
pub const DEFAULT_CACHE_TTL_SECS: u64 = 5;
/// Seconds between keep-alives (FR-SSH-12).
pub const DEFAULT_KEEPALIVE_SECS: u64 = 15;
/// The UID and GID an NFS profile starts with (FR-NFS-01): the first user on most Linux systems.
pub const DEFAULT_NFS_ID: u32 = 1000;
/// Bytes in a MiB, which is what a RAM disk's MB means, as in Windows (spec §7.3).
pub const MIB: u64 = 1 << 20;
/// The smallest RAM disk, in MiB (FR-RAM-02).
pub const MIN_RAM_MIB: u64 = 16;
/// How long continuous mode waits before it writes a change (OD-11). Continuous mode is M6's.
pub const DEFAULT_CONTINUOUS_DELAY_MS: u32 = 1000;

/// A saved connection.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Never changes, including on rename (FR-PROF-02).
    pub id: Uuid,
    /// Unique, ignoring case (FR-PROF-03).
    pub name: String,
    /// What to connect to, and how.
    pub protocol: Protocol,
    /// The letter to mount on (FR-MNT-02).
    pub drive: DriveChoice,
    /// Mount a read-only volume (FR-MNT-07).
    pub read_only: bool,
    /// Mount when the app starts (FR-MNT-08).
    pub mount_on_start: bool,
    /// Reconnect by itself when the connection is lost (FR-REC).
    pub auto_reconnect: bool,
}

impl Profile {
    /// A new profile with a new id, on an automatic letter, reconnecting by itself. A RAM disk has no
    /// connection to lose (FR-RAM-12), so it does not reconnect: the file has no key for it.
    #[must_use]
    pub fn new(name: impl Into<String>, protocol: Protocol) -> Self {
        let auto_reconnect = !matches!(protocol, Protocol::Ram(_));
        Self {
            id: Uuid::new_v4(),
            name: name.into(),
            protocol,
            drive: DriveChoice::Auto,
            read_only: false,
            mount_on_start: false,
            auto_reconnect,
        }
    }

    /// The last part of the drive's volume prefix `\drivemount\<slug>` (FR-MNT-05): the name in lower-case
    /// ASCII, for reading it in `net use`, and the start of the id, which is what keeps it unique.
    /// "a b" and "a-b" are different names, and two drives cannot share a prefix.
    ///
    /// It has no backslash and no trailing dot, which Windows would drop from a path, and its length
    /// does not grow with Unicode. It changes with the name, at the next mount.
    #[must_use]
    pub fn slug(&self) -> String {
        const MOST_OF_THE_NAME: usize = 32;

        let mut name = String::new();
        for character in self.name.chars() {
            if name.len() == MOST_OF_THE_NAME {
                break;
            }
            if character.is_ascii_alphanumeric() {
                name.push(character.to_ascii_lowercase());
            } else if !name.is_empty() && !name.ends_with('-') {
                name.push('-');
            }
        }
        let id = self.id.as_fields().0;
        match name.trim_end_matches('-') {
            "" => format!("{id:08x}"),
            name => format!("{name}-{id:08x}"),
        }
    }
}

/// The fields that depend on the protocol.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Protocol {
    /// SFTP over SSH.
    Sftp(SftpProfile),
    /// A Windows share, mapped by Windows itself (FR-SMB).
    Smb(SmbProfile),
    /// An NFSv3 export, through WinFsp (FR-NFS).
    Nfs(NfsProfile),
    /// A disk in DriveMount's own memory, through WinFsp (FR-RAM). It is never read-only and never
    /// reconnects: [`Profile::read_only`] and [`Profile::auto_reconnect`] are false for it.
    Ram(RamProfile),
}

/// The SFTP fields of a profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SftpProfile {
    /// A DNS name, or an IPv4 or IPv6 address without brackets.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The user to log in as.
    pub username: String,
    /// How to log in.
    pub auth: SftpAuth,
    /// `~`, `~/below/home`, `/absolute`, or `C:/data` on Windows OpenSSH (FR-SSH-13).
    pub remote_path: String,
    /// Seconds attributes and listings stay cached.
    pub cache_ttl_secs: u64,
    /// Seconds between keep-alives; 0 turns them off (FR-SSH-12).
    pub keepalive_secs: u64,
    /// The host to go through, if any (FR-SSH-11).
    pub jump: Option<JumpHost>,
}

impl SftpProfile {
    /// The given login, with the defaults for everything else.
    #[must_use]
    pub fn new(host: impl Into<String>, username: impl Into<String>, auth: SftpAuth) -> Self {
        Self {
            host: host.into(),
            port: DEFAULT_PORT,
            username: username.into(),
            auth,
            remote_path: DEFAULT_REMOTE_PATH.to_owned(),
            cache_ttl_secs: DEFAULT_CACHE_TTL_SECS,
            keepalive_secs: DEFAULT_KEEPALIVE_SECS,
            jump: None,
        }
    }
}

/// How to log in to the server (FR-SSH-01 to FR-SSH-05).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SftpAuth {
    /// A password.
    Password {
        /// Keep it in Credential Manager; otherwise it is asked for at every mount.
        remember: bool,
    },
    /// A private key file.
    KeyFile {
        /// The private key file.
        path: PathBuf,
        /// Keep its passphrase in Credential Manager.
        remember: bool,
    },
    /// The keys in an SSH agent.
    Agent,
    /// Nothing stored: a password or a key file is asked for at every mount.
    Ask,
}

/// A host to reach the server through (FR-SSH-11).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JumpHost {
    /// A DNS name, or an IPv4 or IPv6 address without brackets.
    pub host: String,
    /// The TCP port.
    pub port: u16,
    /// The user to log in as there; `None` is the profile's own user, as with `ssh -J`.
    pub username: Option<String>,
    /// How to log in there.
    pub auth: JumpAuth,
}

/// How to log in to a jump host. There is no *Ask each time* (spec §6.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JumpAuth {
    /// The keys in an SSH agent.
    Agent,
    /// A private key file. Its passphrase is never stored (NFR-SEC-01 has no target for it).
    KeyFile {
        /// The private key file.
        path: PathBuf,
    },
    /// A password, stored as `DriveMount:<uuid>:jump-password` if the user asks for that.
    Password,
}

/// The SMB fields of a profile (FR-SMB-01).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SmbProfile {
    /// A name or an IPv4 address, without `\\`. An IPv6 address goes in its `ipv6-literal.net` form.
    pub server: String,
    /// The share on the server.
    pub share: String,
    /// A folder inside the share, `\`-separated, or empty. Windows cannot map a letter to it, so it is
    /// where Explorer opens (spec §5.9).
    pub sub_path: String,
    /// The user's domain, or empty.
    pub domain: String,
    /// The user to log in as. Kept, but unused, with [`SmbAuth::WindowsUser`].
    pub username: String,
    /// How to log in.
    pub auth: SmbAuth,
}

impl SmbProfile {
    /// The given share and login, with no sub-path or domain.
    #[must_use]
    pub fn new(
        server: impl Into<String>,
        share: impl Into<String>,
        username: impl Into<String>,
        auth: SmbAuth,
    ) -> Self {
        Self {
            server: server.into(),
            share: share.into(),
            sub_path: String::new(),
            domain: String::new(),
            username: username.into(),
            auth,
        }
    }

    /// `\\server\share`, what Windows maps.
    #[must_use]
    pub fn unc(&self) -> String {
        format!(r"\\{}\{}", self.server, self.share)
    }

    /// `\\server\share\sub\path`, where Explorer opens.
    #[must_use]
    pub fn unc_with_sub_path(&self) -> String {
        if self.sub_path.is_empty() {
            self.unc()
        } else {
            format!(r"{}\{}", self.unc(), self.sub_path.replace('/', r"\"))
        }
    }

    /// The user name as Windows is given it: `DOMAIN\user`, or the user alone.
    #[must_use]
    pub fn account(&self) -> String {
        if self.domain.is_empty() {
            self.username.clone()
        } else {
            format!(r"{}\{}", self.domain, self.username)
        }
    }
}

/// How to log in to an SMB server (FR-SMB-02).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SmbAuth {
    /// A password.
    Password {
        /// Keep it in Credential Manager; otherwise it is asked for at every mount.
        remember: bool,
    },
    /// A password asked for at every mount, never stored.
    Ask,
    /// The signed-in Windows user (Kerberos or NTLM single sign-on): no user or password is sent.
    WindowsUser,
}

/// The NFS fields of a profile (FR-NFS-01). NFSv3 is the only version, so there is no field for it.
/// AUTH_SYS sends the UID and GID as they are, and has no secret (spec §8.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NfsProfile {
    /// A DNS name, or an IPv4 or IPv6 address without brackets.
    pub server: String,
    /// The export's absolute path on the server, such as `/srv/nfs/data`.
    pub export: String,
    /// The user ID every call is made as.
    pub uid: u32,
    /// The group ID every call is made as.
    pub gid: u32,
    /// A fixed NFS port; `None` asks the portmapper on 111.
    pub nfs_port: Option<u16>,
    /// A fixed MOUNT port; `None` asks the portmapper on 111.
    pub mount_port: Option<u16>,
    /// Connect from a port below 1024, which an export with the `secure` option asks for (FR-NFS-03).
    pub reserved_port: bool,
    /// Seconds attributes, listings and file handles stay cached.
    pub cache_ttl_secs: u64,
}

impl NfsProfile {
    /// The given export, as UID and GID 1000, through the portmapper, from a reserved port.
    #[must_use]
    pub fn new(server: impl Into<String>, export: impl Into<String>) -> Self {
        Self {
            server: server.into(),
            export: export.into(),
            uid: DEFAULT_NFS_ID,
            gid: DEFAULT_NFS_ID,
            nfs_port: None,
            mount_port: None,
            reserved_port: true,
            cache_ttl_secs: DEFAULT_CACHE_TTL_SECS,
        }
    }

    /// `server:/export`, as `mount` takes it, with `[…]` around an IPv6 address.
    #[must_use]
    pub fn address(&self) -> String {
        if self.server.contains(':') {
            format!("[{}]:{}", self.server, self.export)
        } else {
            format!("{}:{}", self.server, self.export)
        }
    }
}

/// The RAM disk fields of a profile (FR-RAM-01). It has no secret, server or user.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RamProfile {
    /// The size limit in MiB: file data and directory entries both count against it (FR-RAM-02).
    pub size_mib: u64,
    /// What survives an unmount (FR-RAM-03).
    pub persistence: Persistence,
    /// The folder for its image; `None` is the default, `%LOCALAPPDATA%\DriveMount\ramdisks\<id>\`
    /// (OD-8, FR-RAM-08). See [`image_dir_or_default`](Self::image_dir_or_default).
    pub image_dir: Option<PathBuf>,
    /// Mount with the `\drivemount\<slug>` prefix, as the other drives are, instead of as a local disk
    /// (OD-7, FR-RAM-09).
    pub network_drive: bool,
}

impl RamProfile {
    /// A disk of this size that keeps nothing, with its image in the default folder, mounted as a
    /// local disk.
    #[must_use]
    pub const fn new(size_mib: u64) -> Self {
        Self {
            size_mib,
            persistence: Persistence::None,
            image_dir: None,
            network_drive: false,
        }
    }

    /// The size limit in bytes.
    #[must_use]
    pub const fn size_bytes(&self) -> u64 {
        self.size_mib.saturating_mul(MIB)
    }

    /// The folder its image goes in: the chosen one, or the default under `%LOCALAPPDATA%` for the
    /// profile `id`. `None` if there is no chosen one and `LOCALAPPDATA` is not set.
    #[must_use]
    pub fn image_dir_or_default(&self, id: Uuid) -> Option<PathBuf> {
        match &self.image_dir {
            Some(dir) => Some(dir.clone()),
            None => env::var_os("LOCALAPPDATA").map(|base| default_image_dir(Path::new(&base), id)),
        }
    }
}

/// `<local_app_data>\DriveMount\ramdisks\<id>`, where a RAM disk's image goes unless its profile
/// chooses a folder (OD-8). It is created when first needed.
#[must_use]
pub fn default_image_dir(local_app_data: &Path, id: Uuid) -> PathBuf {
    local_app_data
        .join("DriveMount")
        .join("ramdisks")
        .join(id.to_string())
}

/// What a RAM disk keeps when it is unmounted (FR-RAM-03, ADR-0006).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Persistence {
    /// Nothing: the contents are lost at unmount (mode 1).
    None,
    /// An image saved at unmount and the other triggers of FR-RAM-05 (mode 2).
    Snapshot {
        /// Also save every this many minutes, 5–1440, if anything changed; `None` has no timer.
        every_mins: Option<u32>,
    },
    /// Every change written soon after it is made (mode 3b). M6's: the rules refuse it until then.
    Continuous {
        /// How long a change may wait before it is written (OD-11).
        delay_ms: u32,
    },
}

/// Whether this DriveMount writes RAM disk images. Until M5-07 and M5-08 it does not, so a mode 2
/// disk loses its contents at unmount as a mode *None* one does, and is warned about as one.
pub const SAVES_RAM_IMAGES: bool = false;

impl Persistence {
    /// Whether unmounting a disk in this mode loses what it holds, which the questions of spec
    /// §7.4.4 warn about (FR-RAM-04): mode *None* always, and the others while this DriveMount
    /// cannot save them ([`SAVES_RAM_IMAGES`]).
    #[must_use]
    pub const fn loses_contents(&self) -> bool {
        matches!(self, Self::None) || !SAVES_RAM_IMAGES
    }

    /// Whether the disk has an image: loaded at mount and saved by M5-08's triggers (mode 2).
    /// *Continuous* will have one too, with M6.
    #[must_use]
    pub const fn has_image(&self) -> bool {
        matches!(self, Self::Snapshot { .. })
    }
}

/// Which letter a profile mounts on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveChoice {
    /// The highest free letter from Z downwards (FR-MNT-02).
    Auto,
    /// This letter: D to Z, by [`check_drive`].
    Letter(DriveLetter),
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slug_of(name: &str) -> String {
        let auth = SftpProfile::new("example.com", "me", SftpAuth::Agent);
        let mut profile = Profile::new(name, Protocol::Sftp(auth));
        profile.id = Uuid::from_u128(0x6f1c_2c1e_4d0b_4c55_9a51_7d8a_1c3b_2e10);
        profile.slug()
    }

    #[test]
    fn a_slug_is_the_name_in_lower_case_and_the_start_of_the_id() {
        assert_eq!(slug_of("Production"), "production-6f1c2c1e");
        assert_eq!(slug_of("NAS backup #2"), "nas-backup-2-6f1c2c1e");
    }

    #[test]
    fn a_name_with_nothing_usable_leaves_the_id() {
        assert_eq!(slug_of("😀"), "6f1c2c1e");
        assert_eq!(slug_of("   "), "6f1c2c1e");
        assert_eq!(slug_of(""), "6f1c2c1e");
    }

    #[test]
    fn a_slug_holds_nothing_a_path_could_trip_over() {
        for name in [
            "a.",
            "a b ",
            "a\\b",
            "..",
            "Zażółć gęślą jaźń",
            "😀😀",
            "a/b:c",
        ] {
            let slug = slug_of(name);
            let plain = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-';
            assert!(slug.chars().all(plain), "{slug}");
            assert!(!slug.starts_with('-'), "{slug}");
        }
    }

    #[test]
    fn the_longest_name_stays_short_enough_for_the_prefix() {
        assert_eq!(slug_of(&"a".repeat(64)).len(), 32 + 1 + 8);
        assert_eq!(slug_of(&"😀".repeat(64)).len(), 8);
        let cut_at_a_separator = format!("{} tail", "a".repeat(31));
        assert_eq!(slug_of(&cut_at_a_separator).len(), 31 + 1 + 8);
    }

    #[test]
    fn a_ram_disk_does_not_reconnect_and_starts_keeping_nothing() {
        let profile = Profile::new("Scratch", Protocol::Ram(RamProfile::new(4096)));
        assert!(!profile.auto_reconnect && !profile.read_only);
        let Protocol::Ram(ram) = &profile.protocol else {
            panic!("not RAM");
        };
        assert_eq!(ram.persistence, Persistence::None);
        assert_eq!(ram.image_dir, None);
        assert!(!ram.network_drive);
        assert_eq!(ram.size_bytes(), 4 << 30);
    }

    #[test]
    fn the_default_image_folder_is_named_by_the_id() {
        let id = Uuid::from_u128(0x3333_3333_4444_4555_8666_7777_7777_7777);
        let base = Path::new("local");
        assert_eq!(
            default_image_dir(base, id),
            base.join("DriveMount")
                .join("ramdisks")
                .join("33333333-4444-4555-8666-777777777777")
        );
        let mut ram = RamProfile::new(64);
        ram.image_dir = Some(PathBuf::from("chosen"));
        assert_eq!(ram.image_dir_or_default(id), Some(PathBuf::from("chosen")));
    }

    /// The reason the id is there: these would otherwise fight over one prefix.
    #[test]
    fn two_names_that_look_the_same_have_different_slugs() {
        let auth = || Protocol::Sftp(SftpProfile::new("example.com", "me", SftpAuth::Agent));
        let (one, two) = (Profile::new("a b", auth()), Profile::new("a-b", auth()));
        assert_ne!(one.slug(), two.slug());
    }
}
