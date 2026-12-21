// SPDX-License-Identifier: GPL-3.0-or-later

//! Mounting, unmounting and reconnecting profiles (spec §5.5), and saving and deleting them.
//!
//! Each profile has a task of its own, which owns its state. States come out as [`MountEvent`]s on a
//! broadcast channel, and [`status`](MountManager::status) gives the latest. What the commands
//! answer is whether they were accepted: a mount that was accepted and failed is an event.
//!
//! Backends come from a [`BackendFactory`] the app supplies (spec §5.2), one for each mount. A backend
//! holds what the user typed for as long as it lives, so one is never kept beyond its mount
//! (NFR-SEC-03).
//!
//! | Profile is… | Mount | Unmount | Cancel | Save | Delete |
//! |---|---|---|---|---|---|
//! | *Disconnected*, *Error* | connects | – | – | anything | deletes |
//! | *Connecting* | [`Busy`](MountRefused::Busy) | cancels | cancels | not connection fields | cancels, deletes |
//! | *Mounted* | [`Busy`](MountRefused::Busy) | unmounts | – | not connection fields | unmounts, deletes |
//! | *Reconnecting* | [`Busy`](MountRefused::Busy) | stops retrying, unmounts | – | not connection fields | stops retrying, unmounts, deletes |
//! | *Unmounting* | waits, then connects | – | – | waits, then anything | waits, then deletes |

mod actor;
mod change;
mod letters;

use std::collections::HashMap;
use std::io;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, SystemTime};

use drivemount_vfs::{
    ConnectError, DriveLetter, MountBackend, MountError, Prompter, RamStatus, Secret, SecretSlot,
    SecretStore, async_trait,
};
use thiserror::Error;
use tokio::sync::{broadcast, mpsc, oneshot, watch};
use tokio::task::spawn_blocking;
use tokio_util::sync::CancellationToken;
use tracing::debug;
use uuid::Uuid;

use self::actor::{Actor, Message};
use self::letters::Allocator;
pub use self::letters::DriveLetters;
use crate::config::{Config, ConfigStore, ReadOnlyReason, SaveError, Settings, UnreadableProfile};
use crate::profile::{FieldError, Profile};

/// Events a slow listener can fall behind by before it misses some. It can read
/// [`status`](MountManager::status) then.
const EVENTS: usize = 256;
/// Commands a profile can have waiting. They wait only while it finishes unmounting or saving.
const INBOX: usize = 16;

/// Whether profiles may be mounted from a file this store will not write. Save stays off either way.
///
/// **Decided at M1-15, and confirmed by the owner (`docs/PROGRESS.md`).** A newer version may
/// have changed what a field means, but the alternative is an app that does nothing until it is
/// upgraded. To reverse it, make `Newer` false: nothing else depends on this. The other reasons only
/// matter for a file damaged while running, whose profiles were read when it was still good. A file
/// that was damaged from the start has no profiles to mount.
const fn may_mount_while_read_only(reason: &ReadOnlyReason) -> bool {
    match reason {
        ReadOnlyReason::Newer { .. }
        | ReadOnlyReason::Damaged { .. }
        | ReadOnlyReason::CannotRead { .. }
        | ReadOnlyReason::MigrationFailed { .. } => true,
    }
}

/// Makes backends. The app has the only real one, as this crate knows no backend (spec §5.2).
#[async_trait]
pub trait BackendFactory: Send + Sync + 'static {
    /// A backend for one mount of `profile`, with what it needs from the [`SecretStore`] already read.
    /// It may block, and is never called on an async worker thread.
    ///
    /// # Errors
    /// The backend cannot exist on this system.
    fn create(
        &self,
        profile: &Profile,
        settings: &Settings,
    ) -> Result<Box<dyn MountBackend>, MountError>;

    /// Connects, logs in and checks the remote path, without mounting, and gives the round trip
    /// (FR-PROF-06). Dropping the future stops it.
    ///
    /// `typed` is what is in the dialog's boxes, which goes before anything stored. Nothing is stored
    /// by this, whatever the user ticks: the profile may never be saved.
    ///
    /// # Errors
    /// What stopped it. [`ConnectError::Cancelled`] if the user cancelled a prompt.
    async fn test(
        &self,
        profile: &Profile,
        settings: &Settings,
        typed: Vec<(SecretSlot, Secret<String>)>,
        prompter: &dyn Prompter,
    ) -> Result<Duration, ConnectError>;
}

