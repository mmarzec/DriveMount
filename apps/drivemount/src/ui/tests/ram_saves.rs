// SPDX-License-Identifier: GPL-3.0-or-later

//! A mode 2 RAM disk's saves in the window (FR-RAM-05, FR-RAM-06, spec §7.1, §7.4.4): *Saving…
//! 40%* on the row with Unmount held, E-RAM-SAVE on a drive that stays up with one toast, the
//! question an unmount whose save failed asks, and *Last saved* and *Save now* on the page.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, SystemTime};

use drivemount_core::manager::MountState;
use drivemount_core::profile::{DriveChoice, Persistence, Profile, Protocol, RamProfile};
use drivemount_vfs::RamStatus;
use drivemount_win::clock;
use drivemount_win::toast::Toast;
use slint::platform::Key;
use uuid::Uuid;

use super::{Fixture, letter};
use crate::ui::{RowStatus, ToastSink, UiCommand};

const FULL: &str = "there is not enough space on the disk";

#[derive(Clone, Default)]
struct Recorded(Rc<RefCell<Vec<Toast>>>);

impl ToastSink for Recorded {
    fn show(&self, toast: Toast) {
        self.0.borrow_mut().push(toast);
    }
}

/// A 1 GB disk on R: that saves on unmount, with its image in `D:\Images`.
fn kept_disk(name: &str) -> Profile {
    let mut disk = Profile::new(name, Protocol::Ram(RamProfile::new(1024)));
    disk.drive = DriveChoice::Letter(letter('R'));
    let Protocol::Ram(ram) = &mut disk.protocol else {
        unreachable!()
    };
    ram.persistence = Persistence::Snapshot { every_mins: None };
    ram.image_dir = Some(r"D:\Images".into());
    disk
}

/// Today at 14:02 on this PC's clock, or near enough: the hour and minute are what is shown.
fn saved_at() -> (SystemTime, String) {
    let now = SystemTime::now();
    let shown = clock::local(now).unwrap();
    (now, format!("{:02}:{:02}", shown.hour, shown.minute))
}

fn status(saving: Option<u8>, last_saved: Option<SystemTime>, failed: Option<&str>) -> RamStatus {
    RamStatus {
        holds_data: true,
        loading: None,
        saving,
        last_saved,
        save_failed: failed.map(str::to_owned),
    }
}

fn question(fixture: &Fixture) -> String {
    fixture.ui.window().get_question().to_string()
}

fn mounted(fixture: &Fixture, id: Uuid) {
    fixture.set_state(id, MountState::Mounted, Some('R'));
}

#[test]
fn a_save_under_way_shows_on_the_row_and_holds_unmount() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id);

    fixture.ui.set_ram_status(id, &status(Some(40), None, None));
    let row = fixture.entry(0);
    assert!(row.has_space);
    assert_eq!(row.space_text, "Saving… 40%");
    assert!((row.space_used - 0.4).abs() < 1e-6);
    assert!(!row.primary_enabled, "Unmount waits for the save");

    let (at, _) = saved_at();
    fixture.ui.set_ram_status(id, &status(None, Some(at), None));
    let row = fixture.entry(0);
    assert!(!row.space_text.starts_with("Saving"));
    assert!(row.primary_enabled);
    assert_eq!(row.status, RowStatus::Mounted);
}

#[test]
fn a_failed_save_is_an_error_on_a_drive_that_stays_up_with_one_toast() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    let toasts = Recorded::default();
    fixture.ui.set_toasts(Some(Box::new(toasts.clone())));
    mounted(&fixture, id);
    let (at, time) = saved_at();

    fixture
        .ui
        .set_ram_status(id, &status(None, Some(at), Some(FULL)));
    let row = fixture.entry(0);
    assert_eq!(row.status, RowStatus::Error);
    assert!(row.letter_is_live, "it keeps its letter");
    assert!(row.can_open);
    assert!(row.primary_enabled, "and Unmount");
    let text = format!("R: could not be saved: {FULL}.");
    let hint = format!(
        "The image from {time} is kept. Free some space on D:, or choose another image folder."
    );
    assert_eq!(row.line, format!("{text} {hint}"));
    assert!(row.line_is_problem);

    let shown = toasts.0.borrow().clone();
    assert_eq!(shown.len(), 1);
    assert_eq!(shown[0].title, "Scratch");
    assert_eq!(shown[0].lines, [text, hint]);

    // The timer failing again is nothing new; the next save that works clears it.
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(at), Some(FULL)));
    assert_eq!(toasts.0.borrow().len(), 1);
    let later = at + Duration::from_secs(60);
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(later), None));
    let row = fixture.entry(0);
    assert_eq!(row.status, RowStatus::Mounted);
    assert_eq!(row.line, "");

    // A failure after that is a new one.
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(later), Some(FULL)));
    assert_eq!(toasts.0.borrow().len(), 2);
}

