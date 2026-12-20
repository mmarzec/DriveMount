// SPDX-License-Identifier: GPL-3.0-or-later

//! The UI's side of the engine (spec §5.3). What the user asks for arrives over an `mpsc` channel, and
//! what the engine says goes back as actions to run on the UI thread. Nothing here runs on that
//! thread until it is an action, so nothing here holds up the window (NFR-PERF-10).

use std::collections::HashMap;
use std::env;
use std::io;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::Duration;

use drivemount_core::config::Settings;
use drivemount_core::manager::{
    MountEvent, MountManager, MountRefused, MountState, ProfileChangeError,
};
use drivemount_core::profile::Protocol;
use drivemount_vfs::{DriveLetter, RamStatus};
use drivemount_win::drives::is_letter_free;
use drivemount_win::{files, shell};
use tokio::runtime::Handle;
use tokio::sync::broadcast::{self, error::RecvError};
use tokio::sync::{mpsc, watch};
use tokio::task::AbortHandle;
use tracing::{debug, info, warn};
use uuid::Uuid;

use crate::backend::ram_image_files;
use crate::logging::LogLevelControl;
use crate::ui::{
    ActionFailure, MainUi, TakeOverRefused, TypedSecrets, UiCommand, WINFSP_DOWNLOAD_URL,
};

/// Something for the UI thread to do.
pub(super) type UiAction = Box<dyn FnOnce(&MainUi) + Send>;
/// How an action gets there.
pub(super) type ToUi = Arc<dyn Fn(UiAction) + Send + Sync>;

/// How often the window hears that a RAM disk went from empty to holding data or back, at most:
/// a program making and removing one file would otherwise send it a message for each.
const RAM_STATUS_PACE: Duration = Duration::from_millis(100);

/// The tests in progress, by attempt.
type RunningTests = Mutex<HashMap<u64, AbortHandle>>;

fn running(tests: &RunningTests) -> MutexGuard<'_, HashMap<u64, AbortHandle>> {
    tests.lock().unwrap_or_else(PoisonError::into_inner)
}

/// *Start with Windows* (FR-APP-03): the Run value in the app, something that records it in tests.
pub(super) trait StartWithWindows: Send + Sync {
    /// Writes the value, or removes it. Blocks.
    fn set(&self, on: bool) -> io::Result<()>;
}

/// Removes a drive mapped outside DriveMount for a profile to take its place (FR-SMB-10):
/// `drivemount_smb::release_other_drive` in the app, something that records it in tests.
pub(super) trait ReleaseDrive: Send + Sync {
    /// Removes the drive on `letter` if it still maps `unc`. Blocks.
    fn release(&self, letter: DriveLetter, unc: &str, force: bool) -> Result<(), TakeOverRefused>;
}

/// What the settings page reaches beyond the file (FR-SET), and Windows' other drives.
pub(super) struct Surroundings {
    /// The log, whose level changes with the setting.
    pub log_level: LogLevelControl,
    /// The Run value.
    pub start_with_windows: Arc<dyn StartWithWindows>,
    /// The logs folder, if there is a log.
    pub logs: Option<PathBuf>,
    /// `THIRD-PARTY-LICENSES.html`, beside the exe.
    pub licences: Option<PathBuf>,
    /// What removes a drive mapped outside DriveMount (FR-SMB-10).
    pub release_drive: Arc<dyn ReleaseDrive>,
}

/// Starts following commands from `inbox` and events from `manager`. Both go on until the runtime
/// ends.
pub(super) fn start(
    runtime: &Handle,
    manager: MountManager,
    mut inbox: mpsc::UnboundedReceiver<UiCommand>,
    to_ui: ToUi,
    surroundings: Surroundings,
) {
    // Before any command, to miss nothing.
    let events = manager.subscribe();
    runtime.spawn(follow_events(events, manager.clone(), Arc::clone(&to_ui)));
    let (settings, wanted) = mpsc::unbounded_channel();
    runtime.spawn(keep_settings(
        wanted,
        manager.clone(),
        Arc::clone(&to_ui),
        surroundings.log_level,
        surroundings.start_with_windows,
    ));
    let engine = Engine {
        manager,
        to_ui,
        tests: Arc::default(),
        settings,
        logs: surroundings.logs,
        licences: surroundings.licences,
        release_drive: surroundings.release_drive,
    };
    // After subscribing, so the rows follow these mounts too (FR-MNT-08).
    let starting = engine.manager.clone();
    runtime.spawn(async move {
        let started = starting.mount_on_start().await;
        info!(
            count = started.len(),
            "mounting the profiles marked to mount on start"
        );
    });
    runtime.spawn(async move {
        while let Some(command) = inbox.recv().await {
            engine.handle(command);
        }
    });
}