/// What the manager asks the system about RAM disks (FR-RAM-02, FR-RAM-11). The app has the real one.
pub trait RamDisks: Send + Sync + 'static {
    /// This PC's physical memory in bytes (`GlobalMemoryStatusEx`'s `ullTotalPhys`), or `None` if it
    /// cannot be read. Asked at every Save and mount, as spec §7.3 says.
    fn physical_memory(&self) -> Option<u64>;

    /// What the saved image of this RAM disk holds, in bytes counted as the disk counts them, or
    /// `None` if it has none. It may block, and is never called on an async worker thread.
    fn image_used(&self, profile: &Profile) -> Option<u64>;

    /// Moves the image of the RAM disk `old` to where `new` keeps it, when Save changes its folder
    /// (FR-RAM-11), and does nothing when either keeps no image, the folder is the same or there is
    /// no image yet. It blocks, as [`image_used`](Self::image_used) does.
    ///
    /// # Errors
    ///
    /// The move failed, and the image is still where `old` keeps it.
    fn move_image(&self, old: &Profile, new: &Profile) -> io::Result<()>;

    /// Deletes the image files of the RAM disk `profile` when it is deleted (FR-PROF-07, spec
    /// §6.5): `<id>.dmram`, `.tmp` and `.bad` in its image folder, and the default folder if it is
    /// then empty. Whatever mode it is in now, as it may have kept an image before. Nothing happens
    /// for a profile that is not a RAM disk, or where there are no files. It blocks, as
    /// [`image_used`](Self::image_used) does.
    ///
    /// # Errors
    ///
    /// A file could not be deleted. The others were still tried.
    fn delete_images(&self, profile: &Profile) -> io::Result<()>;
}

/// A profile's state (spec §5.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MountState {
    /// Not mounted, and nothing went wrong.
    Disconnected,
    /// Choosing a letter and connecting, which may be waiting for the user.
    Connecting,
    /// The drive is up.
    Mounted,
    /// The drive is up, but its connection was lost, and attempts to connect again are going on
    /// (FR-REC-02). Calls on the drive wait for one, up to the operation timeout (FR-REC-04).
    Reconnecting,
    /// The drive is going away.
    Unmounting,
    /// Not mounted, because of this. The codes of spec §7.8 go by the variant.
    Error(MountError),
}

/// Where a drive is. There is one while *Mounted*, *Reconnecting* and *Unmounting*.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MountDetail {
    /// The drive's letter.
    pub letter: DriveLetter,
    /// The profile's own letter, if that was taken (FR-MNT-04): "Y: (Z: was in use)". The event that
    /// has this first is the one to send a notification for.
    pub instead_of: Option<DriveLetter>,
}

/// A profile's new state, for the UI. Every transition sends one (spec §5.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountEvent {
    /// The profile.
    pub id: Uuid,
    /// Its new state.
    pub state: MountState,
    /// Where the drive is.
    pub detail: Option<MountDetail>,
}

/// Why a mount did not start.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum MountRefused {
    /// There is no profile with this id.
    #[error("there is no such connection")]
    UnknownProfile,
    /// It is in [`Config::unreadable`], so there is no model of it to mount.
    #[error("this connection could not be read: {problem}")]
    Unreadable {
        /// What is wrong with it.
        problem: String,
    },
    /// It is in [`Config::invalid_profiles`]: the dialog should mark these.
    #[error("this connection needs correcting first")]
    Invalid(Vec<FieldError>),
    /// The configuration file does not allow it. Nothing gets this for now: see `docs/PROGRESS.md`.
    #[error(transparent)]
    ReadOnly(ReadOnlyReason),
    /// It is connecting or mounted already.
    #[error("this connection is already in use")]
    Busy,
}

