// SPDX-License-Identifier: GPL-3.0-or-later

//! What the list shows (spec §7.1), from the file and the latest events: which rows, in which order,
//! and what each may do. It knows nothing of Slint, and holds no text to translate, so all of it can
//! be tested without a window.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Component, Path};
use std::time::SystemTime;

use drivemount_core::config::{Config, Settings, UnreadableProfile};
use drivemount_core::manager::{MountDetail, MountEvent, MountState};
use drivemount_core::profile::{DEFAULT_PORT, DriveChoice, Profile, Protocol};
use drivemount_vfs::{DriveLetter, FsStats, MountError};
use uuid::Uuid;

use super::notices::{Notice, notice};

/// Logical pixels. Fixed, so that where a row is can be worked out without laying it out, which is
/// how the selection is kept in view. Every row is one line, with room under it for a mounted drive's
/// free-space bar, so that a row keeps its height as it mounts: what does not fit is on its page.
const ROW_HEIGHT: f32 = 54.0;

/// Below this share of a drive free, its bar is amber.
const LOW_SPACE: f64 = 0.15;
/// Below this share, red.
const CRITICAL_SPACE: f64 = 0.05;

/// The size of a mounted drive and the room left on it, as Windows reported them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct DriveSpace {
    /// Its size, in bytes.
    pub total: u64,
    /// What the user may still write, in bytes.
    pub free: u64,
}

/// How full a drive is, which colours its bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum SpaceLevel {
    /// Room enough.
    Fine,
    /// Less than [`LOW_SPACE`] of it free.
    Low,
    /// Less than [`CRITICAL_SPACE`] of it free.
    Critical,
}

impl DriveSpace {
    /// A reading, unless it says nothing: a size of 0, or what an SFTP server that cannot tell
    /// makes up so that Windows' copies never stop (spec §5.7).
    pub(super) fn known(total: u64, free: u64) -> Option<Self> {
        let placeholder = FsStats::PLACEHOLDER;
        if total == 0 || (total == placeholder.total_bytes && free == placeholder.free_bytes) {
            return None;
        }
        Some(Self {
            total,
            free: free.min(total),
        })
    }

    /// The share of it in use, from 0 to 1.
    #[expect(
        clippy::cast_precision_loss,
        reason = "a share for a bar: 53 bits is precision enough"
    )]
    pub(super) fn used(self) -> f64 {
        1.0 - self.free as f64 / self.total as f64
    }

    pub(super) fn level(self) -> SpaceLevel {
        let free = 1.0 - self.used();
        if free < CRITICAL_SPACE {
            SpaceLevel::Critical
        } else if free < LOW_SPACE {
            SpaceLevel::Low
        } else {
            SpaceLevel::Fine
        }
    }
}

/// A size as Explorer shows one: in units of 1024, with one decimal under 10 and none from there,
/// and no ".0". Unit names are the same in every language Windows has, so they are not translated.
#[expect(
    clippy::cast_precision_loss,
    reason = "a size to read, to three figures at most"
)]
pub(super) fn size_text(bytes: u64) -> String {
    const UNITS: [&str; 6] = ["KB", "MB", "GB", "TB", "PB", "EB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    // 1023.95 KB would round to "1024 KB": that is 1 MB.
    while value >= 1023.95 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let text = if value < 9.95 {
        format!("{value:.1}")
    } else {
        format!("{value:.0}")
    };
    let text = text.strip_suffix(".0").unwrap_or(&text);
    format!("{text} {}", UNITS[unit])
}

/// Which thing a list item is, so that the selection stays on it when the list changes.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    /// A profile.
    Profile(Uuid),
    /// An entry of [`Config::unreadable`], by its place there, as it may have no id.
    Unreadable(usize),
    /// A network drive mapped outside DriveMount (FR-SMB-09), by its letter.
    External(DriveLetter),
}

/// How Windows last saw an external drive (spec §5.9). The app never checks it itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExternalStatus {
    /// Connected, as far as Windows knows.
    Mapped,
    /// Windows is connecting to its server again.
    Reconnecting,
    /// Windows has lost its server.
    Disconnected,
    /// Remembered, and connected when it is next opened.
    NotConnected,
}

/// A network drive mapped outside DriveMount: by `net use`, Explorer or another program (FR-SMB-09).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ExternalDrive {
    /// Its letter.
    pub letter: DriveLetter,
    /// What it is mapped to, as `\\nas\photos`.
    pub unc: String,
    /// The network provider, as Windows names it.
    pub provider: String,
    /// Its state, as Windows reports it.
    pub status: ExternalStatus,
    /// For an SMB drive, the user it was made as.
    pub user: Option<String>,
    /// Whether it is an SMB drive, which a profile can take over (FR-SMB-10).
    pub smb: bool,
    /// Whether Windows maps it again at each sign-in.
    pub remembered: bool,
}

/// What a row's button does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Primary {
    /// *Mount*.
    Mount,
    /// *Cancel*.
    Cancel,
    /// *Unmount*.
    Unmount,
    /// *Retry*, which mounts.
    Retry,
}

/// What a row has to say beyond its state, on its page and in its tooltip.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Line {
    /// There is none.
    None,
    /// "Y: (Z: was in use)" (FR-MNT-04).
    LetterMoved {
        /// Where it is.
        letter: DriveLetter,
        /// Where it wanted to be.
        wanted: DriveLetter,
    },
    /// It breaks a rule of spec §7.3, so it cannot be mounted until edited.
    NeedsCorrecting,
    /// Why it is in *Error*.
    Failed(MountError),
    /// E-RAM-SAVE: a mounted RAM disk's last save failed, and the drive stays up (FR-RAM-06).
    SaveFailed {
        /// Its letter.
        letter: DriveLetter,
        /// Windows' words for why.
        reason: String,
        /// When the image kept was saved, if there is one.
        kept: Option<SystemTime>,
        /// The disk its image folder is on, as `D:` or `\\nas\share`.
        disk: String,
    },
}

