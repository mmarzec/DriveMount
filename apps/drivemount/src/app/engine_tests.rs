// SPDX-License-Identifier: GPL-3.0-or-later

//! The real window on Slint's testing back-end, the real manager on a real file and a real runtime,
//! and a pretend drive. Actions for the UI thread wait in a queue until the test runs them, as the test
//! back-end has no event loop, which also lets a test see their order.

use std::cell::Cell;

use slint::ComponentHandle;
use std::fs;
use std::io;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::mpsc as std_mpsc;
use std::time::{Duration, Instant};

use drivemount_core::config::{Config, ConfigStore, Settings};
use drivemount_core::manager::{BackendFactory, DriveLetters, ManagerParts, MountState};
use drivemount_core::profile::{Persistence, RamProfile};
use drivemount_core::profile::{Profile, Protocol, SftpAuth, SftpProfile};
use drivemount_vfs::{
    ConnectError, Health, MemorySecretStore, MountBackend, MountError, Prompter, RamStatus, Secret,
    SecretSlot, async_trait,
};
use i_slint_backend_testing::{AccessibleRole, ElementQuery};
use slint::Model;
use tempfile::TempDir;
use tokio::runtime::Runtime;
use tokio::sync::watch;
use uuid::Uuid;

use super::*;
use crate::backend::SystemRamDisks;

const PATIENCE: Duration = Duration::from_secs(10);

thread_local! {
    static BACKEND_READY: Cell<bool> = const { Cell::new(false) };
}

fn init_backend() {
    if !BACKEND_READY.replace(true) {
        i_slint_backend_testing::init_no_event_loop();
    }
}

/// Says how the pretend drives and tests behave.
#[derive(Default)]
struct Script {
    tests_hang: AtomicBool,
    tests_started: AtomicUsize,
    tests_dropped: AtomicUsize,
    /// What a pretend RAM disk holds.
    ram: watch::Sender<RamStatus>,
    /// Whether a mount waits until this goes true, as a RAM disk loading its image.
    mounts_wait: AtomicBool,
    mount_may_finish: tokio::sync::Notify,
    /// Whether a RAM disk's saves fail, as on a full disk (FR-RAM-06).
    saves_fail: AtomicBool,
    /// *Save now*s that reached a RAM disk.
    saved_now: AtomicUsize,
    /// Unmounts that saved nothing, after "Unmount anyway".
    unsaved_unmounts: AtomicUsize,
}

impl Script {
    /// What a RAM disk's saver says after a save.
    fn saved(&self, worked: bool) {
        self.ram.send_modify(|status| {
            if worked {
                status.last_saved = Some(std::time::SystemTime::now());
                status.save_failed = None;
            } else {
                status.save_failed = Some("there is not enough space on the disk".to_owned());
            }
        });
    }

    fn save_failed(&self) -> MountError {
        self.saved(false);
        MountError::SaveFailed {
            letter: DriveLetter::new('Z').unwrap(),
            reason: "there is not enough space on the disk".to_owned(),
        }
    }
}

struct CountsDrop(Arc<Script>);

impl Drop for CountsDrop {
    fn drop(&mut self) {
        self.0.tests_dropped.fetch_add(1, Ordering::SeqCst);
    }
}

struct PretendFactory(Arc<Script>);

#[async_trait]
impl BackendFactory for PretendFactory {
    fn create(&self, profile: &Profile, _: &Settings) -> Result<Box<dyn MountBackend>, MountError> {
        let ram = matches!(profile.protocol, Protocol::Ram(_)).then(|| self.0.ram.subscribe());
        Ok(Box::new(PretendDrive(
            watch::channel(Health::Ok).0,
            ram,
            Arc::clone(&self.0),
        )))
    }

    async fn test(
        &self,
        _: &Profile,
        _: &Settings,
        _: Vec<(SecretSlot, Secret<String>)>,
        _: &dyn Prompter,
    ) -> Result<Duration, ConnectError> {
        let _counts = CountsDrop(Arc::clone(&self.0));
        self.0.tests_started.fetch_add(1, Ordering::SeqCst);
        if self.0.tests_hang.load(Ordering::SeqCst) {
            std::future::pending::<()>().await;
        }
        Ok(Duration::from_millis(7))
    }
}