async fn follow_events(
    mut events: broadcast::Receiver<MountEvent>,
    manager: MountManager,
    to_ui: ToUi,
) {
    let mut ram = HashMap::new();
    show_last_saved(&manager, &to_ui, None).await;
    loop {
        match events.recv().await {
            Ok(event) => {
                follow_ram(&manager, &to_ui, &mut ram, &event);
                // What the disk says now goes first: an unmount refused for a failed save is
                // asked about with the failure's reason (FR-RAM-06).
                if let Some(status) = manager.ram_status(event.id) {
                    let (id, now) = (event.id, status.borrow().clone());
                    to_ui(Box::new(move |ui| ui.set_ram_status(id, &now)));
                }
                let (id, gone) = (
                    event.id,
                    matches!(event.state, MountState::Disconnected | MountState::Error(_)),
                );
                to_ui(Box::new(move |ui| ui.apply_event(&event)));
                // After the row has left *Unmounting*: the image may have changed at the end.
                if gone {
                    show_last_saved(&manager, &to_ui, Some(id)).await;
                }
            }
            Err(RecvError::Lagged(missed)) => {
                warn!(
                    missed,
                    "fell behind the mount events, so reading the states"
                );
                let config = manager.config().await;
                let profiles = config.profiles.iter();
                let latest: Vec<MountEvent> =
                    profiles.filter_map(|p| manager.status(p.id)).collect();
                for event in &latest {
                    follow_ram(&manager, &to_ui, &mut ram, event);
                }
                to_ui(Box::new(move |ui| {
                    for event in &latest {
                        ui.apply_event(event);
                    }
                }));
            }
            Err(RecvError::Closed) => return,
        }
    }
}

/// Tells the window what each RAM disk holds, for the questions of spec §7.4.4 (FR-RAM-04), and
/// how far its image has loaded, for its row (FR-RAM-07): from when it starts connecting until it
/// is gone. `following` has a task per disk.
fn follow_ram(
    manager: &MountManager,
    to_ui: &ToUi,
    following: &mut HashMap<Uuid, AbortHandle>,
    event: &MountEvent,
) {
    let id = event.id;
    match event.state {
        MountState::Connecting | MountState::Mounted => {
            // A new attempt is another backend, with its own status.
            if matches!(event.state, MountState::Connecting)
                && let Some(task) = following.remove(&id)
            {
                task.abort();
            }
            if following.get(&id).is_some_and(|task| !task.is_finished()) {
                return;
            }
            let (manager, to_ui) = (manager.clone(), Arc::clone(to_ui));
            let task = tokio::spawn(async move {
                let Some(status) = ram_status_of(&manager, id).await else {
                    return;
                };
                pass_on(status, id, &to_ui).await;
            });
            following.insert(id, task.abort_handle());
        }
        // Still the same drive.
        MountState::Unmounting | MountState::Reconnecting => {}
        MountState::Disconnected | MountState::Error(_) => {
            if let Some(task) = following.remove(&id) {
                task.abort();
            }
        }
    }
}

/// The status of a RAM disk's backend. While it connects, the manager has it only once the backend
/// is made, so it is looked for until then. `None` for any other drive, or once the attempt is over.
async fn ram_status_of(manager: &MountManager, id: Uuid) -> Option<watch::Receiver<RamStatus>> {
    let config = manager.config().await;
    let profile = config.profiles.iter().find(|p| p.id == id)?;
    if !matches!(profile.protocol, Protocol::Ram(_)) {
        return None;
    }
    loop {
        if let Some(status) = manager.ram_status(id) {
            return Some(status);
        }
        let state = manager.status(id).map(|event| event.state);
        if !matches!(state, Some(MountState::Connecting | MountState::Mounted)) {
            return None;
        }
        tokio::time::sleep(RAM_STATUS_PACE).await;
    }
}