/// A profile's row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ProfileItem {
    /// The profile.
    pub id: Uuid,
    /// Its name.
    pub name: String,
    /// `user@host:path`. Nothing for a RAM disk, whose tag says what there is to say.
    pub address: String,
    /// "SSH", "SMB" or "NFS", as the dialog names them, or "RAM · 4 GB" with the disk's size (spec
    /// §7.1). Shown as a tag on its row.
    pub tag: String,
    /// The letter it is on, or the one it asks for.
    pub letter: Option<DriveLetter>,
    /// Whether it is on that letter now. Otherwise it is dimmed.
    pub letter_is_live: bool,
    /// Its state.
    pub state: MountState,
    /// The line under it.
    pub line: Line,
    /// Its button.
    pub primary: Primary,
    /// Whether its button works now.
    pub primary_enabled: bool,
    /// The room left on its drive, while it has one and Windows could say.
    pub space: Option<DriveSpace>,
    /// Whether that reading is from before the drive was lost or began to go, so is shown dimmed.
    pub space_is_stale: bool,
    /// Whether it can be opened in Explorer.
    pub can_open: bool,
    /// The folder on the drive Explorer opens at: an SMB profile's sub-path, else empty.
    pub folder: String,
    /// Whether it can be deleted.
    pub can_delete: bool,
    /// While its image loads, how far it has got, 0 to 100 (FR-RAM-07).
    pub loading: Option<u8>,
    /// Whether *Mount empty* is offered: its image could not be used (FR-RAM-07, OD-12).
    pub can_mount_empty: bool,
    /// While a mounted RAM disk's image is being saved, how far it has got, 0 to 100 (FR-RAM-05).
    pub saving: Option<u8>,
    /// Whether a mounted RAM disk's last save failed: the *Error* icon, on a drive that is up.
    pub save_failed: bool,
}

/// What a list item is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Body {
    /// A profile.
    Profile(Box<ProfileItem>),
    /// A drive mapped outside DriveMount, shown only (FR-SMB-09).
    External(ExternalDrive),
    /// An entry of the file that the model cannot hold.
    Unreadable {
        /// Its name, if it has one.
        name: Option<String>,
        /// What is wrong with it.
        problem: String,
        /// Whether it can be deleted.
        can_delete: bool,
    },
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Item {
    /// What the selection knows it by.
    pub key: Key,
    /// What it shows.
    pub body: Body,
}

impl Item {
    /// How high it is, in logical pixels.
    #[expect(
        clippy::unused_self,
        reason = "rows were not always one height, and may not stay so"
    )]
    pub(super) const fn height(&self) -> f32 {
        ROW_HEIGHT
    }
}

/// The status bar's counts (spec §7.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Counts {
    /// *Mounted*.
    pub mounted: usize,
    /// *Connecting*.
    pub connecting: usize,
    /// *Reconnecting*.
    pub reconnecting: usize,
    /// *Error*.
    pub failed: usize,
}

/// Everything the list is made from.
#[derive(Debug, Default)]
pub(super) struct ListState {
    config: Config,
    invalid: BTreeSet<Uuid>,
    status: HashMap<Uuid, (MountState, Option<MountDetail>)>,
    selected: Option<Key>,
    /// Where the selection was, so that it can stay near there when its row goes.
    selected_place: usize,
    can_mount: bool,
    read_only: bool,
    /// What Windows last listed, whether or not FR-SET-09 shows them.
    externals: Vec<ExternalDrive>,
    /// The room left on each mounted drive, by profile, and the letter it was read on.
    space: HashMap<Uuid, (DriveLetter, DriveSpace)>,
    /// The mounted RAM disks that hold data (FR-RAM-04), and those connecting whose image does.
    holding_data: HashSet<Uuid>,
    /// The RAM disks loading their images, and how far they have got (FR-RAM-07).
    loading: HashMap<Uuid, u8>,
    /// How the RAM disks that keep an image have saved (FR-RAM-05, FR-RAM-06).
    saves: HashMap<Uuid, RamSaves>,
}

/// How a RAM disk has saved, as the engine follows it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(super) struct RamSaves {
    /// While it saves, how far it has got. Only while mounted.
    pub saving: Option<u8>,
    /// When its image was saved, also once it is unmounted. `None`: never, or not known.
    pub last_saved: Option<SystemTime>,
    /// Why its last save failed. Only while mounted.
    pub failed: Option<String>,
}

impl ListState {
    /// An empty list, with mounting allowed.
    pub(super) fn new() -> Self {
        Self {
            can_mount: true,
            ..Self::default()
        }
    }

    /// What is in the file. A profile keeps its state across this, as a Save does not change it.
    pub(super) fn set_config(&mut self, config: Config) {
        self.invalid = config
            .invalid_profiles(drivemount_win::memory::physical())
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        self.status
            .retain(|id, _| config.profiles.iter().any(|profile| profile.id == *id));
        self.space
            .retain(|id, _| config.profiles.iter().any(|profile| profile.id == *id));
        self.holding_data
            .retain(|id| config.profiles.iter().any(|profile| profile.id == *id));
        self.config = config;
        self.settle_selection();
    }

    /// Whether WinFsp can be used (FR-APP-06). Without it only SMB profiles can mount (FR-SMB-08).
    pub(super) fn set_can_mount(&mut self, can_mount: bool) {
        self.can_mount = can_mount;
    }

    /// The network drives mapped outside DriveMount, sorted by letter (FR-SMB-09). Returns whether
    /// that changed what Windows lists, so that the list is only redrawn when it did.
    pub(super) fn set_externals(&mut self, externals: Vec<ExternalDrive>) -> bool {
        if externals == self.externals {
            return false;
        }
        self.externals = externals;
        self.settle_selection();
        true
    }

    /// Whether the list shows other network drives (FR-SET-09).
    pub(super) const fn shows_externals(&self) -> bool {
        self.config.settings.show_other_drives
    }

    /// An external drive's row, by its letter.
    pub(super) fn external(&self, letter: DriveLetter) -> Option<&ExternalDrive> {
        self.externals
            .iter()
            .find(|drive| drive.letter == letter)
            .filter(|_| self.shows_externals())
    }

    /// Whether the file can be written. If not, nothing can be added or deleted.
    pub(super) fn set_read_only(&mut self, read_only: bool) {
        self.read_only = read_only;
    }

    /// Whether anything can be added.
    pub(super) fn profile(&self, id: Uuid) -> Option<&Profile> {
        self.config.profiles.iter().find(|profile| profile.id == id)
    }

    pub(super) fn profiles(&self) -> &[Profile] {
        &self.config.profiles
    }

    /// The settings in use.
    pub(super) const fn settings(&self) -> &Settings {
        &self.config.settings
    }

    /// Settings changed on the settings page, in use before they are saved.
    pub(super) fn set_settings(&mut self, settings: Settings) {
        self.config.settings = settings;
        self.settle_selection();
    }

    /// Whether the close button hides the window to the tray (FR-APP-02).
    pub(super) const fn close_to_tray(&self) -> bool {
        self.config.settings.close_to_tray
    }

    pub(super) const fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// Whether connection fields are locked (FR-PROF-08).
    pub(super) fn is_in_use(&self, id: Uuid) -> bool {
        matches!(
            self.state_of(id),
            MountState::Connecting
                | MountState::Mounted
                | MountState::Reconnecting
                | MountState::Unmounting
        )
    }

    pub(super) const fn can_add(&self) -> bool {
        !self.read_only
    }