struct PretendDrive(
    watch::Sender<Health>,
    Option<watch::Receiver<RamStatus>>,
    Arc<Script>,
);

#[async_trait]
impl MountBackend for PretendDrive {
    async fn mount(&self, _: DriveLetter, _: &dyn Prompter) -> Result<(), MountError> {
        if self.2.mounts_wait.load(Ordering::SeqCst) {
            self.2.mount_may_finish.notified().await;
        }
        Ok(())
    }

    async fn unmount(&self) -> Result<(), MountError> {
        if self.1.is_some() && self.2.saves_fail.load(Ordering::SeqCst) {
            return Err(self.2.save_failed());
        }
        Ok(())
    }

    async fn unmount_without_saving(&self) -> Result<(), MountError> {
        self.2.unsaved_unmounts.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }

    async fn save_now(&self) -> Result<std::time::SystemTime, MountError> {
        if self.1.is_none() {
            return Err(MountError::NotSupported);
        }
        if self.2.saves_fail.load(Ordering::SeqCst) {
            return Err(self.2.save_failed());
        }
        self.2.saved_now.fetch_add(1, Ordering::SeqCst);
        self.2.saved(true);
        Ok(std::time::SystemTime::now())
    }

    async fn reconnect(&self, _: &dyn Prompter) -> Result<(), MountError> {
        self.0.send_replace(Health::Ok);
        Ok(())
    }

    fn health(&self) -> watch::Receiver<Health> {
        self.0.subscribe()
    }

    fn ram_status(&self) -> Option<watch::Receiver<RamStatus>> {
        self.1.clone()
    }
}

struct AllFree;

impl DriveLetters for AllFree {
    fn is_free(&self, _: DriveLetter) -> io::Result<bool> {
        Ok(true)
    }
}

/// The Run value, as a list of what it was set to.
#[derive(Default)]
struct RunValueLog {
    set_to: Mutex<Vec<bool>>,
    refuses: AtomicBool,
}

impl StartWithWindows for RunValueLog {
    fn set(&self, on: bool) -> io::Result<()> {
        if self.refuses.load(Ordering::SeqCst) {
            return Err(io::Error::from(io::ErrorKind::PermissionDenied));
        }
        self.set_to.lock().unwrap().push(on);
        Ok(())
    }
}

/// Windows' other drives, as a list of what was removed, answering as told.
#[derive(Default)]
struct ReleaseLog {
    released: Mutex<Vec<(DriveLetter, String, bool)>>,
    answers: Mutex<Vec<Result<(), TakeOverRefused>>>,
}

impl ReleaseDrive for ReleaseLog {
    fn release(&self, letter: DriveLetter, unc: &str, force: bool) -> Result<(), TakeOverRefused> {
        self.released
            .lock()
            .unwrap()
            .push((letter, unc.to_owned(), force));
        self.answers.lock().unwrap().pop().unwrap_or(Ok(()))
    }
}

struct Fixture {
    folder: TempDir,
    ui: MainUi,
    manager: MountManager,
    commands: mpsc::UnboundedSender<UiCommand>,
    actions: std_mpsc::Receiver<UiAction>,
    script: Arc<Script>,
    run_value: Arc<RunValueLog>,
    release: Arc<ReleaseLog>,
    runtime: Runtime,
}

fn profile(name: &str) -> Profile {
    let sftp = SftpProfile::new("example.com", "deploy", SftpAuth::Agent);
    Profile::new(name, Protocol::Sftp(sftp))
}

