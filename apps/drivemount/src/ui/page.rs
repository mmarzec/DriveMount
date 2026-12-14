// SPDX-License-Identifier: GPL-3.0-or-later

//! What the connection page shows (spec §7.1.1): a profile's settings as text, for reading. It knows
//! nothing of Slint, and holds no text to translate, so all of it can be tested without a window.
//! Secrets are never part of it.

use drivemount_core::profile::{DriveChoice, Persistence, Profile, Protocol, SftpAuth, SmbAuth};
use drivemount_vfs::DriveLetter;

use super::form::jump_text;

/// The port Windows maps SMB shares on.
const SMB_PORT: u16 = 445;

/// How the profile logs in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Login {
    /// A password.
    Password,
    /// A key file, by its path.
    KeyFile(String),
    /// An SSH agent.
    Agent,
    /// Asked for at each mount.
    Ask,
    /// SMB: the signed-in Windows user.
    WindowsUser,
}

/// What only an NFS profile has to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NfsLines {
    pub uid: u32,
    pub gid: u32,
    /// `None` asks the portmapper.
    pub nfs_port: Option<u16>,
    pub mount_port: Option<u16>,
    pub reserved_port: bool,
}

/// What only a RAM disk has to show (spec §7.1.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct RamLines {
    /// Its size limit, in bytes.
    pub size_bytes: u64,
    pub persistence: Persistence,
    /// The chosen folder, or the default one, which is not chosen. Empty if there is neither.
    pub image_folder: String,
    pub image_folder_is_default: bool,
    /// Shown as a network drive instead of a local disk (FR-RAM-09).
    pub network_drive: bool,
}

/// A profile's settings, as the page lists them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Details {
    /// An SMB share: `host` is its server and `remote_path` its UNC path, with the sub-path.
    pub smb: bool,
    /// An NFS export: `host` is its server and `remote_path` the export. It has no user, login or
    /// keep-alive.
    pub nfs: Option<NfsLines>,
    /// A RAM disk: none of the connection's lines count.
    pub ram: Option<RamLines>,
    pub host: String,
    pub port: u16,
    pub user: String,
    pub login: Login,
    pub remote_path: String,
    /// `None` is *Auto*.
    pub drive: Option<DriveLetter>,
    /// `[user@]host[:port]`, empty for none.
    pub jump_host: String,
    pub mount_on_start: bool,
    pub auto_reconnect: bool,
    pub read_only: bool,
    pub cache_secs: u64,
    pub keepalive_secs: u64,
}