/// Passes on what changes in `status`, at most once per [`RAM_STATUS_PACE`], until the disk goes.
async fn pass_on(mut status: watch::Receiver<RamStatus>, id: Uuid, to_ui: &ToUi) {
    let mut told: Option<RamStatus> = None;
    loop {
        let now = status.borrow_and_update().clone();
        if told.as_ref() != Some(&now) {
            told = Some(now.clone());
            to_ui(Box::new(move |ui| ui.set_ram_status(id, &now)));
            // Whatever changed meanwhile is read after the pause.
            tokio::time::sleep(RAM_STATUS_PACE).await;
            continue;
        }
        // The disk is gone.
        if status.changed().await.is_err() {
            return;
        }
    }
}

/// Tells the window when the images of the RAM disks that keep one were saved, as their files
/// say, for *Last saved* on a disk that is not mounted (FR-RAM-05): every such disk, or only `id`'s
/// once it is unmounted. A mounted disk's status says so itself.
async fn show_last_saved(manager: &MountManager, to_ui: &ToUi, id: Option<Uuid>) {
    let config = manager.config().await;
    let files: Vec<_> = config
        .profiles
        .iter()
        .filter(|profile| id.is_none_or(|id| id == profile.id))
        .filter_map(|profile| match &profile.protocol {
            Protocol::Ram(ram) => {
                ram_image_files(profile.id, ram, files::replace).map(|files| (profile.id, files))
            }
            _ => None,
        })
        .collect();
    if files.is_empty() {
        return;
    }
    let read = tokio::task::spawn_blocking(move || {
        files
            .into_iter()
            .map(|(id, files)| {
                // A missing or damaged image says so at mount; here it is only "Never".
                let saved = files.info().ok().flatten().map(|info| info.header.saved_at);
                (id, saved)
            })
            .collect::<Vec<_>>()
    })
    .await;
    let Ok(read) = read else {
        return;
    };
    to_ui(Box::new(move |ui| {
        for (id, saved) in read {
            ui.set_ram_last_saved(id, saved);
        }
    }));
}

/// Saves the settings the page asks for, one change after another, so that a later one is never
/// overtaken by an earlier one. Changes that came while one was saving count only as the latest.
///
/// *Start with Windows* goes to the registry before the file: if the registry says no, the setting
/// stays as it was. If the file then says no, the registry is put back.
async fn keep_settings(
    mut wanted: mpsc::UnboundedReceiver<Settings>,
    manager: MountManager,
    to_ui: ToUi,
    log_level: LogLevelControl,
    start_with_windows: Arc<dyn StartWithWindows>,
) {
    let set_run_value = |on: bool| {
        let start_with_windows = Arc::clone(&start_with_windows);
        async move {
            tokio::task::spawn_blocking(move || start_with_windows.set(on))
                .await
                .unwrap_or_else(|error| Err(io::Error::other(error.to_string())))
        }
    };
    let mut applied = manager.config().await.settings;
    while let Some(mut next) = wanted.recv().await {
        while let Ok(newer) = wanted.try_recv() {
            next = newer;
        }
        let mut failure = None;
        if next.start_with_windows != applied.start_with_windows
            && let Err(error) = set_run_value(next.start_with_windows).await
        {
            warn!(%error, on = next.start_with_windows, "Start with Windows could not be changed");
            failure = Some(ActionFailure::StartWithWindows(error.to_string()));
            next.start_with_windows = applied.start_with_windows;
        }
        let run_value_changed = next.start_with_windows != applied.start_with_windows;
        if next != applied {
            match manager.save_settings(next.clone()).await {
                Ok(()) => {
                    info!(settings = ?next, "the settings were saved");
                    if next.log_level != applied.log_level {
                        log_level.set(next.log_level);
                        info!(level = ?next.log_level, "the log level changed");
                    }
                    applied = next;
                }
                Err(error) => {
                    warn!(%error, "the settings could not be saved");
                    if run_value_changed
                        && let Err(error) = set_run_value(applied.start_with_windows).await
                    {
                        warn!(%error, "Start with Windows could not be put back");
                    }
                    failure = Some(ActionFailure::Settings(error.to_string()));
                }
            }
        }
        let went_wrong = failure.is_some();
        show_failure(&to_ui, failure);
        // The page shows what is in use again.
        if went_wrong {
            show_config(&manager, &to_ui).await;
        }
    }
}

