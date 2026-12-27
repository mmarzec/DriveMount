// SPDX-License-Identifier: GPL-3.0-or-later

//! From a saved profile to something the manager can mount: SFTP, NFS and RAM disks through WinFsp,
//! SMB through Windows itself, and the system's drive letters. Turning a saved profile into what a connector takes
//! is the only part that does not need Windows.

use std::path::Path;
use std::time::Duration;

use drivemount_core::profile::{
    JumpAuth, NfsProfile as SavedNfs, RamProfile, SftpAuth, SftpProfile as SavedSftp,
};
use drivemount_nfs::{Identity, NfsProfile};
use drivemount_ram::{ImageError, ImageFiles, Replace};
use drivemount_sftp::connector::{AgentSource, Auth, JumpHost, SftpProfile};
use drivemount_vfs::{ConnectError, DriveLetter, MountError, RamImageProblem, Secret, SecretSlot};
use uuid::Uuid;

/// Where a RAM disk's image is (spec §6.5), for a disk that has one (mode 2): its chosen folder, or
/// the default one under `%LOCALAPPDATA%`, which is made when first needed. `None` for a disk that
/// keeps nothing, or with neither a chosen folder nor `LOCALAPPDATA`. `replace` moves a finished
/// save into place.
#[must_use]
pub fn ram_image_files(id: Uuid, ram: &RamProfile, replace: Replace) -> Option<ImageFiles> {
    if !ram.persistence.has_image() {
        return None;
    }
    let folder = ram.image_dir_or_default(id)?;
    Some(ImageFiles::new(folder, ram.image_dir.is_none(), id).with_replace(replace))
}

/// What a mount that could not load the image in `files` of the disk on `letter` fails with (FR-RAM-07, spec
/// §7.8): E-RAM-IMAGE, E-RAM-FULL, or E-INTERNAL when the disk could not be read at all, which is
/// no reason to offer *Mount empty*.
#[must_use]
pub fn ram_load_error(letter: DriveLetter, files: &ImageFiles, error: ImageError) -> MountError {
    let image = |problem| MountError::RamImage {
        letter,
        problem,
        image: files.image(),
    };
    match error {
        ImageError::Damaged(reason) => {
            tracing::warn!(%letter, %reason, "the RAM disk's image is damaged");
            image(RamImageProblem::Damaged)
        }
        ImageError::Newer { version, flags } => {
            tracing::warn!(%letter, version, flags, "the RAM disk's image is newer than this DriveMount");
            image(RamImageProblem::Newer)
        }
        ImageError::FolderMissing(_) => image(RamImageProblem::FolderMissing),
        ImageError::TooBig { needs, capacity } => MountError::RamFull {
            letter,
            needs,
            size: capacity,
        },
        ImageError::Cancelled => MountError::Connect(ConnectError::Cancelled),
        ImageError::Io(error) => MountError::Other(format!("reading the image: {error}")),
    }
}

/// The most dispatcher threads a drive gets (spec §6.1).
const MOST_THREADS: u32 = 8;

/// A RAM disk's size in bytes, from its profile's MiB.
#[must_use]
pub const fn ram_capacity(size_mib: u64) -> u64 {
    size_mib.saturating_mul(1024 * 1024)
}

/// What an NFS connection needs, from what a profile says (FR-NFS-01). AUTH_SYS has no secret, and
/// the profile's cache TTL is also how long a path's file handle is trusted (spec §5.10).
#[must_use]
pub fn nfs_profile(saved: &SavedNfs, timeout: Duration) -> NfsProfile {
    NfsProfile {
        host: saved.server.clone(),
        export: saved.export.clone(),
        identity: Identity {
            uid: saved.uid,
            gid: saved.gid,
        },
        mount_port: saved.mount_port,
        nfs_port: saved.nfs_port,
        reserved_port: saved.reserved_port,
        timeout,
        handle_ttl: Duration::from_secs(saved.cache_ttl_secs),
    }
}

/// What a connection needs, from what a profile says. `secret` gives a stored or typed secret: a
/// profile only says whether it should have one, and a slot it has no use for is not asked for.
pub fn sftp_profile(
    saved: &SavedSftp,
    known_hosts: &Path,
    timeout: Duration,
    mut secret: impl FnMut(SecretSlot) -> Option<Secret<String>>,
) -> SftpProfile {
    let auth = match &saved.auth {
        SftpAuth::Password { .. } => Auth::Password(secret(SecretSlot::Password)),
        SftpAuth::KeyFile { path, .. } => Auth::KeyFile {
            path: path.clone(),
            passphrase: secret(SecretSlot::Passphrase),
        },
        SftpAuth::Agent => Auth::Agent(AgentSource::System),
        SftpAuth::Ask => Auth::Ask,
    };
    let jump = saved.jump.as_ref().map(|jump| JumpHost {
        host: jump.host.clone(),
        port: jump.port,
        // None is the profile's own user, as with `ssh -J`.
        user: jump
            .username
            .clone()
            .unwrap_or_else(|| saved.username.clone()),
        auth: match &jump.auth {
            JumpAuth::Agent => Auth::Agent(AgentSource::System),
            JumpAuth::KeyFile { path } => Auth::KeyFile {
                path: path.clone(),
                passphrase: None,
            },
            JumpAuth::Password => Auth::Password(secret(SecretSlot::JumpPassword)),
        },
    });
    SftpProfile {
        host: saved.host.clone(),
        port: saved.port,
        user: saved.username.clone(),
        auth,
        remote_path: saved.remote_path.clone(),
        keepalive_secs: saved.keepalive_secs,
        timeout,
        known_hosts: known_hosts.to_owned(),
        jump,
    }
}