impl Details {
    /// What the page says about this profile. For an SMB profile: the server, the account, and the
    /// UNC path with the sub-path; the page leaves out what only SSH has.
    pub(super) fn of(profile: &Profile) -> Self {
        let drive = match profile.drive {
            DriveChoice::Auto => None,
            DriveChoice::Letter(letter) => Some(letter),
        };
        let sftp = match &profile.protocol {
            Protocol::Sftp(sftp) => sftp,
            Protocol::Smb(smb) => {
                return Self {
                    smb: true,
                    nfs: None,
                    ram: None,
                    host: smb.server.clone(),
                    port: SMB_PORT,
                    user: smb.account(),
                    login: match smb.auth {
                        SmbAuth::Password { .. } => Login::Password,
                        SmbAuth::Ask => Login::Ask,
                        SmbAuth::WindowsUser => Login::WindowsUser,
                    },
                    remote_path: smb.unc_with_sub_path(),
                    drive,
                    jump_host: String::new(),
                    mount_on_start: profile.mount_on_start,
                    auto_reconnect: profile.auto_reconnect,
                    read_only: profile.read_only,
                    cache_secs: 0,
                    keepalive_secs: 0,
                };
            }
            Protocol::Ram(ram) => {
                return Self {
                    smb: false,
                    nfs: None,
                    ram: Some(RamLines {
                        size_bytes: ram.size_bytes(),
                        persistence: ram.persistence,
                        image_folder: ram
                            .image_dir_or_default(profile.id)
                            .map(|dir| dir.display().to_string())
                            .unwrap_or_default(),
                        image_folder_is_default: ram.image_dir.is_none(),
                        network_drive: ram.network_drive,
                    }),
                    host: String::new(),
                    port: 0,
                    user: String::new(),
                    login: Login::Ask,
                    remote_path: String::new(),
                    drive,
                    jump_host: String::new(),
                    mount_on_start: profile.mount_on_start,
                    auto_reconnect: false,
                    read_only: false,
                    cache_secs: 0,
                    keepalive_secs: 0,
                };
            }
            Protocol::Nfs(nfs) => {
                return Self {
                    smb: false,
                    ram: None,
                    nfs: Some(NfsLines {
                        uid: nfs.uid,
                        gid: nfs.gid,
                        nfs_port: nfs.nfs_port,
                        mount_port: nfs.mount_port,
                        reserved_port: nfs.reserved_port,
                    }),
                    host: nfs.server.clone(),
                    port: nfs.nfs_port.unwrap_or(0),
                    user: String::new(),
                    login: Login::Ask,
                    remote_path: nfs.export.clone(),
                    drive,
                    jump_host: String::new(),
                    mount_on_start: profile.mount_on_start,
                    auto_reconnect: profile.auto_reconnect,
                    read_only: profile.read_only,
                    cache_secs: nfs.cache_ttl_secs,
                    keepalive_secs: 0,
                };
            }
        };
        Self {
            smb: false,
            nfs: None,
            ram: None,
            host: sftp.host.clone(),
            port: sftp.port,
            user: sftp.username.clone(),
            login: match &sftp.auth {
                SftpAuth::Password { .. } => Login::Password,
                SftpAuth::KeyFile { path, .. } => Login::KeyFile(path.display().to_string()),
                SftpAuth::Agent => Login::Agent,
                SftpAuth::Ask => Login::Ask,
            },
            remote_path: sftp.remote_path.clone(),
            drive,
            jump_host: sftp.jump.as_ref().map(jump_text).unwrap_or_default(),
            mount_on_start: profile.mount_on_start,
            auto_reconnect: profile.auto_reconnect,
            read_only: profile.read_only,
            cache_secs: sftp.cache_ttl_secs,
            keepalive_secs: sftp.keepalive_secs,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use drivemount_core::profile::{JumpAuth, JumpHost, SftpProfile};

    use super::*;

    #[test]
    fn the_page_lists_what_the_profile_holds() {
        let mut sftp = SftpProfile::new(
            "nas",
            "marcin",
            SftpAuth::KeyFile {
                path: PathBuf::from(r"C:\keys\id"),
                remember: true,
            },
        );
        sftp.port = 2222;
        sftp.remote_path = "/srv".to_owned();
        sftp.jump = Some(JumpHost {
            host: "gate".to_owned(),
            port: 22,
            username: Some("j".to_owned()),
            auth: JumpAuth::Agent,
        });
        let mut profile = Profile::new("NAS", Protocol::Sftp(sftp));
        profile.drive = DriveChoice::Letter(DriveLetter::new('X').unwrap());
        profile.read_only = true;

        let details = Details::of(&profile);
        assert!(!details.smb);
        assert_eq!(details.host, "nas");
        assert_eq!(details.port, 2222);
        assert_eq!(details.user, "marcin");
        assert_eq!(details.login, Login::KeyFile(r"C:\keys\id".to_owned()));
        assert_eq!(details.remote_path, "/srv");
        assert_eq!(details.drive, DriveLetter::new('X'));
        assert_eq!(details.jump_host, "j@gate");
        assert!(details.read_only);
    }

    #[test]
    fn auto_and_no_jump_host_have_nothing_to_show() {
        let sftp = SftpProfile::new("h", "u", SftpAuth::Password { remember: true });
        let details = Details::of(&Profile::new("a", Protocol::Sftp(sftp)));
        assert_eq!(details.drive, None);
        assert_eq!(details.jump_host, "");
        assert_eq!(details.login, Login::Password);
    }

    #[test]
    fn an_smb_profile_shows_its_server_account_and_unc_path() {
        use drivemount_core::profile::SmbProfile;

        let mut smb = SmbProfile::new("nas", "media", "marcin", SmbAuth::WindowsUser);
        smb.domain = "CORP".to_owned();
        smb.sub_path = "films".to_owned();
        let details = Details::of(&Profile::new("NAS", Protocol::Smb(smb)));
        assert!(details.smb);
        assert_eq!(details.host, "nas");
        assert_eq!(details.port, 445);
        assert_eq!(details.user, r"CORP\marcin");
        assert_eq!(details.login, Login::WindowsUser);
        assert_eq!(details.remote_path, r"\\nas\media\films");
        assert_eq!(details.jump_host, "");
    }

    #[test]
    fn a_ram_disk_shows_its_size_mode_folder_and_how_it_is_shown() {
        use drivemount_core::profile::RamProfile;

        let mut ram = RamProfile::new(4096);
        ram.persistence = Persistence::Snapshot {
            every_mins: Some(30),
        };
        ram.image_dir = Some(PathBuf::from(r"D:\images"));
        ram.network_drive = true;
        let mut profile = Profile::new("Scratch", Protocol::Ram(ram));
        profile.drive = DriveChoice::Letter(DriveLetter::new('R').unwrap());

        let details = Details::of(&profile);
        assert_eq!(
            details.ram,
            Some(RamLines {
                size_bytes: 4 << 30,
                persistence: Persistence::Snapshot {
                    every_mins: Some(30)
                },
                image_folder: r"D:\images".to_owned(),
                image_folder_is_default: false,
                network_drive: true,
            })
        );
        assert_eq!(details.drive, DriveLetter::new('R'));
        assert!(!details.smb && details.nfs.is_none());

        let default = Profile::new("Default", Protocol::Ram(RamProfile::new(64)));
        let lines = Details::of(&default).ram.unwrap();
        assert!(lines.image_folder_is_default);
        if std::env::var_os("LOCALAPPDATA").is_some() {
            assert!(
                lines.image_folder.ends_with(&default.id.to_string()),
                "{}",
                lines.image_folder
            );
        }
    }

    #[test]
    fn an_nfs_profile_shows_its_server_export_ids_and_ports() {
        use drivemount_core::profile::NfsProfile;

        let mut nfs = NfsProfile::new("nas", "/volume1/data");
        nfs.uid = 1026;
        nfs.mount_port = Some(892);
        nfs.cache_ttl_secs = 0;
        let mut profile = Profile::new("Data", Protocol::Nfs(nfs));
        profile.read_only = true;

        let details = Details::of(&profile);
        assert!(!details.smb);
        assert_eq!(details.host, "nas");
        assert_eq!(details.remote_path, "/volume1/data");
        assert_eq!(details.cache_secs, 0);
        assert!(details.read_only);
        assert_eq!(
            details.nfs,
            Some(NfsLines {
                uid: 1026,
                gid: 1000,
                nfs_port: None,
                mount_port: Some(892),
                reserved_port: true,
            })
        );
    }
}