    /// A state from the manager, and what the user should hear of it, if anything.
    pub(super) fn apply(&mut self, event: &MountEvent) -> Option<Notice> {
        let notice = notice(self.status.get(&event.id), event);
        self.status
            .insert(event.id, (event.state.clone(), event.detail));
        // A reading belongs to the drive it was read on.
        let live = live_letter(&event.state, event.detail);
        if self
            .space
            .get(&event.id)
            .is_some_and(|(letter, _)| Some(*letter) != live)
        {
            self.space.remove(&event.id);
        }
        // What a disk held went with its drive. While it connects, its image may already hold
        // something, which it will hold once mounted.
        let connecting = matches!(event.state, MountState::Connecting);
        if live.is_none() && !connecting {
            self.holding_data.remove(&event.id);
        }
        if !connecting {
            self.loading.remove(&event.id);
        }
        if live.is_none()
            && let Some(saves) = self.saves.get_mut(&event.id)
        {
            saves.saving = None;
            saves.failed = None;
        }
        notice
    }

    /// How a RAM disk's saves go, as the engine follows them. Gives whether a failure starts here,
    /// which is worth a toast (FR-NOT-01): a failure repeated, as by the timer, is not.
    pub(super) fn set_saves(&mut self, id: Uuid, saves: RamSaves) -> bool {
        let live = self
            .status
            .get(&id)
            .is_some_and(|(state, detail)| live_letter(state, *detail).is_some());
        let saves = if live {
            saves
        } else {
            RamSaves {
                last_saved: saves.last_saved,
                ..RamSaves::default()
            }
        };
        let had_failed = self.saves.get(&id).is_some_and(|old| old.failed.is_some());
        let fails = saves.failed.is_some();
        self.saves.insert(id, saves);
        fails && !had_failed
    }

    /// When a RAM disk's image was last saved, if known.
    pub(super) fn last_saved(&self, id: Uuid) -> Option<SystemTime> {
        self.saves.get(&id).and_then(|saves| saves.last_saved)
    }

    /// Whether a mounted RAM disk is saving now.
    pub(super) fn is_saving(&self, id: Uuid) -> bool {
        self.saves
            .get(&id)
            .is_some_and(|saves| saves.saving.is_some())
    }

    /// E-RAM-SAVE for a mounted RAM disk whose last save failed: its line.
    pub(super) fn save_failure(&self, id: Uuid) -> Option<Line> {
        let saves = self.saves.get(&id)?;
        let reason = saves.failed.clone()?;
        let (state, detail) = self.status.get(&id)?;
        let letter = live_letter(state, *detail)?;
        let disk = self.profile(id).map(image_disk).unwrap_or_default();
        Some(Line::SaveFailed {
            letter,
            reason,
            kept: saves.last_saved,
            disk,
        })
    }

    /// Whether a mounted RAM disk holds data, as the engine follows it.
    pub(super) fn set_holds_data(&mut self, id: Uuid, holds_data: bool) {
        let mounted = self.status.get(&id).is_some_and(|(state, detail)| {
            live_letter(state, *detail).is_some() || matches!(state, MountState::Connecting)
        });
        if holds_data && mounted {
            self.holding_data.insert(id);
        } else {
            self.holding_data.remove(&id);
        }
    }

    /// How far a connecting RAM disk's image has loaded, as the engine follows it; `None` once it
    /// is done.
    pub(super) fn set_loading(&mut self, id: Uuid, loading: Option<u8>) {
        let connecting = matches!(self.status.get(&id), Some((MountState::Connecting, _)));
        match loading {
            Some(percent) if connecting => {
                self.loading.insert(id, percent);
            }
            _ => {
                self.loading.remove(&id);
            }
        }
    }

    /// The letter whose contents unmounting this profile would lose: a mounted RAM disk that holds
    /// data in a mode that keeps none (FR-RAM-04, spec §7.4.4). `None` for anything else.
    pub(super) fn losing_contents(&self, id: Uuid) -> Option<DriveLetter> {
        let Protocol::Ram(ram) = &self.profile(id)?.protocol else {
            return None;
        };
        if !ram.persistence.loses_contents() || !self.holding_data.contains(&id) {
            return None;
        }
        let (state, detail) = self.status.get(&id)?;
        live_letter(state, *detail)
    }

    /// The letters [`losing_contents`](Self::losing_contents) gives for these profiles, in order.
    pub(super) fn letters_losing_contents(&self, ids: &[Uuid]) -> Vec<DriveLetter> {
        let mut letters: Vec<_> = ids
            .iter()
            .filter_map(|id| self.losing_contents(*id))
            .collect();
        letters.sort_unstable();
        letters
    }

    /// The mounted drives whose room left is worth reading: each profile that is *Mounted*, and its
    /// letter.
    pub(super) fn drives_to_measure(&self) -> Vec<(Uuid, DriveLetter)> {
        self.config
            .profiles
            .iter()
            .filter_map(|profile| {
                let (state, detail) = self.status.get(&profile.id)?;
                match state {
                    MountState::Mounted => Some((profile.id, detail.as_ref()?.letter)),
                    _ => None,
                }
            })
            .collect()
    }

    /// What Windows said of the room left on a profile's drive, read on `letter`; `None` if it could
    /// not say. Kept only while the profile is still on that letter. Returns whether the list changed.
    pub(super) fn set_space(
        &mut self,
        id: Uuid,
        letter: DriveLetter,
        space: Option<DriveSpace>,
    ) -> bool {
        let live = self
            .status
            .get(&id)
            .and_then(|(state, detail)| live_letter(state, *detail));
        if live != Some(letter) {
            return false;
        }
        let before = self.space.get(&id).map(|(_, space)| *space);
        match space {
            Some(space) => {
                self.space.insert(id, (letter, space));
            }
            None => {
                self.space.remove(&id);
            }
        }
        before != space
    }

    /// Whether toasts are on (FR-NOT-03).
    pub(super) const fn notifications(&self) -> bool {
        self.config.settings.notifications
    }

    /// Whether toasts play a sound (FR-SET-08).
    pub(super) const fn notification_sound(&self) -> bool {
        self.config.settings.notification_sound
    }

    /// Selects a profile's row. Returns whether there is one.
    pub(super) fn select_profile(&mut self, id: Uuid) -> bool {
        let key = Key::Profile(id);
        let Some(place) = self.items().iter().position(|item| item.key == key) else {
            return false;
        };
        self.selected = Some(key);
        self.selected_place = place;
        true
    }

    /// The selection.
    pub(super) const fn selected(&self) -> Option<&Key> {
        self.selected.as_ref()
    }

    /// Selects a line of the list.
    pub(super) fn select_place(&mut self, place: usize) {
        if let Some(item) = self.items().into_iter().nth(place) {
            self.selected = Some(item.key);
            self.selected_place = place;
        }
    }