/// A manager over this file, with a window showing what it holds.
fn fixture_from(folder: TempDir) -> Fixture {
    init_backend();
    let runtime = Runtime::new().unwrap();
    let store = ConfigStore::open(folder.path().join("config.toml"));
    let (commands, inbox) = mpsc::unbounded_channel();
    let sender = commands.clone();
    let ui = MainUi::with_remembered_path(
        move |command| {
            let _ = sender.send(command);
        },
        None,
    )
    .unwrap();
    ui.set_config(store.config().clone());
    ui.window().show().unwrap();

    let script = Arc::new(Script::default());
    let manager = {
        let _inside = runtime.enter();
        MountManager::new(ManagerParts {
            store,
            factory: Arc::new(PretendFactory(Arc::clone(&script))),
            secrets: Arc::new(MemorySecretStore::new()),
            letters: Arc::new(AllFree),
            prompter: ui.prompter(),
            ram: Arc::new(SystemRamDisks),
        })
    };
    let (post, actions) = std_mpsc::channel::<UiAction>();
    let to_ui: ToUi = Arc::new(move |action| {
        let _ = post.send(action);
    });
    let run_value = Arc::new(RunValueLog::default());
    let release = Arc::new(ReleaseLog::default());
    let surroundings = Surroundings {
        log_level: LogLevelControl::default(),
        start_with_windows: Arc::clone(&run_value) as _,
        logs: Some(folder.path().join("logs")),
        licences: Some(folder.path().join("THIRD-PARTY-LICENSES.html")),
        release_drive: Arc::clone(&release) as _,
    };
    start(
        runtime.handle(),
        manager.clone(),
        inbox,
        to_ui,
        surroundings,
    );
    Fixture {
        folder,
        ui,
        manager,
        commands,
        actions,
        script,
        run_value,
        release,
        runtime,
    }
}

fn fixture(profiles: Vec<Profile>) -> Fixture {
    let folder = TempDir::new().unwrap();
    let mut store = ConfigStore::open(folder.path().join("config.toml"));
    let config = Config {
        profiles,
        ..Config::default()
    };
    store.save(&config).unwrap();
    fixture_from(folder)
}

impl Fixture {
    fn send(&self, command: UiCommand) {
        self.commands.send(command).unwrap();
    }

    fn run_next_action(&self) {
        let action = self.actions.recv_timeout(PATIENCE).expect("nothing came");
        action(&self.ui);
    }

    /// Runs what comes until this holds.
    fn until(&self, what: &str, holds: impl Fn(&Self) -> bool) {
        let start = Instant::now();
        while !holds(self) {
            assert!(start.elapsed() < PATIENCE, "never happened: {what}");
            if let Ok(action) = self.actions.recv_timeout(Duration::from_millis(50)) {
                action(&self.ui);
            }
        }
    }

    fn rows(&self) -> usize {
        self.ui.window().get_entries().row_count()
    }

    fn failure(&self) -> String {
        self.ui.window().get_failure_text().to_string()
    }

    /// As [`is_mounted`](Self::is_mounted), for a row that may have moved: rows sort by letter.
    fn is_named_one_mounted(&self, name: &str) -> bool {
        let entries = self.ui.window().get_entries();
        let found = entries.iter().find(|entry| entry.name == name);
        found.unwrap().can_open
    }

    /// A row can only be opened while its drive is up.
    fn is_mounted(&self, place: usize) -> bool {
        let entry = self.ui.window().get_entries().row_data(place).unwrap();
        entry.can_open
    }
}

#[test]
fn a_save_shows_in_the_list_before_the_dialog_closes() {
    let fixture = fixture(Vec::new());
    let window = fixture.ui.window();
    window.invoke_add_pressed();
    assert!(window.get_dialog_open());
    // The dialog asks for free letters as it opens, which is not what this is about.
    fixture.until("free letters came", |f| {
        let items = f.ui.window().get_drive_items();
        items.iter().any(|item| item.contains("free"))
    });
    let mut form = window.get_form();
    form.name = "New one".into();
    form.host = "example.com".into();
    form.user = "deploy".into();
    window.set_form(form);
    let agent = ElementQuery::from_root(window)
        .match_descendants()
        .match_accessible_role(AccessibleRole::RadioButton)
        .match_predicate(|element| {
            element
                .accessible_label()
                .is_some_and(|label| label == "SSH agent")
        })
        .find_first()
        .unwrap();
    agent.invoke_accessible_default_action();
    window.invoke_form_edited();
    assert!(window.get_dialog_view().can_save);
    assert_eq!(fixture.rows(), 0);

    window.invoke_save_pressed();

    fixture.run_next_action();
    assert_eq!(fixture.rows(), 1, "the list comes first");
    assert!(window.get_dialog_open());
    fixture.run_next_action();
    assert!(!window.get_dialog_open());
}

fn taking_over(name: &str, letter: char, force: bool) -> (Uuid, UiCommand) {
    let mut taking = profile(name);
    taking.drive = drivemount_core::profile::DriveChoice::Letter(DriveLetter::new(letter).unwrap());
    let id = taking.id;
    let command = UiCommand::TakeOver {
        letter: DriveLetter::new(letter).unwrap(),
        unc: r"\\nas\photos".to_owned(),
        force,
        profile: Box::new(taking),
        secrets: TypedSecrets::default(),
    };
    (id, command)
}