/// Reads the file again, as `set_config` wants after each change.
async fn show_config(manager: &MountManager, to_ui: &ToUi) {
    let config = manager.config().await;
    to_ui(Box::new(move |ui| ui.set_config(config)));
}

fn show_failure(to_ui: &ToUi, failure: Option<ActionFailure>) {
    to_ui(Box::new(move |ui| {
        ui.set_action_failure(failure.as_ref());
    }));
}

/// For the file picker and Explorer: modal or slow, with no use for the runtime.
fn on_a_thread_of_its_own(what: impl FnOnce() + Send + 'static) {
    thread::spawn(what);
}

struct Engine {
    manager: MountManager,
    to_ui: ToUi,
    tests: Arc<RunningTests>,
    /// To [`keep_settings`].
    settings: mpsc::UnboundedSender<Settings>,
    logs: Option<PathBuf>,
    licences: Option<PathBuf>,
    release_drive: Arc<dyn ReleaseDrive>,
}

/// Mounts a profile, and says so if it did not start.
async fn mount(manager: &MountManager, to_ui: &ToUi, id: Uuid) {
    match manager.mount(id).await {
        Ok(()) => show_failure(to_ui, None),
        // A second press before the row caught up. It is doing what was asked.
        Err(MountRefused::Busy) => debug!(%id, "already in use"),
        Err(error) => {
            warn!(%id, %error, "a mount did not start");
            let failure = ActionFailure::Mount(error.to_string());
            show_failure(to_ui, Some(failure));
        }
    }
}

/// *Mount empty* (FR-RAM-07, OD-12): the image goes aside as `<id>.dmram.bad`, replacing an older
/// one, and the disk mounts with nothing on it. If it cannot be set aside, nothing is mounted: an
/// empty disk's next save would replace it.
async fn mount_empty(manager: &MountManager, to_ui: &ToUi, id: Uuid) {
    let config = manager.config().await;
    let files = config
        .profiles
        .iter()
        .find(|p| p.id == id)
        .and_then(|profile| {
            let Protocol::Ram(ram) = &profile.protocol else {
                return None;
            };
            ram_image_files(id, ram, files::replace)
        });
    let Some(files) = files else {
        warn!(%id, "Mount empty for a disk with no image");
        return;
    };
    let bad = files.bad();
    let set_aside = tokio::task::spawn_blocking(move || files.set_aside())
        .await
        .unwrap_or_else(|error| Err(io::Error::other(error.to_string())));
    match set_aside {
        Ok(()) => {
            info!(%id, bad = %bad.display(), "set the RAM disk's image aside");
            mount(manager, to_ui, id).await;
        }
        Err(error) => {
            warn!(%id, %error, "could not set the RAM disk's image aside");
            let failure = ActionFailure::Mount(error.to_string());
            show_failure(to_ui, Some(failure));
        }
    }
}