/// Where what the connector remembers for the server goes: `take_remembered` says only that it is one
/// secret, and which one follows from the method.
#[must_use]
pub const fn own_slot(auth: &SftpAuth) -> Option<SecretSlot> {
    match auth {
        SftpAuth::Password { .. } => Some(SecretSlot::Password),
        SftpAuth::KeyFile { .. } => Some(SecretSlot::Passphrase),
        SftpAuth::Agent | SftpAuth::Ask => None,
    }
}

/// `winfsp_threads` as WinFsp takes it: in the file, 0 is the number of cores (spec §6.1), and to
/// WinFsp it would mean its own default.
#[must_use]
pub fn dispatcher_threads(setting: u32, cores: Option<u32>) -> u32 {
    let threads = if setting == 0 {
        cores.unwrap_or(MOST_THREADS)
    } else {
        setting
    };
    threads.min(MOST_THREADS)
}

#[cfg(windows)]
pub use self::windows::{
    DriveFactory, SystemDriveLetters, SystemRamDisks, default_known_hosts, smb_target,
};

#[cfg(windows)]
mod windows {
    use std::env;
    use std::io;
    use std::ops::ControlFlow;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, OnceLock, PoisonError};
    use std::thread;
    use std::time::{Duration, Instant, SystemTime};

    use drivemount_core::config::Settings;
    use drivemount_core::manager::{BackendFactory, DriveLetters, RamDisks};
    use drivemount_core::profile::{
        Persistence, Profile, Protocol, RamProfile, SmbAuth as SavedSmbAuth, SmbProfile,
    };
    use drivemount_nfs::{NfsConnector, NfsOptions};
    use drivemount_ram::{
        ImageFiles, Loaded, RamConnector, RamFs, Saver, Saving, Timer, save_reason,
    };
    use drivemount_sftp::connector::SftpConnector;
    use drivemount_smb::{SmbAuth, SmbBackend, SmbTarget};
    use drivemount_vfs::{
        ConnectError, Connector, DriveLetter, Health, MountBackend, MountError, Prompter,
        RamStatus, RemoteFs, Secret, SecretSlot, SecretStore, async_trait,
    };
    use drivemount_win::drives::is_letter_free;
    use drivemount_win::files;
    use drivemount_winfsp::{Caching, VolumeConfig, WinFspBackend};
    use tokio::sync::watch;
    use uuid::Uuid;

    use super::{
        dispatcher_threads, nfs_profile, own_slot, ram_capacity, ram_image_files, ram_load_error,
        sftp_profile,
    };

    /// The drive WinFsp shows for a server's profile: its name, its file system's, and its cache.
    fn volume_config(
        profile: &Profile,
        settings: &Settings,
        file_system_name: &str,
        cache_ttl_secs: u64,
    ) -> VolumeConfig {
        let cores = thread::available_parallelism()
            .ok()
            .and_then(|cores| u32::try_from(cores.get()).ok());
        VolumeConfig {
            slug: profile.slug(),
            network_drive: true,
            label: profile.name.clone(),
            file_system_name: file_system_name.to_owned(),
            op_timeout: Duration::from_secs(settings.op_timeout_secs),
            caching: Caching::Server {
                ttl: Duration::from_secs(cache_ttl_secs),
            },
            threads: dispatcher_threads(settings.winfsp_threads, cores),
            read_only: profile.read_only,
        }
    }

    /// A RAM disk's drive (spec §5.11): a local disk unless *Show as network drive* is on (OD-7),
    /// with none of a server's caches and WinFsp's kernel cache on.
    fn ram_volume_config(profile: &Profile, ram: &RamProfile, settings: &Settings) -> VolumeConfig {
        VolumeConfig {
            network_drive: ram.network_drive,
            caching: Caching::Local,
            ..volume_config(profile, settings, "DM-RAM", 0)
        }
    }

    /// What Windows is to map for an SMB profile. `secret` gives a stored or typed password, and is
    /// only asked for with *Password*.
    pub fn smb_target(
        saved: &SmbProfile,
        secret: impl FnOnce(SecretSlot) -> Option<Secret<String>>,
    ) -> SmbTarget {
        SmbTarget {
            server: saved.server.clone(),
            share: saved.share.clone(),
            domain: saved.domain.clone(),
            user: saved.username.clone(),
            auth: match saved.auth {
                SavedSmbAuth::Password { .. } => SmbAuth::Password(secret(SecretSlot::Password)),
                SavedSmbAuth::Ask => SmbAuth::Ask,
                SavedSmbAuth::WindowsUser => SmbAuth::WindowsUser,
            },
        }
    }

    /// `%USERPROFILE%\.ssh\known_hosts` (spec §6.3). `None` if `USERPROFILE` is not set.
    #[must_use]
    pub fn default_known_hosts() -> Option<PathBuf> {
        let home = env::var_os("USERPROFILE").filter(|home| !home.is_empty())?;
        Some(PathBuf::from(home).join(".ssh").join("known_hosts"))
    }

    /// What *Test connection* says for a RAM disk, which the form does not offer (FR-RAM-01).
    const RAM_UNTESTED: &str = "a RAM disk has no connection to test";

    /// FR-MNT-03's definition of a free letter.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SystemDriveLetters;

    impl DriveLetters for SystemDriveLetters {
        fn is_free(&self, letter: DriveLetter) -> io::Result<bool> {
            is_letter_free(letter)
        }
    }

    /// What Windows says about RAM disks.
    #[derive(Debug, Clone, Copy, Default)]
    pub struct SystemRamDisks;

    impl RamDisks for SystemRamDisks {
        fn physical_memory(&self) -> Option<u64> {
            drivemount_win::memory::physical()
        }

        /// From the image's header and tree, for a disk that has one (FR-RAM-11). An image that
        /// cannot be read holds nothing as far as Save is concerned; mounting it says what is
        /// wrong.
        fn image_used(&self, profile: &Profile) -> Option<u64> {
            let Protocol::Ram(ram) = &profile.protocol else {
                return None;
            };
            let files = ram_image_files(profile.id, ram, files::replace)?;
            match files.info() {
                Ok(info) => info.map(|info| info.used),
                Err(error) => {
                    tracing::info!(id = %profile.id, %error, "could not read what the image holds");
                    None
                }
            }
        }

        /// With `MoveFileExW`, which copies to another volume when it has to (FR-RAM-11).
        fn move_image(&self, old: &Profile, new: &Profile) -> io::Result<()> {
            let (Protocol::Ram(was), Protocol::Ram(now)) = (&old.protocol, &new.protocol) else {
                return Ok(());
            };
            let (Some(from), Some(to)) = (
                ram_image_files(old.id, was, files::replace),
                ram_image_files(new.id, now, files::replace),
            ) else {
                return Ok(());
            };
            from.move_to(&to, files::move_to)?;
            tracing::info!(id = %new.id, from = %from.folder().display(), to = %to.folder().display(), "moved the RAM disk's image");
            Ok(())
        }

        /// In the folder the profile names, whatever its mode: one switched to *None* may have
        /// kept an image before (FR-PROF-07).
        fn delete_images(&self, profile: &Profile) -> io::Result<()> {
            let Protocol::Ram(ram) = &profile.protocol else {
                return Ok(());
            };
            let Some(folder) = ram.image_dir_or_default(profile.id) else {
                return Ok(());
            };
            let files = ImageFiles::new(folder, ram.image_dir.is_none(), profile.id);
            files.delete_all()?;
            tracing::info!(id = %profile.id, folder = %files.folder().display(), "deleted the RAM disk's image files");
            Ok(())
        }
    }

    /// Makes SFTP and NFS drives through WinFsp, and SMB drives through Windows.
    pub struct DriveFactory {
        secrets: Arc<dyn SecretStore>,
        known_hosts: PathBuf,
    }

    impl DriveFactory {
        /// A factory that reads what is remembered from `secrets`, and checks host keys against
        /// `known_hosts`.
        #[must_use]
        pub fn new(secrets: Arc<dyn SecretStore>, known_hosts: PathBuf) -> Self {
            Self {
                secrets,
                known_hosts,
            }
        }

        /// A secret that cannot be read costs a question, not the mount.
        fn stored(&self, profile: Uuid, slot: SecretSlot) -> Option<Secret<String>> {
            self.secrets
                .load(profile, slot)
                .inspect_err(|error| {
                    tracing::warn!(%profile, ?slot, %error, "could not read a remembered secret");
                })
                .ok()
                .flatten()
        }
    }

    #[async_trait]
    impl BackendFactory for DriveFactory {
        fn create(
            &self,
            profile: &Profile,
            settings: &Settings,
        ) -> Result<Box<dyn MountBackend>, MountError> {
            let sftp = match &profile.protocol {
                Protocol::Sftp(sftp) => sftp,
                // Needs no WinFsp (FR-SMB-08).
                Protocol::Smb(smb) => {
                    let target = smb_target(smb, |slot| self.stored(profile.id, slot));
                    return Ok(Box::new(SmbBackend::new(target)));
                }
                // One connector for the whole mount: a reconnect gives back the file system it
                // handed out, so open files carry on (FR-NFS-04).
                Protocol::Nfs(nfs) => {
                    let timeout = Duration::from_secs(settings.op_timeout_secs);
                    let connector = NfsConnector::new(
                        nfs_profile(nfs, timeout),
                        NfsOptions::DEFAULT_CONNECTIONS,
                    );
                    let config = volume_config(profile, settings, "DM-NFS", nfs.cache_ttl_secs);
                    return Ok(Box::new(WinFspBackend::new(connector, config)));
                }
                Protocol::Ram(ram) => {
                    let image = ram_image_files(profile.id, ram, files::replace);
                    if ram.persistence.has_image() && image.is_none() {
                        return Err(MountError::Other(
                            "LOCALAPPDATA is not set, so the image has no folder".to_owned(),
                        ));
                    }
                    let connector = RamConnector::new(ram_capacity(ram.size_mib));
                    let config = ram_volume_config(profile, ram, settings);
                    let every = match ram.persistence {
                        Persistence::Snapshot {
                            every_mins: Some(mins),
                        } => Some(Duration::from_secs(u64::from(mins) * 60)),
                        _ => None,
                    };
                    return Ok(Box::new(RamDrive {
                        drive: WinFspBackend::new(connector.clone(), config),
                        connector,
                        image,
                        status: watch::Sender::new(RamStatus::default()),
                        saver: OnceLock::new(),
                        every,
                        timer: Mutex::new(None),
                        letter: Mutex::new(None),
                    }));
                }
            };
            let timeout = Duration::from_secs(settings.op_timeout_secs);
            let connection = sftp_profile(sftp, &self.known_hosts, timeout, |slot| {
                self.stored(profile.id, slot)
            });
            // One connector for the whole mount: what it remembers is what makes a reconnect ask
            // nothing, and it goes when the backend does (NFR-SEC-03).
            let connector = Arc::new(SftpConnector::new(connection));
            let config = volume_config(profile, settings, "DM-SFTP", sftp.cache_ttl_secs);
            Ok(Box::new(SftpDrive {
                drive: WinFspBackend::new(SharedConnector(Arc::clone(&connector)), config),
                connector,
                own_slot: own_slot(&sftp.auth),
            }))
        }

        async fn test(
            &self,
            profile: &Profile,
            settings: &Settings,
            typed: Vec<(SecretSlot, Secret<String>)>,
            prompter: &dyn Prompter,
        ) -> Result<Duration, ConnectError> {
            let mut typed = typed;
            let sftp = match &profile.protocol {
                Protocol::Sftp(sftp) => sftp,
                Protocol::Smb(smb) => {
                    let target = smb_target(smb, |slot| {
                        let from_the_dialog = typed.iter().position(|(typed, _)| *typed == slot);
                        match from_the_dialog {
                            Some(position) => Some(typed.swap_remove(position).1),
                            None => self.stored(profile.id, slot),
                        }
                    });
                    return SmbBackend::new(target).test(&smb.sub_path, prompter).await;
                }
                // MOUNT gives the export's root, and FSINFO is the first call on it, so a
                // connection that works has passed E-NFS-ACCESS's checks (FR-NFS-05).
                Protocol::Nfs(nfs) => {
                    let timeout = Duration::from_secs(settings.op_timeout_secs);
                    let connector = NfsConnector::new(nfs_profile(nfs, timeout), 1);
                    let _fs = connector.connect(prompter).await?;
                    return connector.probe().await;
                }
                // A RAM disk has nothing to test (FR-RAM-01).
                Protocol::Ram(_) => return Err(ConnectError::Other(RAM_UNTESTED.to_owned())),
            };
            let timeout = Duration::from_secs(settings.op_timeout_secs);
            let connection = sftp_profile(sftp, &self.known_hosts, timeout, |slot| {
                let from_the_dialog = typed.iter().position(|(typed, _)| *typed == slot);
                match from_the_dialog {
                    Some(position) => Some(typed.swap_remove(position).1),
                    None => self.stored(profile.id, slot),
                }
            });
            // Connecting checks that the remote path is there and is a folder (FR-PROF-06).
            let connector = SftpConnector::new(connection);
            let _fs = connector.connect(prompter).await?;
            connector.probe().await
        }
    }

    /// Lets the factory's drive and its `take_remembered` share one connector.
    struct SharedConnector(Arc<SftpConnector>);

    #[async_trait]
    impl Connector for SharedConnector {
        async fn connect(
            &self,
            prompter: &dyn Prompter,
        ) -> Result<Arc<dyn RemoteFs>, ConnectError> {
            self.0.connect(prompter).await
        }

        async fn probe(&self) -> Result<Duration, ConnectError> {
            self.0.probe().await
        }

        async fn session_ended(&self) {
            self.0.session_ended().await;
        }
    }

    /// A RAM disk's drive, and what it holds (FR-RAM-04). It has no connection to lose: its health
    /// stays `Ok`, and there is nothing to reconnect (FR-RAM-12). Its memory goes when the manager
    /// drops it, after the unmount (FR-RAM-10).
    struct RamDrive {
        drive: WinFspBackend<RamConnector>,
        /// The drive's, shared: the loaded image is installed into it before the drive starts.
        connector: RamConnector,
        /// Where its image is: `Some` for a disk that has one (mode 2).
        image: Option<ImageFiles>,
        status: watch::Sender<RamStatus>,
        /// What saves the image, once it is loaded: `Some` from the first mount of a disk that
        /// has one.
        saver: OnceLock<Arc<Saver>>,
        /// How often the timer saves, if it is on (FR-RAM-03).
        every: Option<Duration>,
        /// The timer, while the drive is up.
        timer: Mutex<Option<Timer>>,
        /// The drive's letter while it is up, for E-RAM-SAVE.
        letter: Mutex<Option<DriveLetter>>,
    }

    impl RamDrive {
        /// Reads the image, if the disk has one, on a blocking thread, with `status` saying how far
        /// it has got (FR-RAM-07). Dropping the future stops the reading at its next page, and the
        /// image is never changed. `None` when there is no image: the disk starts empty.
        async fn load(&self, letter: DriveLetter) -> Result<Option<Loaded>, MountError> {
            /// Tells the reading to stop when the mount is dropped, as by *Cancel*.
            struct StopOnDrop(Arc<AtomicBool>);
            impl Drop for StopOnDrop {
                fn drop(&mut self) {
                    self.0.store(true, Ordering::Relaxed);
                }
            }

            let Some(files) = self.image.clone() else {
                return Ok(None);
            };
            let shown = files.clone();
            let stop = Arc::new(AtomicBool::new(false));
            let _stop_on_drop = StopOnDrop(Arc::clone(&stop));
            let status = self.status.clone();
            let capacity = self.connector.capacity();
            let started = Instant::now();
            status.send_modify(|status| status.loading = Some(0));
            let read = tokio::task::spawn_blocking(move || {
                let mut shown = 0;
                files.load(capacity, |progress| {
                    if stop.load(Ordering::Relaxed) {
                        return ControlFlow::Break(());
                    }
                    let percent = progress.percent();
                    if percent != shown {
                        shown = percent;
                        status.send_modify(|status| status.loading = Some(percent));
                    }
                    ControlFlow::Continue(())
                })
            })
            .await;
            self.status.send_modify(|status| status.loading = None);
            let loaded = read
                .map_err(|error| MountError::Other(format!("loading the image: {error}")))?
                .map_err(|error| ram_load_error(letter, &shown, error))?;
            if let Some(loaded) = &loaded {
                tracing::info!(
                    generation = loaded.header.generation,
                    bytes = loaded.header.data_bytes,
                    took = ?started.elapsed(),
                    "loaded the RAM disk's image"
                );
            }
            Ok(loaded)
        }
    }

    /// Passes on what `fs` holds to the drive's status, until the file system goes.
    fn follow(fs: &RamFs, to: watch::Sender<RamStatus>) {
        let mut from = fs.status();
        let holds_data = from.borrow_and_update().holds_data;
        to.send_if_modified(|status| {
            std::mem::replace(&mut status.holds_data, holds_data) != holds_data
        });
        tokio::spawn(async move {
            while from.changed().await.is_ok() {
                let holds_data = from.borrow_and_update().holds_data;
                to.send_if_modified(|status| {
                    std::mem::replace(&mut status.holds_data, holds_data) != holds_data
                });
            }
        });
    }

    impl RamDrive {
        fn start_timer(&self) {
            if let (Some(saver), Some(every)) = (self.saver.get(), self.every) {
                let timer = Saver::every(Arc::clone(saver), every);
                *self.timer.lock().unwrap_or_else(PoisonError::into_inner) = Some(timer);
            }
        }

        /// Stops the timer; a save it has under way runs to its end, and the next waits for it.
        fn stop_timer(&self) {
            self.timer
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take();
        }

        fn save_failed(&self, error: &io::Error) -> MountError {
            let letter = *self.letter.lock().unwrap_or_else(PoisonError::into_inner);
            match letter {
                Some(letter) => MountError::SaveFailed {
                    letter,
                    reason: save_reason(error),
                },
                None => MountError::Other(format!("saving the image: {error}")),
            }
        }

        /// Stops the drive. That writes out Windows' cache itself, and after it the letter may be
        /// another drive's, so no save flushes it any more.
        async fn stop_drive(&self) -> Result<(), MountError> {
            if let Some(saver) = self.saver.get() {
                saver.flush_first(None);
            }
            self.drive.unmount().await
        }

        /// Stops the drive, then saves what changed while the last save was writing: the drive
        /// was up until then. If that fails, the image of the save before stays (FR-RAM-06).
        async fn stop_and_save_the_rest(&self) -> Result<(), MountError> {
            let stopped = self.stop_drive().await;
            if stopped.is_ok()
                && let Some(saver) = self.saver.get()
                && let Err(error) = saver.save(Saving::IfChanged).await
            {
                tracing::warn!(%error, "what changed during the last save could not be saved");
            }
            stopped
        }
    }

    #[async_trait]
    impl MountBackend for RamDrive {
        /// Loads the image first, if the disk has one, and only then starts the drive, so that it
        /// appears whole. A second call, after the letter was taken, loads nothing again. The
        /// timer starts once the drive is up.
        async fn mount(
            &self,
            letter: DriveLetter,
            prompter: &dyn Prompter,
        ) -> Result<(), MountError> {
            if !self.connector.has_fs() {
                let (fs, header) = match self.load(letter).await? {
                    Some(loaded) => (Arc::new(loaded.fs), Some(loaded.header)),
                    None => (Arc::new(RamFs::new(self.connector.capacity())), None),
                };
                follow(&fs, self.status.clone());
                if let Some(files) = &self.image {
                    let saver = Saver::new(
                        files.clone(),
                        Arc::clone(&fs),
                        self.status.clone(),
                        header.as_ref(),
                    );
                    let _ = self.saver.set(Arc::new(saver));
                }
                // Nothing else installs one, and nothing connects before the drive starts.
                let _ = self.connector.install(fs);
            }
            self.drive.mount(letter, prompter).await?;
            *self.letter.lock().unwrap_or_else(PoisonError::into_inner) = Some(letter);
            if let Some(saver) = self.saver.get() {
                saver.flush_first(Some(Arc::new(move || files::flush_drive(letter))));
            }
            self.start_timer();
            Ok(())
        }

        /// Saves the image first if anything changed (FR-RAM-05). If that fails the drive stays
        /// up, with its timer, for the user to be asked (FR-RAM-06).
        async fn unmount(&self) -> Result<(), MountError> {
            self.stop_timer();
            if let Some(saver) = self.saver.get()
                && let Err(error) = saver.save(Saving::IfChanged).await
            {
                self.start_timer();
                return Err(self.save_failed(&error));
            }
            self.stop_and_save_the_rest().await
        }

        /// Quit, sign-out and shutdown: the save runs to its end, however long it takes (OD-9),
        /// and a failure is only logged: the previous image stays (FR-RAM-06).
        async fn unmount_forced(&self) -> Result<(), MountError> {
            self.stop_timer();
            if let Some(saver) = self.saver.get()
                && let Err(error) = saver.save(Saving::IfChanged).await
            {
                tracing::warn!(%error, "the RAM disk's image could not be saved, so the previous one stays");
                return self.stop_drive().await;
            }
            self.stop_and_save_the_rest().await
        }

        async fn unmount_without_saving(&self) -> Result<(), MountError> {
            self.stop_timer();
            self.stop_drive().await
        }

        async fn save_now(&self) -> Result<SystemTime, MountError> {
            let saver = self.saver.get().ok_or(MountError::NotSupported)?;
            match saver.save(Saving::Always).await {
                Ok(Some(saved_at)) => Ok(saved_at),
                Ok(None) => Err(MountError::Other("Save now saved nothing".to_owned())),
                Err(error) => Err(self.save_failed(&error)),
            }
        }

        /// Never asked for, as the health never says `Lost`.
        async fn reconnect(&self, _prompter: &dyn Prompter) -> Result<(), MountError> {
            Ok(())
        }

        fn health(&self) -> watch::Receiver<Health> {
            self.drive.health()
        }

        fn ram_status(&self) -> Option<watch::Receiver<RamStatus>> {
            Some(self.status.subscribe())
        }
    }

    /// A WinFsp drive, and the connector that knows what the user asked to remember.
    struct SftpDrive {
        drive: WinFspBackend<SharedConnector>,
        connector: Arc<SftpConnector>,
        own_slot: Option<SecretSlot>,
    }

    #[async_trait]
    impl MountBackend for SftpDrive {
        async fn mount(
            &self,
            letter: DriveLetter,
            prompter: &dyn Prompter,
        ) -> Result<(), MountError> {
            self.drive.mount(letter, prompter).await
        }

        async fn unmount(&self) -> Result<(), MountError> {
            self.drive.unmount().await
        }

        async fn reconnect(&self, prompter: &dyn Prompter) -> Result<(), MountError> {
            self.drive.reconnect(prompter).await
        }

        fn health(&self) -> watch::Receiver<Health> {
            self.drive.health()
        }

        async fn check_connection(&self) {
            self.drive.check_connection().await;
        }

        fn take_remembered(&self) -> Vec<(SecretSlot, Secret<String>)> {
            let own = self
                .own_slot
                .and_then(|slot| Some((slot, self.connector.take_remembered()?)));
            let jump = self.connector.take_remembered_jump();
            let jump = jump.map(|secret| (SecretSlot::JumpPassword, secret));
            own.into_iter().chain(jump).collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use drivemount_core::profile::JumpHost as SavedJump;

    use super::*;

    fn moved(_: &Path, _: &Path) -> std::io::Result<()> {
        Ok(())
    }

    /// Spec §6.5: only a disk that keeps its image has image files, in the folder it chose or the
    /// default one, which is made when first needed.
    #[test]
    fn a_disk_that_keeps_an_image_has_its_files_in_its_folder() {
        let id = Uuid::from_u128(7);
        let mut ram = RamProfile::new(64);
        assert!(ram_image_files(id, &ram, moved).is_none(), "mode None");

        ram.persistence = drivemount_core::profile::Persistence::Snapshot { every_mins: None };
        ram.image_dir = Some(PathBuf::from(r"E:\images"));
        let chosen = ram_image_files(id, &ram, moved).unwrap();
        assert_eq!(chosen.folder(), Path::new(r"E:\images"));
        assert_eq!(
            chosen.image(),
            Path::new(r"E:\images").join(format!("{id}.dmram"))
        );

        ram.image_dir = None;
        if let Some(default) = ram_image_files(id, &ram, moved) {
            assert!(
                default
                    .folder()
                    .ends_with(format!(r"DriveMount\ramdisks\{id}"))
            );
        }
    }

    /// Spec §7.8: each failure to load is the error it shows as; one the disk could not even read
    /// is no reason to offer *Mount empty*.
    #[test]
    fn a_failed_load_is_e_ram_image_or_e_ram_full() {
        let letter = DriveLetter::new('R').unwrap();
        let files = ImageFiles::new(PathBuf::from(r"E:\images"), false, "id");
        let image = |problem| MountError::RamImage {
            letter,
            problem,
            image: Path::new(r"E:\images").join("id.dmram"),
        };
        let cases = [
            (
                ImageError::Damaged("cut".to_owned()),
                image(RamImageProblem::Damaged),
            ),
            (
                ImageError::Newer {
                    version: 2,
                    flags: 0,
                },
                image(RamImageProblem::Newer),
            ),
            (
                ImageError::FolderMissing(PathBuf::from(r"E:\images")),
                image(RamImageProblem::FolderMissing),
            ),
            (
                ImageError::TooBig {
                    needs: 10,
                    capacity: 5,
                },
                MountError::RamFull {
                    letter,
                    needs: 10,
                    size: 5,
                },
            ),
            (
                ImageError::Cancelled,
                MountError::Connect(ConnectError::Cancelled),
            ),
        ];
        for (error, expected) in cases {
            assert_eq!(ram_load_error(letter, &files, error), expected);
        }
        let unreadable = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        assert!(matches!(
            ram_load_error(letter, &files, ImageError::Io(unreadable)),
            MountError::Other(_)
        ));
    }

    fn saved(auth: SftpAuth) -> SavedSftp {
        let mut saved = SavedSftp::new("example.com", "deploy", auth);
        saved.port = 2222;
        saved.remote_path = "/var/www".to_owned();
        saved.keepalive_secs = 30;
        saved
    }

    fn converted(saved: &SavedSftp, stored: &[SecretSlot]) -> (SftpProfile, Vec<SecretSlot>) {
        let mut asked = Vec::new();
        let profile = sftp_profile(
            saved,
            Path::new("known_hosts"),
            Duration::from_secs(15),
            |slot| {
                asked.push(slot);
                stored
                    .contains(&slot)
                    .then(|| Secret::new(format!("{slot:?}")))
            },
        );
        (profile, asked)
    }

    fn secret_of(secret: Option<&Secret<String>>) -> Option<&str> {
        secret.map(|secret| secret.expose_secret().as_str())
    }

    #[test]
    fn the_fields_carry_over() {
        let (profile, _) = converted(&saved(SftpAuth::Agent), &[]);
        assert_eq!(profile.host, "example.com");
        assert_eq!(profile.port, 2222);
        assert_eq!(profile.user, "deploy");
        assert_eq!(profile.remote_path, "/var/www");
        assert_eq!(profile.keepalive_secs, 30);
        assert_eq!(profile.timeout, Duration::from_secs(15));
        assert_eq!(profile.known_hosts, Path::new("known_hosts"));
        assert!(profile.jump.is_none());
    }

    #[test]
    fn a_stored_password_is_handed_over_and_a_missing_one_means_asking() {
        let password = SftpAuth::Password { remember: true };
        let (with, asked) = converted(&saved(password.clone()), &[SecretSlot::Password]);
        let Auth::Password(given) = with.auth else {
            panic!("not a password");
        };
        assert_eq!(secret_of(given.as_ref()), Some("Password"));
        assert_eq!(asked, [SecretSlot::Password]);

        let (without, _) = converted(&saved(password), &[]);
        assert!(matches!(without.auth, Auth::Password(None)));
    }

    #[test]
    fn a_stored_passphrase_goes_with_the_key_file() {
        let path = PathBuf::from("id_ed25519");
        let auth = SftpAuth::KeyFile {
            path: path.clone(),
            remember: true,
        };
        let (profile, asked) = converted(&saved(auth), &[SecretSlot::Passphrase]);
        let Auth::KeyFile {
            path: given_path,
            passphrase,
        } = profile.auth
        else {
            panic!("not a key file");
        };
        assert_eq!(given_path, path);
        assert_eq!(secret_of(passphrase.as_ref()), Some("Passphrase"));
        assert_eq!(asked, [SecretSlot::Passphrase]);
    }

    /// FR-SSH-05: nothing is even looked for.
    #[test]
    fn agent_and_ask_look_for_no_secret() {
        let (agent, asked) = converted(&saved(SftpAuth::Agent), &SecretSlot::ALL);
        assert!(matches!(agent.auth, Auth::Agent(AgentSource::System)));
        assert!(asked.is_empty());

        let (ask, asked) = converted(&saved(SftpAuth::Ask), &SecretSlot::ALL);
        assert!(matches!(ask.auth, Auth::Ask));
        assert!(asked.is_empty());
    }

    fn with_jump(username: Option<&str>, auth: JumpAuth) -> SavedSftp {
        let mut saved = saved(SftpAuth::Agent);
        saved.jump = Some(SavedJump {
            host: "bastion".to_owned(),
            port: 2228,
            username: username.map(str::to_owned),
            auth,
        });
        saved
    }

    #[test]
    fn a_jump_host_without_a_user_takes_the_profiles() {
        let (profile, _) = converted(&with_jump(None, JumpAuth::Agent), &[]);
        let jump = profile.jump.unwrap();
        assert_eq!(jump.host, "bastion");
        assert_eq!(jump.port, 2228);
        assert_eq!(jump.user, "deploy");

        let (profile, _) = converted(&with_jump(Some("hop"), JumpAuth::Agent), &[]);
        assert_eq!(profile.jump.unwrap().user, "hop");
    }

    #[test]
    fn a_jump_password_comes_from_its_own_slot() {
        let stored = [SecretSlot::JumpPassword];
        let (profile, asked) = converted(&with_jump(None, JumpAuth::Password), &stored);
        let Auth::Password(given) = profile.jump.unwrap().auth else {
            panic!("not a password");
        };
        assert_eq!(secret_of(given.as_ref()), Some("JumpPassword"));
        assert_eq!(asked, [SecretSlot::JumpPassword]);
    }

    /// NFR-SEC-01 has no target for it.
    #[test]
    fn a_jump_key_has_no_stored_passphrase() {
        let path = PathBuf::from("bastion_key");
        let auth = JumpAuth::KeyFile { path: path.clone() };
        let (profile, asked) = converted(&with_jump(None, auth), &SecretSlot::ALL);
        let Auth::KeyFile {
            path: given_path,
            passphrase,
        } = profile.jump.unwrap().auth
        else {
            panic!("not a key file");
        };
        assert_eq!(given_path, path);
        assert!(passphrase.is_none());
        assert!(asked.is_empty());
    }

    #[test]
    fn what_is_remembered_goes_by_the_method() {
        let password = SftpAuth::Password { remember: false };
        assert_eq!(own_slot(&password), Some(SecretSlot::Password));
        let key = SftpAuth::KeyFile {
            path: PathBuf::from("key"),
            remember: false,
        };
        assert_eq!(own_slot(&key), Some(SecretSlot::Passphrase));
        assert_eq!(own_slot(&SftpAuth::Agent), None);
        assert_eq!(own_slot(&SftpAuth::Ask), None);
    }

    #[test]
    fn threads_are_the_setting_or_the_cores_and_never_over_eight() {
        assert_eq!(dispatcher_threads(0, Some(4)), 4);
        assert_eq!(dispatcher_threads(0, Some(16)), 8);
        assert_eq!(dispatcher_threads(0, None), 8);
        assert_eq!(dispatcher_threads(2, Some(16)), 2);
        assert_eq!(dispatcher_threads(32, Some(16)), 8);
    }

    #[test]
    fn an_nfs_profile_carries_over_with_its_cache_as_the_handle_ttl() {
        let mut saved = SavedNfs::new("nas", "/volume1/data");
        saved.uid = 1026;
        saved.gid = 100;
        saved.nfs_port = Some(2049);
        saved.reserved_port = false;
        saved.cache_ttl_secs = 10;

        let profile = nfs_profile(&saved, Duration::from_secs(15));

        assert_eq!(profile.host, "nas");
        assert_eq!(profile.export, "/volume1/data");
        assert_eq!(
            profile.identity,
            Identity {
                uid: 1026,
                gid: 100
            }
        );
        assert_eq!(profile.nfs_port, Some(2049));
        assert_eq!(profile.mount_port, None);
        assert!(!profile.reserved_port);
        assert_eq!(profile.timeout, Duration::from_secs(15));
        assert_eq!(profile.handle_ttl, Duration::from_secs(10));
    }
}

#[cfg(all(test, windows))]
mod smb_tests {
    use drivemount_core::profile::{SmbAuth as SavedSmbAuth, SmbProfile};
    use drivemount_smb::SmbAuth;
    use drivemount_vfs::{Secret, SecretSlot};

    use super::smb_target;

    fn saved(auth: SavedSmbAuth) -> SmbProfile {
        let mut smb = SmbProfile::new("nas", "media", "anna", auth);
        smb.domain = "CORP".to_owned();
        smb.sub_path = "films".to_owned();
        smb
    }

    #[test]
    fn the_share_and_account_carry_over_and_the_sub_path_does_not() {
        let target = smb_target(&saved(SavedSmbAuth::Ask), |_| None);
        assert_eq!(target.unc(), r"\\nas\media");
        assert_eq!(target.account(), r"CORP\anna");
        assert!(matches!(target.auth, SmbAuth::Ask));
    }

    #[test]
    fn only_the_password_method_looks_for_a_password() {
        let mut asked = Vec::new();
        let target = smb_target(&saved(SavedSmbAuth::Password { remember: true }), |slot| {
            asked.push(slot);
            Some(Secret::new("pw".to_owned()))
        });
        assert_eq!(asked, [SecretSlot::Password]);
        let SmbAuth::Password(Some(password)) = target.auth else {
            panic!("no password");
        };
        assert_eq!(password.expose_secret(), "pw");

        for auth in [SavedSmbAuth::Ask, SavedSmbAuth::WindowsUser] {
            let target = smb_target(&saved(auth), |_| panic!("asked for a secret"));
            assert!(!matches!(target.auth, SmbAuth::Password(_)));
        }
    }
}

#[cfg(all(test, windows))]
mod ram_tests {
    use std::fs;

    use drivemount_core::manager::RamDisks;
    use drivemount_core::profile::{NfsProfile, Persistence, Profile, Protocol, RamProfile};

    use super::SystemRamDisks;

    fn kept_in(dir: &std::path::Path) -> Profile {
        let mut ram = RamProfile::new(64);
        ram.persistence = Persistence::Snapshot { every_mins: None };
        ram.image_dir = Some(dir.to_path_buf());
        Profile::new("Scratch", Protocol::Ram(ram))
    }

    /// FR-RAM-11: Save's move takes `<id>.dmram` to the new folder; a disk that keeps no image
    /// there leaves it where it is.
    #[test]
    fn a_new_image_folder_takes_the_image() {
        let (here, there) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let old = kept_in(here.path());
        let name = format!("{}.dmram", old.id);
        fs::write(here.path().join(&name), b"image").unwrap();

        let mut none = old.clone();
        if let Protocol::Ram(ram) = &mut none.protocol {
            ram.persistence = Persistence::None;
            ram.image_dir = Some(there.path().to_path_buf());
        }
        SystemRamDisks.move_image(&old, &none).unwrap();
        assert!(here.path().join(&name).exists(), "mode None keeps no image");

        let mut new = kept_in(there.path());
        new.id = old.id;
        SystemRamDisks.move_image(&old, &new).unwrap();
        assert!(!here.path().join(&name).exists());
        assert_eq!(fs::read(there.path().join(&name)).unwrap(), b"image");
    }

    /// FR-PROF-07: deleting the profile takes `<id>.dmram*`, also of a disk now in mode *None*,
    /// and leaves the chosen folder and what else is in it; a profile that is not a RAM disk
    /// touches nothing.
    #[test]
    fn deleting_a_ram_disk_takes_its_image_files_in_any_mode() {
        let here = tempfile::tempdir().unwrap();
        let mut disk = kept_in(here.path());
        let other = here.path().join("other.dmram");
        fs::write(&other, b"another disk").unwrap();
        let mine = ["dmram", "dmram.tmp", "dmram.bad"]
            .map(|end| here.path().join(format!("{}.{end}", disk.id)));
        let put = || {
            for file in &mine {
                fs::write(file, b"image").unwrap();
            }
        };

        put();
        let mut server = disk.clone();
        server.protocol = Protocol::Nfs(NfsProfile::new("nas", "/export"));
        SystemRamDisks.delete_images(&server).unwrap();
        assert!(mine.iter().all(|file| file.exists()), "not a RAM disk");

        SystemRamDisks.delete_images(&disk).unwrap();
        assert!(mine.iter().all(|file| !file.exists()));
        assert!(other.exists() && here.path().is_dir());

        put();
        if let Protocol::Ram(ram) = &mut disk.protocol {
            ram.persistence = Persistence::None;
        }
        SystemRamDisks.delete_images(&disk).unwrap();
        assert!(mine.iter().all(|file| !file.exists()), "mode None too");
    }
}