/// FR-SMB-10: Windows' drive goes, then the profile is saved and mounted in its place.
#[test]
fn taking_over_removes_the_drive_then_saves_and_mounts() {
    let fixture = fixture(Vec::new());
    let (id, command) = taking_over("Photos", 'W', false);
    fixture.send(command);
    fixture.until("mounted", |f| {
        f.rows() == 1 && f.is_named_one_mounted("Photos")
    });
    assert_eq!(
        *fixture.release.released.lock().unwrap(),
        [(
            DriveLetter::new('W').unwrap(),
            r"\\nas\photos".to_owned(),
            false
        )]
    );
    let config = fixture.runtime.block_on(fixture.manager.config());
    assert_eq!(config.profiles.len(), 1);
    assert_eq!(config.profiles[0].id, id);
}

/// A drive Windows kept, for open files or anything else, saves nothing.
#[test]
fn a_drive_that_stays_saves_nothing() {
    let fixture = fixture(Vec::new());
    fixture
        .release
        .answers
        .lock()
        .unwrap()
        .push(Err(TakeOverRefused::FilesOpen));
    let (_, command) = taking_over("Photos", 'W', false);
    fixture.send(command);
    // The refusal, which no dialog is open to show.
    fixture.run_next_action();
    let config = fixture.runtime.block_on(fixture.manager.config());
    assert!(config.profiles.is_empty());
    assert_eq!(fixture.rows(), 0);
}

#[test]
fn a_mount_comes_back_to_the_row_as_events_and_so_does_the_unmount() {
    let saved = profile("NAS");
    let id = saved.id;
    let fixture = fixture(vec![saved]);

    fixture.send(UiCommand::Mount(id));
    fixture.until("mounted", |f| f.is_mounted(0));

    fixture.send(UiCommand::Unmount(id));
    fixture.until("unmounted", |f| !f.is_mounted(0));
    assert_eq!(
        fixture.manager.status(id).unwrap().state,
        MountState::Disconnected
    );
}

#[test]
fn a_delete_takes_the_row_away() {
    let saved = profile("NAS");
    let id = saved.id;
    let fixture = fixture(vec![saved]);
    assert_eq!(fixture.rows(), 1);

    fixture.send(UiCommand::Delete(id));

    fixture.until("the row went", |f| f.rows() == 0);
    assert_eq!(fixture.failure(), "");
}

/// M1-16's note: the row cannot say this, as there is no state for it.
#[test]
fn a_delete_that_fails_says_so_and_the_row_stays() {
    let folder = TempDir::new().unwrap();
    let path = folder.path().join("config.toml");
    let mut store = ConfigStore::open(&path);
    let saved = profile("NAS");
    let id = saved.id;
    let config = Config {
        profiles: vec![saved],
        ..Config::default()
    };
    store.save(&config).unwrap();
    // From a newer version, which this one will not write.
    let text = fs::read_to_string(&path).unwrap();
    fs::write(
        &path,
        text.replace("schema_version = 1", "schema_version = 999"),
    )
    .unwrap();
    let fixture = fixture_from(folder);

    fixture.send(UiCommand::Delete(id));

    fixture.until("it says so", |f| f.failure().contains("delete"));
    assert_eq!(fixture.rows(), 1);
}

#[test]
fn a_mount_that_cannot_start_says_so_until_one_starts() {
    let saved = profile("NAS");
    let id = saved.id;
    let fixture = fixture(vec![saved]);

    fixture.send(UiCommand::Mount(Uuid::new_v4()));
    fixture.until("it says so", |f| f.failure().contains("mount"));

    fixture.send(UiCommand::Mount(id));
    fixture.until("the notice went", |f| f.failure().is_empty());
}

#[test]
fn pressing_mount_twice_is_not_a_failure() {
    let saved = profile("NAS");
    let id = saved.id;
    let fixture = fixture(vec![saved]);

    fixture.send(UiCommand::Mount(id));
    fixture.until("mounted", |f| f.is_mounted(0));
    fixture.send(UiCommand::Mount(id));

    // A refusal that counted would come as an action, so this gives it time to.
    let start = Instant::now();
    while start.elapsed() < Duration::from_millis(300) {
        if let Ok(action) = fixture.actions.recv_timeout(Duration::from_millis(50)) {
            action(&fixture.ui);
        }
    }
    assert_eq!(fixture.failure(), "");
    assert!(fixture.is_mounted(0));
}