/// Why Save or Delete did not do all it should have.
#[derive(Debug, Error)]
pub enum ProfileChangeError {
    /// There is no such profile.
    #[error("there is no such connection")]
    UnknownProfile,
    /// The configuration file cannot be written. Nothing was changed, or unmounted.
    #[error(transparent)]
    ReadOnly(ReadOnlyReason),
    /// FR-PROF-08's hint. Nothing was changed.
    #[error("Unmount to change")]
    ConnectionFieldsLocked,
    /// Spec §7.3. Nothing was changed.
    #[error("the connection has fields that need correcting")]
    Invalid(Vec<FieldError>),
    /// A secret that had to go could not be deleted. The file was not changed.
    #[error("the saved password could not be removed: {0}")]
    DeletingSecrets(#[source] io::Error),
    /// A deleted RAM disk's image files could not all be deleted (FR-PROF-07). The profile and its
    /// secrets stay, so this can be tried again.
    #[error("the RAM disk's saved image could not be deleted: {0}")]
    DeletingImage(#[source] io::Error),
    /// A RAM disk's image could not be moved to its new folder (FR-RAM-11). Nothing was changed,
    /// and the image is where it was.
    #[error("the RAM disk's image could not be moved to its new folder: {0}")]
    MovingImage(#[source] io::Error),
    /// The file could not be written. Secrets the change had no use for are gone, and nothing else
    /// changed, so this can be tried again.
    #[error(transparent)]
    Save(SaveError),
    /// **The profile was saved,** but the password or passphrase from the dialog was not remembered.
    #[error("the connection was saved, but its password could not be remembered: {0}")]
    StoringSecret(#[source] io::Error),
    /// E-INTERNAL, with details for the log.
    #[error("{0}")]
    Failed(String),
}

/// What the manager is made of.
pub struct ManagerParts {
    /// `config.toml`. The manager is the one user of it from now on.
    pub store: ConfigStore,
    /// Makes the backends.
    pub factory: Arc<dyn BackendFactory>,
    /// Where remembered secrets go.
    pub secrets: Arc<dyn SecretStore>,
    /// What the system says about drive letters.
    pub letters: Arc<dyn DriveLetters>,
    /// Asks the user things on behalf of backends. It has to take one question at a time, as profiles
    /// mounting together all use it (FR-MNT-08).
    pub prompter: Arc<dyn Prompter>,
    /// What the system says about RAM disks.
    pub ram: Arc<dyn RamDisks>,
}

struct Shared {
    /// Held across saves, which take about 100 ms, so only by [`spawn_blocking`] tasks then.
    store: tokio::sync::Mutex<ConfigStore>,
    factory: Arc<dyn BackendFactory>,
    secrets: Arc<dyn SecretStore>,
    allocator: Allocator,
    prompter: Arc<dyn Prompter>,
    ram: Arc<dyn RamDisks>,
    events: broadcast::Sender<MountEvent>,
}

/// How to reach a profile's task.
struct ActorHandle {
    inbox: mpsc::Sender<Message>,
    status: watch::Receiver<MountEvent>,
    /// The token of the mount in progress, or of one that is over, which cancelling does nothing to.
    cancel: Arc<Mutex<CancellationToken>>,
    /// What the mounted RAM disk says about itself, while it is mounted.
    ram: RamSlot,
}

/// Where a profile's task puts its RAM disk's status while the disk is mounted.
pub(crate) type RamSlot = Arc<Mutex<Option<watch::Receiver<RamStatus>>>>;

struct Inner {
    shared: Arc<Shared>,
    actors: Mutex<HashMap<Uuid, ActorHandle>>,
}

/// The engine's front. Cloning it gives another handle on the same manager. When the last one goes,
/// every drive is unmounted, as long as the runtime lives to do it. [`shutdown`](Self::shutdown) is
/// the way to wait for that.
#[derive(Clone)]
pub struct MountManager {
    inner: Arc<Inner>,
}

impl MountManager {
    /// Starts a task for each profile. Must run inside the Tokio runtime.
    #[must_use]
    pub fn new(parts: ManagerParts) -> Self {
        let ManagerParts {
            store,
            factory,
            secrets,
            letters,
            prompter,
            ram,
        } = parts;
        let ids: Vec<Uuid> = store.config().profiles.iter().map(|p| p.id).collect();
        let shared = Arc::new(Shared {
            store: tokio::sync::Mutex::new(store),
            factory,
            secrets,
            allocator: Allocator::new(letters),
            prompter,
            ram,
            events: broadcast::Sender::new(EVENTS),
        });
        let manager = Self {
            inner: Arc::new(Inner {
                shared,
                actors: Mutex::new(HashMap::new()),
            }),
        };
        {
            let mut actors = manager.actors();
            for id in ids {
                actors.insert(id, manager.start_actor(id));
            }
        }
        manager
    }

    fn actors(&self) -> MutexGuard<'_, HashMap<Uuid, ActorHandle>> {
        let actors = self.inner.actors.lock();
        actors.unwrap_or_else(PoisonError::into_inner)
    }

    fn start_actor(&self, id: Uuid) -> ActorHandle {
        let (inbox_sender, inbox) = mpsc::channel(INBOX);
        let (status_sender, status) = watch::channel(MountEvent {
            id,
            state: MountState::Disconnected,
            detail: None,
        });
        let cancel = Arc::new(Mutex::new(CancellationToken::new()));
        let ram = RamSlot::default();
        let actor = Actor::new(
            id,
            Arc::clone(&self.inner.shared),
            inbox,
            status_sender,
            Arc::clone(&cancel),
            Arc::clone(&ram),
        );
        tokio::spawn(actor.run());
        ActorHandle {
            inbox: inbox_sender,
            status,
            cancel,
            ram,
        }
    }

    fn inbox(&self, id: Uuid) -> Option<mpsc::Sender<Message>> {
        self.actors().get(&id).map(|actor| actor.inbox.clone())
    }

    /// Follows every profile's state. Subscribe before sending commands, to miss nothing.
    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<MountEvent> {
        self.inner.shared.events.subscribe()
    }

    /// The latest state of a profile.
    #[must_use]
    pub fn status(&self, id: Uuid) -> Option<MountEvent> {
        let actors = self.actors();
        let status = &actors.get(&id)?.status;
        Some(status.borrow().clone())
    }

    /// What is in the file now.
    pub async fn config(&self) -> Config {
        self.inner.shared.store.lock().await.config().clone()
    }

    /// Why Save and Delete are off, if they are, which the app has to show (NFR-REL-05).
    pub async fn read_only(&self) -> Option<ReadOnlyReason> {
        self.inner.shared.store.lock().await.read_only().cloned()
    }

    /// Starts a mount. This returns once it is under way, and how it goes is told by events.
    ///
    /// # Errors
    /// It did not start, and no event was sent.
    pub async fn mount(&self, id: Uuid) -> Result<(), MountRefused> {
        let Some(inbox) = self.inbox(id) else {
            return Err(self.why_there_is_no_task(id).await);
        };
        let (reply, answer) = oneshot::channel();
        if inbox.send(Message::Mount { reply }).await.is_err() {
            return Err(MountRefused::UnknownProfile);
        }
        answer.await.unwrap_or(Err(MountRefused::UnknownProfile))
    }

    /// Starts every profile with *Mount on start* (FR-MNT-08). Each mount runs in its own task, so
    /// they go on in parallel, and their prompts queue in the `Prompter`. Returns the profiles
    /// started; one that is refused (it breaks a rule, say) is logged and left out.
    pub async fn mount_on_start(&self) -> Vec<Uuid> {
        let config = self.config().await;
        let wanted = config.profiles.iter().filter(|p| p.mount_on_start);
        let mut started = Vec::new();
        for profile in wanted {
            match self.mount(profile.id).await {
                Ok(()) => started.push(profile.id),
                Err(error) => debug!(id = %profile.id, %error, "not mounted on start"),
            }
        }
        started
    }

    async fn why_there_is_no_task(&self, id: Uuid) -> MountRefused {
        let store = self.inner.shared.store.lock().await;
        let mut unreadable = store.config().unreadable.iter();
        unreadable.find(|entry| entry.id == Some(id)).map_or(
            MountRefused::UnknownProfile,
            |entry| MountRefused::Unreadable {
                problem: entry.problem.clone(),
            },
        )
    }

    /// Unmounts a drive (FR-MNT-10), or cancels a mount in progress, which is what someone asking
    /// for everything to be unmounted means. For a profile doing neither, it does nothing.
    ///
    /// A backend may refuse while files are open on the drive (SMB, FR-SMB-04), and a RAM disk
    /// whose save failed (FR-RAM-06): the profile goes from *Unmounting* back to *Mounted*, and
    /// [`force_unmount`](Self::force_unmount) is what to send once the user has said yes.
    pub async fn unmount(&self, id: Uuid) {
        self.send_unmount(id, false).await;
    }

    /// Unmounts a drive even with files open on it, which lose their handles (FR-SMB-04), and a RAM
    /// disk without saving it, after its save failed (FR-RAM-06). Otherwise as
    /// [`unmount`](Self::unmount).
    pub async fn force_unmount(&self, id: Uuid) {
        self.send_unmount(id, true).await;
    }

    async fn send_unmount(&self, id: Uuid, force: bool) {
        if let Some(inbox) = self.inbox(id) {
            // A closed inbox is a profile that has just been deleted.
            let _ = inbox.send(Message::Unmount { force }).await;
        }
    }

    /// Cancels a mount in progress (FR-MNT-11), at once, including one waiting for a dialog. It goes
    /// back to *Disconnected*. For a profile not connecting, it does nothing.
    pub fn cancel(&self, id: Uuid) {
        if let Some(actor) = self.actors().get(&id) {
            actor
                .cancel
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .cancel();
        }
    }

    /// Follows what a mounted RAM disk holds (FR-RAM-04), from before the event that says it is
    /// *Mounted* until it is *Disconnected* again. `None` for any other profile, or a RAM disk that
    /// is not mounted. Never waits.
    #[must_use]
    pub fn ram_status(&self, id: Uuid) -> Option<watch::Receiver<RamStatus>> {
        let actors = self.actors();
        let slot = actors.get(&id)?.ram.lock();
        slot.unwrap_or_else(PoisonError::into_inner).clone()
    }

    /// *Save now* on a mounted RAM disk's page (FR-RAM-05): saves its image whether or not anything
    /// changed, and gives the time it was taken at. The state stays as it is; how the save goes is
    /// in [`ram_status`](Self::ram_status) too.
    ///
    /// # Errors
    ///
    /// [`MountError::SaveFailed`], with the previous image kept, or [`MountError::NotSupported`]
    /// for a profile that is not a mounted RAM disk with an image.
    pub async fn save_now(&self, id: Uuid) -> Result<SystemTime, MountError> {
        let inbox = self.inbox(id).ok_or(MountError::NotSupported)?;
        let (reply, answer) = oneshot::channel();
        if inbox.send(Message::SaveNow { reply }).await.is_err() {
            return Err(MountError::NotSupported);
        }
        answer.await.unwrap_or(Err(MountError::NotSupported))
    }

    /// Every drive letter a mount holds now, from when it is chosen until the mount ends (spec §5.5):
    /// those the list of other network drives leaves out (FR-SMB-09, spec §5.9). Never waits.
    #[must_use]
    pub fn held_letters(&self) -> Vec<DriveLetter> {
        self.inner.shared.allocator.held()
    }

    /// Windows resumed from sleep or a network interface changed (FR-REC-03). Every *Reconnecting*
    /// profile tries again at once, giving up an attempt that started before unless it is asking the
    /// user something, and its waits start again from a second. Every *Mounted* one checks its
    /// connection, so that one the change broke goes to *Reconnecting* without waiting for a call
    /// to time out. The rest ignore it.
    pub fn network_changed(&self) {
        for (id, actor) in self.actors().iter() {
            // A full inbox is a profile with commands waiting, which only happens while it unmounts
            // or saves: it is busy with something else, and the next change reaches it.
            if actor.inbox.try_send(Message::NetworkChanged).is_err() {
                debug!(%id, "did not hear of the network change");
            }
        }
    }

    /// The Test connection button (FR-PROF-06). It has nothing to do with the profile's state, and
    /// the profile need not have been saved. Dropping the future stops it.
    ///
    /// # Errors
    /// What the test found, with [`ConnectError::Cancelled`] if the user cancelled a prompt.
    pub async fn test(
        &self,
        profile: &Profile,
        typed: Vec<(SecretSlot, Secret<String>)>,
    ) -> Result<Duration, ConnectError> {
        let shared = &self.inner.shared;
        let settings = shared.store.lock().await.config().settings.clone();
        (shared.factory)
            .test(profile, &settings, typed, &*shared.prompter)
            .await
    }

    /// The Save button: adds or replaces a profile, and checks it first (spec §7.3).
    ///
    /// `secrets` are the password and passphrase boxes of the dialog. One the profile does not
    /// remember is not stored. What the profile no longer has a use for is deleted (spec §6.2).
    ///
    /// # Errors
    /// See [`ProfileChangeError`].
    pub async fn save(
        &self,
        profile: Profile,
        secrets: Vec<(SecretSlot, Secret<String>)>,
    ) -> Result<(), ProfileChangeError> {
        let id = profile.id;
        let (inbox, is_new) = {
            let mut actors = self.actors();
            match actors.get(&id) {
                Some(actor) => (actor.inbox.clone(), false),
                None => {
                    let actor = self.start_actor(id);
                    let inbox = actor.inbox.clone();
                    actors.insert(id, actor);
                    (inbox, true)
                }
            }
        };
        let (reply, answer) = oneshot::channel();
        let message = Message::Save {
            profile: Box::new(profile),
            secrets,
            reply,
        };
        if inbox.send(message).await.is_err() {
            return Err(ProfileChangeError::UnknownProfile);
        }
        let saved = answer
            .await
            .unwrap_or(Err(ProfileChangeError::UnknownProfile));
        let is_in_the_file = matches!(saved, Ok(()) | Err(ProfileChangeError::StoringSecret(_)));
        if is_new && !is_in_the_file {
            self.actors().remove(&id);
        }
        saved
    }

    /// The Delete command: stops the profile using its drive, then deletes a RAM disk's image files
    /// and its secrets (FR-PROF-07) and removes it from the file. Asking the user first is for the caller.
    ///
    /// # Errors
    /// See [`ProfileChangeError`]. A read-only file is noticed before anything is stopped. After any
    /// other error the profile stays, and this can be tried again.
    pub async fn delete(&self, id: Uuid) -> Result<(), ProfileChangeError> {
        let inbox = self.inbox(id).ok_or(ProfileChangeError::UnknownProfile)?;
        let (reply, answer) = oneshot::channel();
        if inbox.send(Message::Delete { reply }).await.is_err() {
            return Err(ProfileChangeError::UnknownProfile);
        }
        let deleted = answer
            .await
            .unwrap_or(Err(ProfileChangeError::UnknownProfile));
        if deleted.is_ok() {
            self.actors().remove(&id);
        }
        deleted
    }

    /// Takes an entry of [`Config::unreadable`] out of the file, with its secrets, unless a profile
    /// that can be read uses the same id.
    ///
    /// # Errors
    /// See [`ProfileChangeError`].
    pub async fn delete_unreadable(
        &self,
        entry: UnreadableProfile,
    ) -> Result<(), ProfileChangeError> {
        let shared = Arc::clone(&self.inner.shared);
        spawn_blocking(move || change::delete_unreadable(&shared, &entry))
            .await
            .map_err(|error| ProfileChangeError::Failed(error.to_string()))?
    }

    /// The settings page (FR-SET): writes `[settings]`, keeping the profiles as they are. Mounts that
    /// start from now on go by them (FR-SET-04); one under way keeps what it started with.
    ///
    /// # Errors
    /// See [`SaveError`]. The settings in use are as they were.
    pub async fn save_settings(&self, settings: Settings) -> Result<(), SaveError> {
        let shared = Arc::clone(&self.inner.shared);
        spawn_blocking(move || {
            let mut store = shared.store.blocking_lock();
            let mut config = store.config().clone();
            config.settings = settings;
            store.save(&config)
        })
        .await
        .map_err(|error| SaveError::Io(io::Error::other(error.to_string())))?
    }

    /// App quit or sign-out: unmounts everything, saving the RAM disks that keep an image, and
    /// returns when that is done (spec §5.5). The manager does nothing after this.
    pub async fn shutdown(&self) {
        self.shutdown_within(Duration::MAX, &[]).await;
    }

    /// The session's end (FR-APP-05): unmounts everything at once, as [`shutdown`](Self::shutdown)
    /// does, and waits for the profiles in `saving` however long they take (OD-9), and for the rest
    /// until `limit` from now, or until those are done if that is later: the process is still
    /// there. Returns whether every drive was gone by then.
    pub async fn shutdown_within(&self, limit: Duration, saving: &[Uuid]) -> bool {
        let deadline = tokio::time::Instant::now().checked_add(limit);
        let actors: Vec<(Uuid, ActorHandle)> = self.actors().drain().collect();
        let (mut first, mut rest) = (Vec::new(), Vec::new());
        for (id, actor) in &actors {
            let (reply, answer) = oneshot::channel();
            if actor.inbox.send(Message::Shutdown { reply }).await.is_ok() {
                if saving.contains(id) {
                    first.push(answer);
                } else {
                    rest.push(answer);
                }
            }
        }
        for answer in first {
            // A task that is gone has nothing left to stop.
            let _ = answer.await;
        }
        let rest = async {
            for answer in rest {
                let _ = answer.await;
            }
        };
        match deadline {
            Some(deadline) => tokio::time::timeout_at(deadline, rest).await.is_ok(),
            None => {
                rest.await;
                true
            }
        }
    }
}

#[cfg(test)]
mod tests;