    /// Moves the selection. From nothing selected, it goes to one end.
    pub(super) fn move_selection(&mut self, delta: i32) {
        let items = self.items();
        let Some(last) = items.len().checked_sub(1) else {
            return;
        };
        let place = match self.selected_place_in(&items) {
            Some(place) if delta < 0 => place.saturating_sub(1),
            Some(place) => (place + 1).min(last),
            None if delta < 0 => last,
            None => 0,
        };
        self.selected = Some(items[place].key.clone());
        self.selected_place = place;
    }

    fn selected_place_in(&self, items: &[Item]) -> Option<usize> {
        let selected = self.selected.as_ref()?;
        items.iter().position(|item| &item.key == selected)
    }

    /// Where the selection is now, in [`items`](Self::items).
    pub(super) fn selected_place(&self) -> Option<usize> {
        self.selected_place_in(&self.items())
    }

    /// Keeps a selection valid once the list has changed: near where it was if its row has gone.
    fn settle_selection(&mut self) {
        if self.selected.is_none() {
            return;
        }
        let items = self.items();
        if let Some(place) = self.selected_place_in(&items) {
            self.selected_place = place;
            return;
        }
        let place = self.selected_place.min(items.len().saturating_sub(1));
        self.selected = items.get(place).map(|item| item.key.clone());
        self.selected_place = place;
    }

    /// Whether the file has no connections at all, which is the empty state.
    pub(super) fn is_empty(&self) -> bool {
        self.config.profiles.is_empty() && self.config.unreadable.is_empty()
    }

    /// An entry of [`Config::unreadable`], by its place there.
    pub(super) fn unreadable(&self, place: usize) -> Option<&UnreadableProfile> {
        self.config.unreadable.get(place)
    }

    /// A profile's state.
    pub(super) fn state_of(&self, id: Uuid) -> MountState {
        self.status
            .get(&id)
            .map_or(MountState::Disconnected, |(state, _)| state.clone())
    }

    /// The list as it is now: rows by the drive letter they show, then by name, then what could not be read.
    /// Drives mapped outside DriveMount go among them by their letter, after a profile on the same
    /// one (spec §7.1), while FR-SET-09 shows them.
    pub(super) fn items(&self) -> Vec<Item> {
        let mut shown: Vec<(SortKey, Item)> = self
            .config
            .profiles
            .iter()
            .map(|profile| {
                let item = Item {
                    key: Key::Profile(profile.id),
                    body: Body::Profile(Box::new(self.profile_item(profile))),
                };
                (self.sort_key(profile), item)
            })
            .collect();
        if self.shows_externals() {
            shown.extend(self.externals.iter().map(|drive| {
                let key = (
                    false,
                    Some(drive.letter),
                    true,
                    String::new(),
                    String::new(),
                );
                let item = Item {
                    key: Key::External(drive.letter),
                    body: Body::External(drive.clone()),
                };
                (key, item)
            }));
        }
        shown.sort_by(|(a, _), (b, _)| a.cmp(b));

        let mut items = Vec::with_capacity(shown.len() + self.config.unreadable.len());
        items.extend(shown.into_iter().map(|(_, item)| item));
        for (place, entry) in self.config.unreadable.iter().enumerate() {
            items.push(Item {
                key: Key::Unreadable(place),
                body: Body::Unreadable {
                    name: entry.name.clone(),
                    problem: entry.problem.clone(),
                    can_delete: !self.read_only,
                },
            });
        }
        items
    }

    /// By the letter the row shows, D to Z: the one a mounted profile holds, else the one it asks for,
    /// with rows that have neither last. Then by name ignoring case, with the exact text breaking
    /// ties, so that the order never depends on the file's. A row moves when it is mounted or
    /// unmounted. Only case is ignored in names: `Ż` comes after `z`, as sorting by language needs
    /// tables this program has no other use for.
    fn sort_key(&self, profile: &Profile) -> SortKey {
        let live = self
            .status
            .get(&profile.id)
            .and_then(|(state, detail)| live_letter(state, *detail));
        let wanted = match profile.drive {
            DriveChoice::Letter(letter) => Some(letter),
            DriveChoice::Auto => None,
        };
        let letter = live.or(wanted);
        (
            letter.is_none(),
            letter,
            false,
            profile.name.to_lowercase(),
            profile.name.clone(),
        )
    }

    fn profile_item(&self, profile: &Profile) -> ProfileItem {
        let (state, detail) = self
            .status
            .get(&profile.id)
            .cloned()
            .unwrap_or((MountState::Disconnected, None));
        let invalid = self.invalid.contains(&profile.id);
        let live_letter = live_letter(&state, detail);
        let wanted = match profile.drive {
            DriveChoice::Auto => None,
            DriveChoice::Letter(letter) => Some(letter),
        };
        let save_failure = self.save_failure(profile.id);
        let line = match (&state, detail) {
            (MountState::Error(error), _) => Line::Failed(error.clone()),
            _ if save_failure.is_some() => save_failure.clone().unwrap_or(Line::None),
            (
                MountState::Mounted | MountState::Reconnecting | MountState::Unmounting,
                Some(MountDetail {
                    letter,
                    instead_of: Some(wanted),
                }),
            ) => Line::LetterMoved { letter, wanted },
            _ if invalid => Line::NeedsCorrecting,
            _ => Line::None,
        };
        let can_start = self.can_start(profile) && !invalid;
        let (primary, primary_enabled) = match state {
            MountState::Disconnected => (Primary::Mount, can_start),
            MountState::Error(_) => (Primary::Retry, can_start),
            MountState::Connecting => (Primary::Cancel, true),
            // Not while it saves (spec §7.1).
            MountState::Mounted | MountState::Reconnecting => {
                (Primary::Unmount, !self.is_saving(profile.id))
            }
            MountState::Unmounting => (Primary::Unmount, false),
        };
        let saving = live_letter
            .and_then(|_| self.saves.get(&profile.id))
            .and_then(|saves| saves.saving);
        ProfileItem {
            id: profile.id,
            name: profile.name.clone(),
            address: address_of(profile),
            tag: match &profile.protocol {
                Protocol::Sftp(_) => "SSH".to_owned(),
                Protocol::Smb(_) => "SMB".to_owned(),
                Protocol::Nfs(_) => "NFS".to_owned(),
                Protocol::Ram(ram) => format!("RAM · {}", size_text(ram.size_bytes())),
            },
            letter: live_letter.or(wanted),
            letter_is_live: live_letter.is_some(),
            space: self
                .space
                .get(&profile.id)
                .filter(|(letter, _)| Some(*letter) == live_letter)
                .map(|(_, space)| *space),
            space_is_stale: !matches!(state, MountState::Mounted),
            can_open: matches!(state, MountState::Mounted) && live_letter.is_some(),
            folder: match &profile.protocol {
                Protocol::Smb(smb) => smb.sub_path.clone(),
                Protocol::Sftp(_) | Protocol::Nfs(_) | Protocol::Ram(_) => String::new(),
            },
            loading: matches!(state, MountState::Connecting)
                .then(|| self.loading.get(&profile.id).copied())
                .flatten(),
            can_mount_empty: matches!(
                &state,
                MountState::Error(MountError::RamImage { problem, .. }) if problem.can_mount_empty()
            ) && can_start,
            saving,
            save_failed: save_failure.is_some(),
            state,
            line,
            primary,
            primary_enabled,
            can_delete: !self.read_only,
        }
    }