#[test]
fn a_test_can_be_cancelled_and_then_nothing_comes_back() {
    let saved = profile("NAS");
    let fixture = fixture(Vec::new());
    fixture.script.tests_hang.store(true, Ordering::SeqCst);

    fixture.send(UiCommand::Test {
        attempt: 1,
        profile: Box::new(saved),
        typed: TypedSecrets::default(),
    });
    let start = Instant::now();
    while fixture.script.tests_started.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < PATIENCE, "the test did not start");
        std::thread::sleep(Duration::from_millis(5));
    }
    fixture.send(UiCommand::CancelTest { attempt: 1 });
    while fixture.script.tests_dropped.load(Ordering::SeqCst) == 0 {
        assert!(start.elapsed() < PATIENCE, "the test was not stopped");
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(fixture.actions.try_recv().is_err());
}

#[test]
fn a_test_that_finishes_answers_the_window() {
    let fixture = fixture(Vec::new());
    fixture.send(UiCommand::Test {
        attempt: 1,
        profile: Box::new(profile("NAS")),
        typed: TypedSecrets::default(),
    });
    fixture.run_next_action();
    assert_eq!(fixture.script.tests_dropped.load(Ordering::SeqCst), 1);
}

#[test]
fn the_free_letters_reach_the_dialog() {
    let fixture = fixture(Vec::new());
    fixture.ui.window().invoke_add_pressed();
    fixture.until("the box marks free letters", |f| {
        let items = f.ui.window().get_drive_items();
        items.iter().any(|item| item.contains("free"))
    });
}

/// If the broadcast overflows, what was missed is read instead of being lost. The channel always has
/// the newest events, so what would be lost is the state of a profile that has gone quiet.
#[test]
fn falling_behind_the_events_ends_with_the_right_state() {
    let quiet = profile("A quiet one");
    let busy = profile("B busy one");
    let (quiet_id, busy_id) = (quiet.id, busy.id);
    let fixture = fixture(vec![quiet, busy]);
    // A listener nobody reads until there is more than the channel holds.
    let behind = fixture.manager.subscribe();
    let manager = fixture.manager.clone();
    fixture.runtime.block_on(async {
        let mut events = manager.subscribe();
        let mut next = async |wanted: MountState| {
            while events.recv().await.unwrap().state != wanted {}
        };
        manager.mount(quiet_id).await.unwrap();
        next(MountState::Mounted).await;
        for _ in 0..70 {
            manager.mount(busy_id).await.unwrap();
            next(MountState::Mounted).await;
            manager.unmount(busy_id).await;
            next(MountState::Disconnected).await;
        }
    });
    // Only what the late listener says counts from here.
    while fixture.actions.try_recv().is_ok() {}
    assert!(!fixture.is_named_one_mounted("A quiet one"));

    let (post, actions) = std_mpsc::channel::<UiAction>();
    let to_ui: ToUi = Arc::new(move |action| {
        let _ = post.send(action);
    });
    fixture
        .runtime
        .spawn(follow_events(behind, fixture.manager.clone(), to_ui));
    let start = Instant::now();
    while !fixture.is_named_one_mounted("A quiet one") {
        assert!(start.elapsed() < PATIENCE, "it never caught up");
        if let Ok(action) = actions.recv_timeout(Duration::from_millis(50)) {
            action(&fixture.ui);
        }
    }
}

// The settings page (FR-SET).

impl Fixture {
    /// Opens the settings page, changes the form there as the user would, and says so.
    fn change_settings(&self, change: impl FnOnce(&mut crate::ui::SettingsForm)) {
        let window = self.ui.window();
        if !window.get_settings_open() {
            window.invoke_settings_pressed();
        }
        let mut form = window.get_settings_form();
        change(&mut form);
        window.set_settings_form(form);
        window.invoke_settings_changed();
    }

    fn settings_in_the_file(&self) -> Settings {
        let store = ConfigStore::open(self.folder.path().join("config.toml"));
        store.config().settings.clone()
    }