impl Engine {
    /// Each command goes off to do its work, so a slow one holds up no other. Called on the runtime.
    fn handle(&self, command: UiCommand) {
        let manager = self.manager.clone();
        let to_ui = Arc::clone(&self.to_ui);
        match command {
            UiCommand::Save { profile, secrets } => {
                let TypedSecrets(secrets) = secrets;
                tokio::spawn(async move {
                    let id = profile.id;
                    let saved = manager.save(*profile, secrets).await;
                    if let Err(error) = &saved {
                        warn!(%id, %error, "a save did not finish");
                    }
                    // The dialog closes on the second, and the list has to be right by then.
                    show_config(&manager, &to_ui).await;
                    to_ui(Box::new(move |ui| ui.save_finished(saved)));
                });
            }
            UiCommand::Test {
                attempt,
                profile,
                typed,
            } => {
                let TypedSecrets(typed) = typed;
                let tests = Arc::clone(&self.tests);
                // Held until the handle is in, so that a test finishing at once finds it to take out.
                let mut held = running(&self.tests);
                let task = tokio::spawn(async move {
                    let result = manager.test(&profile, typed).await;
                    running(&tests).remove(&attempt);
                    match &result {
                        Ok(round_trip) => info!(?round_trip, "a test connected"),
                        Err(error) => info!(%error, "a test failed"),
                    }
                    to_ui(Box::new(move |ui| ui.test_finished(attempt, result)));
                });
                held.insert(attempt, task.abort_handle());
            }
            UiCommand::CancelTest { attempt } => {
                if let Some(task) = running(&self.tests).remove(&attempt) {
                    task.abort();
                }
            }
            UiCommand::FindFreeLetters => {
                tokio::task::spawn_blocking(move || {
                    let free: Vec<DriveLetter> = ('D'..='Z')
                        .filter_map(DriveLetter::new)
                        .filter(|letter| is_letter_free(*letter).unwrap_or(false))
                        .collect();
                    to_ui(Box::new(move |ui| ui.set_free_letters(free)));
                });
            }
            UiCommand::PickKeyFile { which, title } => {
                on_a_thread_of_its_own(move || {
                    let ssh =
                        env::var_os("USERPROFILE").map(|home| PathBuf::from(home).join(".ssh"));
                    let path = shell::pick_file(&title, ssh.as_deref()).unwrap_or_else(|error| {
                        warn!(%error, "the file dialog failed");
                        None
                    });
                    to_ui(Box::new(move |ui| ui.key_file_picked(which, path)));
                });
            }
            UiCommand::PickImageFolder { title, start_in } => {
                on_a_thread_of_its_own(move || {
                    let path =
                        shell::pick_folder(&title, start_in.as_deref()).unwrap_or_else(|error| {
                            warn!(%error, "the folder dialog failed");
                            None
                        });
                    to_ui(Box::new(move |ui| ui.image_folder_picked(path)));
                });
            }
            // How it went reaches the row and the page as the disk's status: *Saving… 40%*, then
            // the time or E-RAM-SAVE (FR-RAM-05, FR-RAM-06).
            UiCommand::SaveNow(id) => {
                tokio::spawn(async move {
                    match manager.save_now(id).await {
                        Ok(saved_at) => info!(%id, ?saved_at, "saved a RAM disk on request"),
                        Err(error) => warn!(%id, %error, "Save now did not save"),
                    }
                });
            }
            UiCommand::OpenFileLocation(file) => {
                on_a_thread_of_its_own(move || {
                    if let Err(error) = shell::show_in_explorer(&file) {
                        warn!(%error, "could not show a file in Explorer");
                    }
                });
            }
            UiCommand::Delete(id) => {
                tokio::spawn(async move {
                    let deleted = manager.delete(id).await;
                    if let Err(error) = &deleted {
                        warn!(%id, %error, "a delete did not finish");
                    }
                    let failure = deleted.err().map(|e| ActionFailure::Delete(e.to_string()));
                    show_failure(&to_ui, failure);
                    show_config(&manager, &to_ui).await;
                });
            }
            UiCommand::DeleteUnreadable(entry) => {
                tokio::spawn(async move {
                    let deleted = manager.delete_unreadable(entry).await;
                    if let Err(error) = &deleted {
                        warn!(%error, "deleting an unreadable entry did not finish");
                    }
                    let failure = deleted.err().map(|e| ActionFailure::Delete(e.to_string()));
                    show_failure(&to_ui, failure);
                    show_config(&manager, &to_ui).await;
                });
            }
            UiCommand::Mount(id) => {
                tokio::spawn(async move { mount(&manager, &to_ui, id).await });
            }
            UiCommand::MountEmpty(id) => {
                tokio::spawn(async move { mount_empty(&manager, &to_ui, id).await });
            }
            // FR-SMB-10: the drive goes first, so that a refusal saves nothing; then the profile is
            // saved as Save would, and mounted on the letter the drive left.
            UiCommand::TakeOver {
                letter,
                unc,
                force,
                profile,
                secrets,
            } => {
                let TypedSecrets(secrets) = secrets;
                let release = Arc::clone(&self.release_drive);
                tokio::spawn(async move {
                    let released =
                        tokio::task::spawn_blocking(move || release.release(letter, &unc, force))
                            .await
                            .unwrap_or_else(|error| {
                                Err(TakeOverRefused::Failed(error.to_string()))
                            });
                    if let Err(refused) = released {
                        info!(%letter, ?refused, "a drive mapped outside DriveMount was not removed");
                        to_ui(Box::new(move |ui| ui.take_over_refused(&refused)));
                        return;
                    }
                    let id = profile.id;
                    let saved = manager.save(*profile, secrets).await;
                    if let Err(error) = &saved {
                        warn!(%id, %error, "a save did not finish");
                    }
                    // Saved without its password is still in the file, and mounting asks for it.
                    let in_the_file =
                        matches!(saved, Ok(()) | Err(ProfileChangeError::StoringSecret(_)));
                    show_config(&manager, &to_ui).await;
                    to_ui(Box::new(move |ui| ui.save_finished(saved)));
                    if in_the_file {
                        mount(&manager, &to_ui, id).await;
                    }
                });
            }
            UiCommand::Unmount(id) => {
                tokio::spawn(async move { manager.unmount(id).await });
            }
            UiCommand::ForceUnmount(id) => {
                tokio::spawn(async move { manager.force_unmount(id).await });
            }
            UiCommand::Cancel(id) => manager.cancel(id),
            UiCommand::OpenInExplorer(letter, folder) => {
                on_a_thread_of_its_own(move || {
                    if let Err(error) = shell::open_in_explorer(letter, &folder) {
                        warn!(%letter, %error, "could not open a drive in Explorer");
                    }
                });
            }
            UiCommand::CopyText(text) => {
                on_a_thread_of_its_own(move || {
                    if let Err(error) = shell::copy_text(&text) {
                        warn!(%error, "could not copy to the clipboard");
                    }
                });
            }
            UiCommand::DownloadWinFsp => {
                on_a_thread_of_its_own(|| {
                    if let Err(error) = shell::open_web_page(WINFSP_DOWNLOAD_URL) {
                        warn!(%error, "could not open the WinFsp page");
                    }
                });
            }
            UiCommand::SaveSettings(settings) => {
                // Only as the runtime ends.
                let _ = self.settings.send(*settings);
            }
            UiCommand::OpenLogsFolder => {
                let Some(logs) = self.logs.clone() else {
                    return;
                };
                on_a_thread_of_its_own(move || {
                    if let Err(error) = shell::open_folder(&logs) {
                        warn!(%error, "could not open the logs folder");
                    }
                });
            }
            UiCommand::OpenLicences => {
                let licences = self.licences.clone();
                on_a_thread_of_its_own(move || {
                    let opened = licences.map_or_else(
                        || Err(io::Error::other("the folder of the exe is not known")),
                        |file| shell::open_html_file(&file),
                    );
                    if let Err(error) = opened {
                        warn!(%error, "could not open the licence file");
                        show_failure(&to_ui, Some(ActionFailure::Licences(error.to_string())));
                    }
                });
            }
            UiCommand::OpenWebPage(url) => {
                if url.is_empty() {
                    return;
                }
                on_a_thread_of_its_own(move || {
                    if let Err(error) = shell::open_web_page(url) {
                        warn!(%url, %error, "could not open a web page");
                    }
                });
            }
            // The window has asked, if drives were up (FR-APP-04). `app::run` unmounts them.
            UiCommand::Quit => {
                to_ui(Box::new(|_| {
                    if let Err(error) = slint::quit_event_loop() {
                        warn!(%error, "the window's loop could not be ended");
                    }
                }));
            }
        }
    }
}

#[cfg(test)]
#[path = "engine_tests.rs"]
mod tests;