    /// Whether a mount of this profile can start: SFTP needs WinFsp, SMB does not (FR-SMB-08).
    fn can_start(&self, profile: &Profile) -> bool {
        self.can_mount || matches!(profile.protocol, Protocol::Smb(_))
    }

    /// What *Mount all* acts on: every unmounted profile (FR-MNT-09).
    pub(super) fn mountable(&self) -> Vec<Uuid> {
        self.config
            .profiles
            .iter()
            .filter(|profile| {
                self.can_start(profile)
                    && !self.invalid.contains(&profile.id)
                    && matches!(
                        self.state_of(profile.id),
                        MountState::Disconnected | MountState::Error(_)
                    )
            })
            .map(|profile| profile.id)
            .collect()
    }

    /// What *Unmount all* acts on: everything (FR-MNT-09). A profile that is connecting is included,
    /// as the manager takes that to mean cancel, and one that is reconnecting, which stops trying.
    pub(super) fn unmountable(&self) -> Vec<Uuid> {
        self.config
            .profiles
            .iter()
            .filter(|profile| {
                matches!(
                    self.state_of(profile.id),
                    MountState::Connecting | MountState::Mounted | MountState::Reconnecting
                )
            })
            .map(|profile| profile.id)
            .collect()
    }

    /// The letters DriveMount's own drives are on now.
    pub(super) fn live_letters(&self) -> Vec<DriveLetter> {
        self.status
            .values()
            .filter_map(|(state, detail)| live_letter(state, *detail))
            .collect()
    }

    /// The status bar's numbers.
    pub(super) fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for profile in &self.config.profiles {
            match self.state_of(profile.id) {
                MountState::Mounted => counts.mounted += 1,
                MountState::Connecting => counts.connecting += 1,
                MountState::Reconnecting => counts.reconnecting += 1,
                MountState::Error(_) => counts.failed += 1,
                MountState::Disconnected | MountState::Unmounting => {}
            }
        }
        counts
    }
}

/// No letter last, then the letter, then a profile before an external drive, then the name.
type SortKey = (bool, Option<DriveLetter>, bool, String, String);

/// The disk a RAM disk's image folder is on, for E-RAM-SAVE's "Free some space on D:": the drive or
/// share at the start of its path, or the whole folder when it has none.
fn image_disk(profile: &Profile) -> String {
    let Protocol::Ram(ram) = &profile.protocol else {
        return String::new();
    };
    let Some(folder) = ram.image_dir_or_default(profile.id) else {
        return String::new();
    };
    disk_of(&folder)
}

fn disk_of(folder: &Path) -> String {
    match folder.components().next() {
        Some(Component::Prefix(prefix)) => prefix.as_os_str().to_string_lossy().into_owned(),
        _ => folder.display().to_string(),
    }
}

fn live_letter(state: &MountState, detail: Option<MountDetail>) -> Option<DriveLetter> {
    match state {
        MountState::Mounted | MountState::Reconnecting | MountState::Unmounting => {
            detail.map(|detail| detail.letter)
        }
        MountState::Disconnected | MountState::Connecting | MountState::Error(_) => None,
    }
}

/// `user@host:path`, as in the mock-up, with a port other than 22 after the host. For SMB, the UNC
/// path with the sub-path, where Explorer opens; for NFS, `server:/export`.
fn address_of(profile: &Profile) -> String {
    let sftp = match &profile.protocol {
        Protocol::Sftp(sftp) => sftp,
        Protocol::Smb(smb) => return smb.unc_with_sub_path(),
        Protocol::Nfs(nfs) => return nfs.address(),
        // Its tag has its size, and it has no address.
        Protocol::Ram(_) => return String::new(),
    };
    let host = if sftp.host.contains(':') {
        format!("[{}]", sftp.host)
    } else {
        sftp.host.clone()
    };
    let (user, path) = (&sftp.username, &sftp.remote_path);
    if sftp.port == DEFAULT_PORT {
        format!("{user}@{host}:{path}")
    } else {
        format!("{user}@{host}:{}:{path}", sftp.port)
    }
}

#[cfg(test)]
mod tests {
    use drivemount_core::profile::{SftpAuth, SftpProfile};
    use drivemount_vfs::ConnectError;

    use super::*;

    fn profile(name: &str) -> Profile {
        let host = format!("{}.example.com", name.to_lowercase());
        let sftp = SftpProfile::new(host, "me", SftpAuth::Agent);
        Profile::new(name, Protocol::Sftp(sftp))
    }

    fn state_with(profiles: Vec<Profile>) -> ListState {
        let mut state = ListState::new();
        state.set_config(Config {
            profiles,
            ..Config::default()
        });
        state
    }

    fn letter(letter: char) -> DriveLetter {
        DriveLetter::new(letter).unwrap()
    }

    fn mounted(id: Uuid, on: char) -> MountEvent {
        MountEvent {
            id,
            state: MountState::Mounted,
            detail: Some(MountDetail {
                letter: letter(on),
                instead_of: None,
            }),
        }
    }

    fn reconnecting(id: Uuid, on: char) -> MountEvent {
        MountEvent {
            state: MountState::Reconnecting,
            ..mounted(id, on)
        }
    }

    fn in_state(id: Uuid, state: MountState) -> MountEvent {
        MountEvent {
            id,
            state,
            detail: None,
        }
    }

    fn names(state: &ListState) -> Vec<String> {
        state
            .items()
            .iter()
            .map(|item| match &item.body {
                Body::Profile(row) => row.name.clone(),
                Body::Unreadable { name, .. } => format!("? {}", name.as_deref().unwrap_or("-")),
                Body::External(drive) => format!("ext {}", drive.letter),
            })
            .collect()
    }

    fn row(state: &ListState, id: Uuid) -> ProfileItem {
        state
            .items()
            .into_iter()
            .find_map(|item| match item.body {
                Body::Profile(row) if row.id == id => Some(*row),
                Body::Profile(_) | Body::Unreadable { .. } | Body::External(_) => None,
            })
            .unwrap()
    }

    #[test]
    fn rows_with_the_same_letter_are_by_name_ignoring_case() {
        let state = state_with(vec![
            profile("Zeta"),
            profile("beta"),
            profile("alpha"),
            profile("Alpha"),
        ]);
        assert_eq!(names(&state), ["Alpha", "alpha", "beta", "Zeta"]);
    }