    fn until_in_the_file(&self, what: &str, holds: impl Fn(&Settings) -> bool) {
        self.until(what, |f| holds(&f.settings_in_the_file()));
    }
}

#[test]
fn the_settings_page_takes_the_lists_place_and_esc_brings_it_back() {
    let fixture = fixture(vec![profile("Production")]);
    let window = fixture.ui.window();
    window.invoke_settings_pressed();
    assert!(window.get_settings_open());
    assert!(window.get_settings_view().editable);
    window.invoke_settings_back();
    assert!(!window.get_settings_open());
}

#[test]
fn each_change_is_saved_at_once_and_in_use_before() {
    let fixture = fixture(vec![profile("Production")]);
    fixture.change_settings(|form| {
        form.close_to_tray = false;
        form.notifications = false;
        form.letter_index = 1;
        form.theme_index = 2;
    });
    // In use before the file has it: the theme here, and the close button and the toasts read the
    // same copy of the settings.
    assert!(fixture.ui.window().get_is_dark());

    fixture.until_in_the_file("the change was saved", |settings| {
        !settings.close_to_tray
            && !settings.notifications
            && settings.letter_conflict == drivemount_core::config::LetterConflict::Fail
            && settings.theme == drivemount_core::config::Theme::Dark
    });
    assert!(fixture.failure().is_empty());
    assert_eq!(
        fixture.run_value.set_to.lock().unwrap().len(),
        0,
        "not touched"
    );
}

#[test]
fn the_latest_change_is_the_one_that_stays() {
    let fixture = fixture(Vec::new());
    for level in [3, 0, 1, 3, 0] {
        fixture.change_settings(|form| form.log_index = level);
    }
    fixture.until_in_the_file("the last level was saved", |settings| {
        settings.log_level == drivemount_core::config::LogLevel::Error
    });
    // Nothing later overtakes it.
    fixture.runtime.block_on(fixture.manager.config());
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(
        fixture.settings_in_the_file().log_level,
        drivemount_core::config::LogLevel::Error
    );
}

#[test]
fn start_with_windows_writes_the_run_value_and_takes_it_away() {
    let fixture = fixture(Vec::new());
    fixture.change_settings(|form| form.start_with_windows = true);
    fixture.until_in_the_file("it was saved on", |settings| settings.start_with_windows);
    assert_eq!(*fixture.run_value.set_to.lock().unwrap(), [true]);

    fixture.change_settings(|form| form.start_with_windows = false);
    fixture.until_in_the_file("it was saved off", |settings| !settings.start_with_windows);
    assert_eq!(*fixture.run_value.set_to.lock().unwrap(), [true, false]);
}

#[test]
fn a_run_value_the_registry_refuses_leaves_the_setting_off_and_says_so() {
    let fixture = fixture(Vec::new());
    fixture.run_value.refuses.store(true, Ordering::SeqCst);
    fixture.change_settings(|form| form.start_with_windows = true);

    fixture.until("the failure shows", |f| !f.failure().is_empty());
    assert!(
        fixture.failure().contains("Start with Windows"),
        "{}",
        fixture.failure()
    );
    fixture.until("the box is unticked again", |f| {
        !f.ui.window().get_settings_form().start_with_windows
    });
    assert!(!fixture.settings_in_the_file().start_with_windows);
}

#[test]
fn a_file_that_will_not_save_puts_the_page_and_the_run_value_back() {
    let fixture = fixture(Vec::new());
    // Broken behind the app's back: the next save is refused.
    fs::write(fixture.folder.path().join("config.toml"), "not = [toml").unwrap();
    fixture.change_settings(|form| {
        form.start_with_windows = true;
        form.notifications = false;
    });

    fixture.until("the failure shows", |f| !f.failure().is_empty());
    assert!(
        fixture.failure().contains("settings"),
        "{}",
        fixture.failure()
    );
    fixture.until("the page shows what is in use", |f| {
        let form = f.ui.window().get_settings_form();
        form.notifications && !form.start_with_windows
    });
    assert_eq!(*fixture.run_value.set_to.lock().unwrap(), [true, false]);
}