#[test]
fn a_disk_never_saved_says_no_earlier_image_is_kept() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id);
    fixture
        .ui
        .set_ram_status(id, &status(None, None, Some(FULL)));
    assert_eq!(
        fixture.entry(0).line,
        format!(
            "R: could not be saved: {FULL}. No earlier image is kept. Free some space on D:, or choose another image folder."
        )
    );
}

/// FR-RAM-06, spec §7.4.4: the manager takes the refused unmount back to *Mounted*, and the window
/// asks whether to lose what changed since the image kept.
#[test]
fn an_unmount_whose_save_failed_asks_to_lose_the_changes_since_the_last_save() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id);
    let (at, time) = saved_at();

    fixture.press("Unmount Scratch");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(id)]);
    fixture.set_state(id, MountState::Unmounting, Some('R'));
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(at), Some(FULL)));
    mounted(&fixture, id);
    assert_eq!(
        question(&fixture),
        format!("R: could not be saved: {FULL}. Unmount anyway and lose the changes since {time}?")
    );

    fixture.press("Cancel");
    assert!(fixture.take_sent().is_empty());
    assert_eq!(
        fixture.entry(0).status,
        RowStatus::Error,
        "E-RAM-SAVE stays"
    );

    fixture.press("Unmount Scratch");
    fixture.set_state(id, MountState::Unmounting, Some('R'));
    mounted(&fixture, id);
    fixture.take_sent();
    fixture.press("Unmount anyway");
    assert_eq!(fixture.take_sent(), [UiCommand::ForceUnmount(id)]);
}

#[test]
fn a_disk_never_saved_would_lose_all_its_changes() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id);
    fixture.set_state(id, MountState::Unmounting, Some('R'));
    fixture
        .ui
        .set_ram_status(id, &status(None, None, Some(FULL)));
    mounted(&fixture, id);
    assert_eq!(
        question(&fixture),
        format!("R: could not be saved: {FULL}. Unmount anyway and lose all its changes?")
    );
}

#[test]
fn the_page_has_the_last_save_and_save_now_while_mounted() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    let (at, time) = saved_at();
    // Read from the file at start.
    fixture.ui.set_ram_last_saved(id, Some(at));
    fixture.key(Key::DownArrow);
    fixture.key(" ");
    let view = fixture.ui.window().get_page_view();
    assert_eq!(view.last_saved, time.as_str());
    assert!(!view.can_save_now, "not mounted");

    mounted(&fixture, id);
    assert!(fixture.ui.window().get_page_view().can_save_now);
    fixture.press("Save now");
    assert_eq!(fixture.take_sent(), [UiCommand::SaveNow(id)]);

    fixture
        .ui
        .set_ram_status(id, &status(Some(10), Some(at), None));
    assert!(
        !fixture.ui.window().get_page_view().can_save_now,
        "not during a save"
    );
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(at), Some(FULL)));
    let view = fixture.ui.window().get_page_view();
    assert_eq!(view.problem, format!("R: could not be saved: {FULL}."));
    assert!(view.problem_is_error);

    // Unmounted: the time stays.
    fixture.set_state(id, MountState::Disconnected, None);
    let view = fixture.ui.window().get_page_view();
    assert_eq!(view.last_saved, time.as_str());
    assert_eq!(view.problem, "");
}

#[test]
fn a_time_on_another_day_has_its_date() {
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
    let shown = clock::local(long_ago).unwrap();
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    fixture.ui.set_ram_last_saved(id, Some(long_ago));
    fixture.key(Key::DownArrow);
    fixture.key(" ");
    assert_eq!(
        fixture.ui.window().get_page_view().last_saved,
        format!(
            "{}-{:02}-{:02} {:02}:{:02}",
            shown.year, shown.month, shown.day, shown.hour, shown.minute
        )
        .as_str()
    );
}

/// FR-PROF-07, spec §7.4.4: deleting a disk that has an image says the image goes too, mounted or
/// not; one with no image yet asks the plain question.
#[test]
fn deleting_a_disk_with_an_image_says_the_image_goes() {
    let disk = kept_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    fixture.key(Key::DownArrow);
    fixture.key(Key::Delete);
    assert_eq!(question(&fixture), "Delete \"Scratch\"?", "no image yet");
    fixture.press("Cancel");

    // Read from the file at start.
    fixture.ui.set_ram_last_saved(id, Some(saved_at().0));
    fixture.key(Key::Delete);
    assert_eq!(
        question(&fixture),
        "Delete \"Scratch\"? Its saved image will be deleted."
    );
    fixture.press("Cancel");

    mounted(&fixture, id);
    fixture
        .ui
        .set_ram_status(id, &status(None, Some(saved_at().0), None));
    fixture.key(Key::Delete);
    assert_eq!(
        question(&fixture),
        "Unmount and delete \"Scratch\"? Its saved image will be deleted.",
        "holding data, but it is saved, not lost"
    );
    fixture.press("Delete");
    assert_eq!(fixture.take_sent(), [UiCommand::Delete(id)]);
}