    #[test]
    fn rows_are_by_the_letter_they_ask_for_with_auto_last() {
        let on = |name: &str, drive: DriveChoice| {
            let mut profile = profile(name);
            profile.drive = drive;
            profile
        };
        let state = state_with(vec![
            on("A-auto", DriveChoice::Auto),
            on("Z-on-z", DriveChoice::Letter(letter('Z'))),
            on("B-on-e", DriveChoice::Letter(letter('E'))),
            on("C-on-e", DriveChoice::Letter(letter('e'))),
            on("D-on-d", DriveChoice::Letter(letter('D'))),
        ]);
        assert_eq!(
            names(&state),
            ["D-on-d", "B-on-e", "C-on-e", "Z-on-z", "A-auto"]
        );
    }

    #[test]
    fn a_mounted_auto_row_is_where_its_letter_puts_it() {
        let auto = profile("A-auto");
        let id = auto.id;
        let mut fixed = profile("B-on-e");
        fixed.drive = DriveChoice::Letter(letter('E'));
        let mut state = state_with(vec![auto, fixed]);
        assert_eq!(names(&state), ["B-on-e", "A-auto"]);

        state.apply(&mounted(id, 'W'));
        assert_eq!(names(&state), ["B-on-e", "A-auto"]);

        state.apply(&mounted(id, 'D'));
        assert_eq!(names(&state), ["A-auto", "B-on-e"]);
    }