#[test]
fn a_read_only_file_has_a_page_that_cannot_be_changed() {
    let folder = TempDir::new().unwrap();
    fs::write(
        folder.path().join("config.toml"),
        "schema_version = 99\n[settings]\nnotifications = true\n",
    )
    .unwrap();
    let fixture = fixture_from(folder);
    fixture
        .ui
        .set_read_only(Some(&drivemount_core::config::ReadOnlyReason::Newer {
            found: 99,
        }));
    fixture.change_settings(|form| form.notifications = false);

    let window = fixture.ui.window();
    assert!(!window.get_settings_view().editable);
    assert!(window.get_settings_form().notifications, "put back at once");
    std::thread::sleep(Duration::from_millis(100));
    assert!(fixture.actions.try_recv().is_err(), "nothing was sent");
}

#[test]
fn the_licence_file_that_is_not_there_says_so() {
    let fixture = fixture(Vec::new());
    fixture.send(UiCommand::OpenLicences);
    fixture.until("the failure shows", |f| !f.failure().is_empty());
    assert!(
        fixture.failure().contains("licences"),
        "{}",
        fixture.failure()
    );
}

/// FR-RAM-04 from the drive to the question: what a mounted RAM disk holds reaches the window
/// through the manager and the engine, and decides whether its Unmount asks first.
#[test]
fn what_a_ram_disk_holds_decides_whether_unmounting_it_asks() {
    let saved = Profile::new("Scratch", Protocol::Ram(RamProfile::new(64)));
    let id = saved.id;
    let fixture = fixture(vec![saved]);
    let question = |f: &Fixture| f.ui.window().get_question().to_string();

    fixture.send(UiCommand::Mount(id));
    fixture.until("mounted", |f| f.is_mounted(0));
    fixture.script.ram.send_replace(RamStatus {
        holds_data: true,
        loading: None,
        ..RamStatus::default()
    });
    // The engine's word arrives in its own time: pressing again until the question comes.
    fixture.until("the question", |f| {
        f.ui.window().invoke_row_primary(0);
        !question(f).is_empty()
    });
    assert_eq!(
        question(&fixture),
        "The contents of Z: will be lost. Unmount anyway?"
    );
    fixture.ui.window().invoke_question_answered(false);

    // Emptied: Unmount goes at once.
    fixture.script.ram.send_replace(RamStatus {
        holds_data: false,
        loading: None,
        ..RamStatus::default()
    });
    fixture.until("unmounted without asking", |f| {
        if f.is_mounted(0) {
            f.ui.window().invoke_row_primary(0);
            if !question(f).is_empty() {
                f.ui.window().invoke_question_answered(false);
            }
        }
        !f.is_mounted(0)
    });
}

/// FR-RAM-07 from the drive to the row: while a RAM disk's image loads, during *Connecting*, its
/// row says how far it has got, and stops saying so once it is mounted.
#[test]
fn a_loading_ram_disk_shows_how_far_it_has_got() {
    let mut saved = Profile::new("Scratch", Protocol::Ram(RamProfile::new(64)));
    let Protocol::Ram(ram) = &mut saved.protocol else {
        unreachable!();
    };
    ram.persistence = Persistence::Snapshot { every_mins: None };
    let id = saved.id;
    let fixture = fixture(vec![saved]);
    let row = |f: &Fixture| f.ui.window().get_entries().row_data(0).unwrap();
    fixture.script.mounts_wait.store(true, Ordering::SeqCst);

    fixture.send(UiCommand::Mount(id));
    fixture.until("connecting", |f| {
        f.manager.status(id).map(|event| event.state) == Some(MountState::Connecting)
    });
    fixture.script.ram.send_replace(RamStatus {
        holds_data: false,
        loading: Some(40),
        ..RamStatus::default()
    });
    fixture.until("40%", |f| row(f).space_text == "Loading… 40%");
    assert!(row(&fixture).has_space);
    assert!((row(&fixture).space_used - 0.4).abs() < 1e-6);

    // Loaded, holding files, then mounted: the bar is gone, and Unmount asks nothing, as the
    // disk is saved (FR-RAM-05).
    fixture.script.ram.send_replace(RamStatus {
        holds_data: true,
        loading: None,
        ..RamStatus::default()
    });
    fixture.until("loaded", |f| row(f).space_text.is_empty());
    fixture.script.mount_may_finish.notify_one();
    fixture.until("mounted", |f| f.is_mounted(0));
    assert!(!row(&fixture).space_text.starts_with("Loading"));
    fixture.ui.window().invoke_row_primary(0);
    fixture.until("unmounted", |f| !f.is_mounted(0));
    assert!(fixture.ui.window().get_question().is_empty());
}