    #[test]
    fn each_state_has_the_button_of_the_table() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        let failed = MountState::Error(MountError::NoFreeLetter);
        for (event, primary, enabled) in [
            (in_state(id, MountState::Disconnected), Primary::Mount, true),
            (in_state(id, MountState::Connecting), Primary::Cancel, true),
            (mounted(id, 'Z'), Primary::Unmount, true),
            (reconnecting(id, 'Z'), Primary::Unmount, true),
            (
                in_state(id, MountState::Unmounting),
                Primary::Unmount,
                false,
            ),
            (in_state(id, failed), Primary::Retry, true),
        ] {
            state.apply(&event);
            let row = row(&state, id);
            assert_eq!(
                (row.primary, row.primary_enabled),
                (primary, enabled),
                "{event:?}"
            );
        }
    }

    #[test]
    fn without_winfsp_only_starting_a_mount_is_off() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        state.set_can_mount(false);
        assert!(!row(&state, id).primary_enabled);
        state.apply(&in_state(id, MountState::Error(MountError::WinFspMissing)));
        assert!(!row(&state, id).primary_enabled);
        assert!(state.mountable().is_empty());
        state.apply(&in_state(id, MountState::Connecting));
        assert!(row(&state, id).primary_enabled);
        state.apply(&mounted(id, 'Z'));
        assert!(row(&state, id).primary_enabled);
    }

    /// FR-SMB-08: Windows maps a share itself.
    #[test]
    fn without_winfsp_an_smb_profile_still_mounts() {
        use drivemount_core::profile::{SmbAuth, SmbProfile};

        let share = Profile::new(
            "share",
            Protocol::Smb(SmbProfile::new("nas", "media", "me", SmbAuth::Ask)),
        );
        let (share_id, ssh) = (share.id, profile("ssh"));
        let ssh_id = ssh.id;
        let mut state = state_with(vec![share, ssh]);
        state.set_can_mount(false);
        assert!(row(&state, share_id).primary_enabled);
        assert!(!row(&state, ssh_id).primary_enabled);
        assert_eq!(state.mountable(), [share_id]);
    }

    /// An NFS drive is a WinFsp drive, as an SSH one is (FR-APP-06), and its row says what it mounts.
    #[test]
    fn an_nfs_row_shows_its_export_and_needs_winfsp() {
        use drivemount_core::profile::NfsProfile;

        let export = Profile::new(
            "data",
            Protocol::Nfs(NfsProfile::new("nas", "/volume1/data")),
        );
        let id = export.id;
        let mut state = state_with(vec![export, profile("ssh")]);
        let item = row(&state, id);
        assert_eq!(item.tag, "NFS");
        assert_eq!(item.address, "nas:/volume1/data");
        assert_eq!(item.folder, "");
        assert_eq!(row(&state, state.profiles()[1].id).tag, "SSH");

        state.set_can_mount(false);
        assert!(!row(&state, id).primary_enabled);
        assert!(state.mountable().is_empty());
    }

    /// Spec §7.1: a muted tag with its size in Explorer's units, and no address; a RAM drive needs
    /// WinFsp too.
    #[test]
    fn a_ram_row_shows_its_size_in_its_tag_and_needs_winfsp() {
        use drivemount_core::profile::RamProfile;

        let disk = |size_mib| Profile::new("Scratch", Protocol::Ram(RamProfile::new(size_mib)));
        let (big, small, odd) = (disk(4096), disk(512), disk(1536));
        let ids = [big.id, small.id, odd.id];
        let mut state = state_with(vec![big, small, odd]);
        let tags: Vec<String> = ids.iter().map(|id| row(&state, *id).tag).collect();
        assert_eq!(tags, ["RAM · 4 GB", "RAM · 512 MB", "RAM · 1.5 GB"]);
        assert_eq!(row(&state, ids[0]).address, "");

        state.set_can_mount(false);
        assert!(!row(&state, ids[0]).primary_enabled);
    }

    #[test]
    fn the_letter_is_the_live_one_when_mounted_and_the_preferred_one_otherwise() {
        let mut asked = profile("a");
        asked.drive = DriveChoice::Letter(letter('X'));
        let id = asked.id;
        let auto = profile("b");
        let auto_id = auto.id;
        let mut state = state_with(vec![asked, auto]);

        let row_a = row(&state, id);
        assert_eq!(
            (row_a.letter, row_a.letter_is_live),
            (Some(letter('X')), false)
        );
        assert!(!row_a.can_open);
        assert_eq!(row(&state, auto_id).letter, None);

        state.apply(&mounted(id, 'X'));
        state.apply(&mounted(auto_id, 'Z'));
        let row_a = row(&state, id);
        assert_eq!(
            (row_a.letter, row_a.letter_is_live),
            (Some(letter('X')), true)
        );
        assert!(row_a.can_open);
        let row_b = row(&state, auto_id);
        assert_eq!(
            (row_b.letter, row_b.letter_is_live),
            (Some(letter('Z')), true)
        );
    }

    #[test]
    fn a_moved_letter_and_an_error_each_have_a_line_and_the_row_stays_one_high() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        assert_eq!(row(&state, id).line, Line::None);
        assert_eq!(state.items()[0].height(), ROW_HEIGHT);

        state.apply(&MountEvent {
            id,
            state: MountState::Mounted,
            detail: Some(MountDetail {
                letter: letter('Y'),
                instead_of: Some(letter('Z')),
            }),
        });
        assert_eq!(
            row(&state, id).line,
            Line::LetterMoved {
                letter: letter('Y'),
                wanted: letter('Z'),
            }
        );
        assert_eq!(state.items()[0].height(), ROW_HEIGHT);

        let error = MountError::Connect(ConnectError::SftpUnavailable);
        state.apply(&in_state(id, MountState::Error(error.clone())));
        assert_eq!(row(&state, id).line, Line::Failed(error));
    }

    #[test]
    fn a_profile_that_breaks_a_rule_says_so_and_cannot_be_mounted() {
        let mut broken = profile("a");
        let Protocol::Sftp(sftp) = &mut broken.protocol else {
            panic!("not SFTP");
        };
        sftp.keepalive_secs = 9999;
        let id = broken.id;
        let state = state_with(vec![broken]);
        let row = row(&state, id);
        assert_eq!(row.line, Line::NeedsCorrecting);
        assert!(!row.primary_enabled);
        assert!(state.mountable().is_empty());
    }

    #[test]
    fn mount_all_takes_what_is_unmounted_and_unmount_all_what_is_up() {
        let idle = profile("idle");
        let failed = profile("failed");
        let up = profile("up");
        let connecting = profile("connecting");
        let (idle_id, failed_id, up_id, connecting_id) = (idle.id, failed.id, up.id, connecting.id);
        let mut state = state_with(vec![idle, failed, up, connecting]);
        state.apply(&in_state(
            failed_id,
            MountState::Error(MountError::NoFreeLetter),
        ));
        state.apply(&mounted(up_id, 'Z'));
        state.apply(&in_state(connecting_id, MountState::Connecting));
        assert_eq!(state.mountable(), [idle_id, failed_id]);
        assert_eq!(state.unmountable(), [up_id, connecting_id]);
    }

    #[test]
    fn the_counts_cover_every_state() {
        let (a, b, c, d, e) = (
            profile("a"),
            profile("b"),
            profile("c"),
            profile("d"),
            profile("e"),
        );
        let (a_id, b_id, c_id, e_id) = (a.id, b.id, c.id, e.id);
        let mut state = state_with(vec![a, b, c, d, e]);
        state.apply(&mounted(a_id, 'Z'));
        state.apply(&in_state(b_id, MountState::Connecting));
        state.apply(&in_state(c_id, MountState::Error(MountError::NoFreeLetter)));
        state.apply(&reconnecting(e_id, 'Y'));
        assert_eq!(
            state.counts(),
            Counts {
                mounted: 1,
                connecting: 1,
                reconnecting: 1,
                failed: 1,
            }
        );
    }

    /// FR-REC-02: the drive is still there, so the row says where, and can be unmounted.
    #[test]
    fn a_reconnecting_row_keeps_its_letter_and_is_in_use() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        state.apply(&reconnecting(id, 'Q'));
        let row = row(&state, id);
        assert_eq!(row.letter, Some(letter('Q')));
        assert!(row.letter_is_live);
        assert!(!row.can_open, "Explorer would only wait on it");
        assert!(state.is_in_use(id));
        assert_eq!(state.unmountable(), [id]);
        assert!(state.mountable().is_empty());
    }

    #[test]
    fn a_moved_letter_is_still_said_while_reconnecting() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        let mut event = reconnecting(id, 'Y');
        event.detail = Some(MountDetail {
            letter: letter('Y'),
            instead_of: Some(letter('Z')),
        });
        state.apply(&event);
        assert_eq!(
            row(&state, id).line,
            Line::LetterMoved {
                letter: letter('Y'),
                wanted: letter('Z'),
            }
        );
    }

    #[test]
    fn the_selection_moves_stops_at_the_ends_and_starts_from_an_end() {
        let mut state = state_with(vec![profile("a"), profile("b"), profile("c")]);
        assert_eq!(state.selected_place(), None);
        state.move_selection(1);
        assert_eq!(state.selected_place(), Some(0));
        state.move_selection(-1);
        assert_eq!(state.selected_place(), Some(0));
        state.move_selection(1);
        state.move_selection(1);
        state.move_selection(1);
        assert_eq!(state.selected_place(), Some(2));

        let mut state = state_with(vec![profile("a"), profile("b")]);
        state.move_selection(-1);
        assert_eq!(state.selected_place(), Some(1));

        let mut state = state_with(Vec::new());
        state.move_selection(1);
        assert_eq!(state.selected_place(), None);
    }

    #[test]
    fn the_selection_follows_its_row_and_stays_near_when_the_row_goes() {
        let (a, b, c) = (profile("a"), profile("b"), profile("c"));
        let (b_id, c_id) = (b.id, c.id);
        let mut state = state_with(vec![a.clone(), b.clone(), c.clone()]);
        state.select_place(1);
        assert_eq!(state.selected(), Some(&Key::Profile(b_id)));

        let first = profile("0");
        state.set_config(Config {
            profiles: vec![first.clone(), a.clone(), b, c.clone()],
            ..Config::default()
        });
        assert_eq!(state.selected(), Some(&Key::Profile(b_id)));
        assert_eq!(state.selected_place(), Some(2));

        state.set_config(Config {
            profiles: vec![first, a, c],
            ..Config::default()
        });
        assert_eq!(state.selected(), Some(&Key::Profile(c_id)));

        state.set_config(Config::default());
        assert_eq!(state.selected(), None);
    }

    #[test]
    fn a_state_is_kept_across_a_save_and_goes_with_the_profile() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved.clone()]);
        state.apply(&mounted(id, 'Z'));

        let mut renamed = saved;
        renamed.name = "b".to_owned();
        state.set_config(Config {
            profiles: vec![renamed],
            ..Config::default()
        });
        assert_eq!(state.state_of(id), MountState::Mounted);

        state.set_config(Config::default());
        assert_eq!(state.state_of(id), MountState::Disconnected);
    }

    #[test]
    fn a_read_only_file_stops_adding_and_deleting_but_not_mounting() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        assert!(state.can_add());
        assert!(row(&state, id).can_delete);
        state.set_read_only(true);
        assert!(!state.can_add());
        let row = row(&state, id);
        assert!(!row.can_delete);
        assert!(row.primary_enabled);
        assert_eq!(state.mountable(), [id]);
    }

    #[test]
    fn an_address_shows_a_port_only_when_it_is_not_the_usual_one() {
        let mut saved = profile("a");
        let Protocol::Sftp(sftp) = &mut saved.protocol else {
            panic!("not SFTP");
        };
        sftp.host = "nas".to_owned();
        sftp.username = "marcin".to_owned();
        assert_eq!(address_of(&saved), "marcin@nas:~");

        let Protocol::Sftp(sftp) = &mut saved.protocol else {
            panic!("not SFTP");
        };
        sftp.port = 2222;
        sftp.remote_path = "/srv".to_owned();
        assert_eq!(address_of(&saved), "marcin@nas:2222:/srv");

        let Protocol::Sftp(sftp) = &mut saved.protocol else {
            panic!("not SFTP");
        };
        sftp.port = 22;
        sftp.host = "fe80::1".to_owned();
        assert_eq!(address_of(&saved), "marcin@[fe80::1]:/srv");
    }

    #[test]
    fn an_smb_address_is_its_unc_path_with_the_sub_path() {
        use drivemount_core::profile::{SmbAuth, SmbProfile};

        let mut smb = SmbProfile::new("nas", "media", "marcin", SmbAuth::Ask);
        smb.sub_path = "films".to_owned();
        let saved = Profile::new("a", Protocol::Smb(smb));
        assert_eq!(address_of(&saved), r"\\nas\media\films");
    }

    fn external(on: char) -> ExternalDrive {
        ExternalDrive {
            letter: letter(on),
            unc: format!("//nas/{on}"),
            provider: "Microsoft Windows Network".to_owned(),
            status: ExternalStatus::Mapped,
            user: None,
            smb: true,
            remembered: false,
        }
    }

    /// Spec §7.1: one list by letter, a profile before an external drive on its letter.
    #[test]
    fn external_drives_sort_among_the_profiles_by_letter() {
        let mut on_w = profile("Wanted");
        on_w.drive = DriveChoice::Letter(letter('W'));
        let mut on_z = profile("Zed");
        on_z.drive = DriveChoice::Letter(letter('Z'));
        let auto = profile("Auto");
        let mut state = state_with(vec![on_z, auto, on_w]);
        assert!(state.set_externals(vec![external('W'), external('X')]));
        assert_eq!(names(&state), ["Wanted", "ext W:", "ext X:", "Zed", "Auto"]);
    }

    #[test]
    fn the_same_listing_again_changes_nothing() {
        let mut state = state_with(vec![]);
        assert!(state.set_externals(vec![external('W')]));
        assert!(!state.set_externals(vec![external('W')]));
        let mut changed = external('W');
        changed.status = ExternalStatus::Disconnected;
        assert!(state.set_externals(vec![changed]));
    }

    /// FR-SET-09, and spec §7.1: never counted, mounted or unmounted.
    #[test]
    fn external_drives_are_shown_only_while_the_setting_is_on_and_never_counted() {
        let saved = profile("a");
        let mut state = state_with(vec![saved]);
        state.set_externals(vec![external('W')]);
        assert_eq!(names(&state), ["ext W:", "a"]);
        assert!(state.external(letter('W')).is_some());
        assert_eq!(state.counts(), Counts::default());
        assert!(state.unmountable().is_empty());
        assert!(!state.is_empty());

        state.select_place(0);
        let mut settings = state.settings().clone();
        settings.show_other_drives = false;
        state.set_settings(settings);
        assert_eq!(names(&state), ["a"]);
        assert!(state.external(letter('W')).is_none());
        assert_eq!(
            state.selected(),
            Some(&Key::Profile(state.profiles()[0].id))
        );
    }

    const GB: u64 = 1 << 30;

    fn space(total: u64, free: u64) -> DriveSpace {
        DriveSpace::known(total, free).unwrap()
    }

    #[test]
    fn sizes_read_as_in_explorer() {
        for (bytes, text) in [
            (0, "0 B"),
            (1023, "1023 B"),
            (1024, "1 KB"),
            (1536, "1.5 KB"),
            (10 * 1024 - 1, "10 KB"),
            (1024 * 1024 - 1, "1 MB"),
            (3_328_599_654, "3.1 GB"),
            (210 * GB, "210 GB"),
            (1229 * GB, "1.2 TB"),
            (4 * 1024 * GB, "4 TB"),
            (u64::MAX, "16 EB"),
        ] {
            assert_eq!(size_text(bytes), text, "{bytes}");
        }
    }

    #[test]
    fn a_reading_that_says_nothing_is_none() {
        assert_eq!(DriveSpace::known(0, 0), None);
        let made_up = FsStats::PLACEHOLDER;
        assert_eq!(
            DriveSpace::known(made_up.total_bytes, made_up.free_bytes),
            None
        );
        assert!(DriveSpace::known(made_up.total_bytes, 1).is_some());
        // More free than there is would be a server's mistake: the bar shows it empty.
        assert_eq!(space(10, 20).free, 10);
    }

    #[test]
    fn the_bar_goes_amber_under_15_percent_free_and_red_under_5() {
        assert_eq!(space(100, 100).level(), SpaceLevel::Fine);
        assert_eq!(space(100, 15).level(), SpaceLevel::Fine);
        assert_eq!(space(100, 14).level(), SpaceLevel::Low);
        assert_eq!(space(100, 5).level(), SpaceLevel::Low);
        assert_eq!(space(100, 4).level(), SpaceLevel::Critical);
        assert_eq!(space(100, 0).level(), SpaceLevel::Critical);
        assert!((space(100, 30).used() - 0.7).abs() < 1e-9);
    }

    #[test]
    fn only_mounted_drives_are_measured() {
        let (a, b, c) = (profile("a"), profile("b"), profile("c"));
        let (a_id, b_id) = (a.id, b.id);
        let mut state = state_with(vec![a, b, c]);
        state.apply(&mounted(a_id, 'M'));
        state.apply(&reconnecting(b_id, 'R'));
        assert_eq!(state.drives_to_measure(), [(a_id, letter('M'))]);
    }

    #[test]
    fn a_reading_shows_while_mounted_dims_while_reconnecting_and_goes_with_the_drive() {
        let saved = profile("a");
        let id = saved.id;
        let mut state = state_with(vec![saved]);
        // Not on a drive: nothing to keep.
        assert!(!state.set_space(id, letter('M'), Some(space(100, 30))));
        assert_eq!(row(&state, id).space, None);

        state.apply(&mounted(id, 'M'));
        // Read on a letter it is no longer on: too late.
        assert!(!state.set_space(id, letter('N'), Some(space(100, 30))));
        assert!(state.set_space(id, letter('M'), Some(space(100, 30))));
        assert!(!state.set_space(id, letter('M'), Some(space(100, 30))));
        let shown = row(&state, id);
        assert_eq!(shown.space, Some(space(100, 30)));
        assert!(!shown.space_is_stale);

        state.apply(&reconnecting(id, 'M'));
        let shown = row(&state, id);
        assert_eq!(shown.space, Some(space(100, 30)));
        assert!(shown.space_is_stale);

        state.apply(&mounted(id, 'M'));
        // Windows could not say this time.
        assert!(state.set_space(id, letter('M'), None));
        assert_eq!(row(&state, id).space, None);

        state.set_space(id, letter('M'), Some(space(100, 30)));
        state.apply(&in_state(id, MountState::Disconnected));
        assert_eq!(row(&state, id).space, None);
        state.apply(&mounted(id, 'M'));
        assert_eq!(row(&state, id).space, None, "a new mount is read again");
    }
}