/// OD-12: *Mount empty* sets the image aside as `<id>.dmram.bad`, replacing an older one, and
/// mounts the disk.
#[test]
fn mount_empty_sets_the_image_aside_and_mounts() {
    let images = tempfile::tempdir().unwrap();
    let mut saved = Profile::new("Scratch", Protocol::Ram(RamProfile::new(64)));
    let Protocol::Ram(ram) = &mut saved.protocol else {
        unreachable!();
    };
    ram.persistence = Persistence::Snapshot { every_mins: None };
    ram.image_dir = Some(images.path().to_owned());
    let id = saved.id;
    let image = images.path().join(format!("{id}.dmram"));
    let bad = images.path().join(format!("{id}.dmram.bad"));
    std::fs::write(&image, b"damaged").unwrap();
    std::fs::write(&bad, b"older").unwrap();
    let fixture = fixture(vec![saved]);

    fixture.send(UiCommand::MountEmpty(id));
    fixture.until("mounted", |f| f.is_mounted(0));
    assert!(!image.exists());
    assert_eq!(std::fs::read(&bad).unwrap(), b"damaged");
}

fn kept_disk() -> Profile {
    let mut saved = Profile::new("Scratch", Protocol::Ram(RamProfile::new(64)));
    let Protocol::Ram(ram) = &mut saved.protocol else {
        unreachable!();
    };
    ram.persistence = Persistence::Snapshot { every_mins: None };
    saved
}

/// FR-RAM-05, FR-RAM-06: *Save now* reaches the drive through the manager, and a failed save
/// reaches the row as E-RAM-SAVE on a drive that stays up; the next save that works clears it.
#[test]
fn save_now_reaches_the_drive_and_a_failure_reaches_the_row() {
    let saved = kept_disk();
    let id = saved.id;
    let fixture = fixture(vec![saved]);
    let row = |f: &Fixture| f.ui.window().get_entries().row_data(0).unwrap();
    fixture.send(UiCommand::Mount(id));
    fixture.until("mounted", |f| f.is_mounted(0));

    fixture.send(UiCommand::SaveNow(id));
    fixture.until("saved", |f| f.script.saved_now.load(Ordering::SeqCst) == 1);

    fixture.script.saves_fail.store(true, Ordering::SeqCst);
    fixture.send(UiCommand::SaveNow(id));
    fixture.until("the row has the error", |f| row(f).line_is_problem);
    assert!(fixture.is_mounted(0), "the drive stays up");
    assert!(
        row(&fixture)
            .line
            .starts_with("Z: could not be saved: there is not enough space on the disk."),
        "{}",
        row(&fixture).line
    );

    fixture.script.saves_fail.store(false, Ordering::SeqCst);
    fixture.send(UiCommand::SaveNow(id));
    fixture.until("cleared", |f| row(f).line.is_empty());
}

/// FR-RAM-06 from the drive to the question and back: an unmount whose save failed keeps the
/// drive and asks, and "Unmount anyway" unmounts it without saving.
#[test]
fn an_unmount_whose_save_failed_asks_and_then_saves_nothing() {
    let saved = kept_disk();
    let id = saved.id;
    let fixture = fixture(vec![saved]);
    let question = |f: &Fixture| f.ui.window().get_question().to_string();
    fixture.send(UiCommand::Mount(id));
    fixture.until("mounted", |f| f.is_mounted(0));
    fixture.script.saves_fail.store(true, Ordering::SeqCst);

    fixture.ui.window().invoke_row_primary(0);
    fixture.until("the question", |f| !question(f).is_empty());
    assert!(
        question(&fixture).starts_with(
            "Z: could not be saved: there is not enough space on the disk. Unmount anyway and lose all its changes?"
        ),
        "{}",
        question(&fixture)
    );
    assert!(fixture.is_mounted(0));

    fixture.ui.window().invoke_question_answered(true);
    fixture.until("unmounted", |f| !f.is_mounted(0));
    assert_eq!(fixture.script.unsaved_unmounts.load(Ordering::SeqCst), 1);
    assert_eq!(
        fixture.manager.status(id).map(|event| event.state),
        Some(MountState::Disconnected)
    );
}
