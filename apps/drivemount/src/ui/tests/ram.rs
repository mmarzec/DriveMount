// SPDX-License-Identifier: GPL-3.0-or-later

//! The questions of spec §7.4.4 for RAM disks that keep nothing (FR-RAM-04): unmounting one that
//! holds data, *Unmount all*, Quit and Delete name what would be lost; an empty disk asks nothing.

use drivemount_core::config::{Config, Settings};
use drivemount_core::manager::MountState;
use drivemount_core::profile::{Persistence, Profile, Protocol, RamProfile, SAVES_RAM_IMAGES};
use drivemount_win::tray::TrayEvent;
use slint::ComponentHandle;
use slint::platform::{Key, WindowEvent};
use uuid::Uuid;

use super::tray::with_tray;
use super::{Fixture, profile};
use crate::ui::UiCommand;

fn ram_disk(name: &str) -> Profile {
    Profile::new(name, Protocol::Ram(RamProfile::new(1024)))
}

fn question(fixture: &Fixture) -> String {
    fixture.ui.window().get_question().to_string()
}

/// A RAM disk mounted on `on`, holding data or not.
fn mounted(fixture: &Fixture, id: Uuid, on: char, holds_data: bool) {
    fixture.set_state(id, MountState::Mounted, Some(on));
    fixture.ui.set_ram_holds_data(id, holds_data);
}

#[test]
fn unmounting_a_disk_that_holds_data_asks_first() {
    let disk = ram_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id, 'R', true);

    fixture.press("Unmount Scratch");
    assert!(fixture.take_sent().is_empty(), "not before the answer");
    assert_eq!(
        question(&fixture),
        "The contents of R: will be lost. Unmount anyway?"
    );
    fixture.press("Cancel");
    assert!(fixture.take_sent().is_empty());
    assert_eq!(question(&fixture), "");

    fixture.press("Unmount Scratch");
    fixture.press("Unmount");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(id)]);
    assert_eq!(question(&fixture), "");
}

#[test]
fn an_empty_disk_and_other_drives_unmount_without_asking() {
    let (disk, server) = (ram_disk("Scratch"), profile("Server"));
    let ids = (disk.id, server.id);
    let fixture = Fixture::new(vec![disk, server]);
    mounted(&fixture, ids.0, 'R', false);
    fixture.set_state(ids.1, MountState::Mounted, Some('S'));

    fixture.press("Unmount Scratch");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(ids.0)]);
    fixture.press("Unmount Server");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(ids.1)]);

    // Emptied again after holding data.
    fixture.ui.set_ram_holds_data(ids.0, true);
    fixture.ui.set_ram_holds_data(ids.0, false);
    fixture.press("Unmount Scratch");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(ids.0)]);
    assert_eq!(question(&fixture), "");
}

/// What a disk held goes with its drive: mounted again, it is empty until the engine says otherwise.
#[test]
fn what_a_disk_held_is_forgotten_when_it_is_unmounted() {
    let disk = ram_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id, 'R', true);
    fixture.set_state(id, MountState::Disconnected, None);
    // Late news of the drive that has gone.
    fixture.ui.set_ram_holds_data(id, true);
    fixture.set_state(id, MountState::Mounted, Some('R'));

    fixture.press("Unmount Scratch");
    assert_eq!(fixture.take_sent(), [UiCommand::Unmount(id)]);
}

/// Spec §7.4.4 promises no question for a mode 2 disk, which keeps its image. Until this DriveMount
/// saves images (M5-07, M5-08), it loses its contents as a mode *None* one does, and says so.
#[test]
fn a_mode_2_disk_asks_only_while_images_are_not_saved() {
    let mut disk = ram_disk("Kept");
    let Protocol::Ram(ram) = &mut disk.protocol else {
        unreachable!()
    };
    ram.persistence = Persistence::Snapshot {
        every_mins: Some(30),
    };
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    mounted(&fixture, id, 'R', true);

    fixture.press("Unmount Kept");
    if SAVES_RAM_IMAGES {
        assert_eq!(fixture.take_sent(), [UiCommand::Unmount(id)]);
    } else {
        assert!(fixture.take_sent().is_empty());
        assert_eq!(
            question(&fixture),
            "The contents of R: will be lost. Unmount anyway?"
        );
    }
}

#[test]
fn unmount_all_names_each_disk_that_would_lose_its_contents() {
    let (r, s, empty, server) = (
        ram_disk("R disk"),
        ram_disk("S disk"),
        ram_disk("Empty"),
        profile("Server"),
    );
    let ids = [r.id, s.id, empty.id, server.id];
    let fixture = Fixture::new(vec![r, s, empty, server]);
    mounted(&fixture, ids[1], 'S', true);
    mounted(&fixture, ids[0], 'R', true);
    mounted(&fixture, ids[2], 'Q', false);
    fixture.set_state(ids[3], MountState::Mounted, Some('Z'));

    fixture.press("Unmount all");
    assert!(fixture.take_sent().is_empty(), "not before the answer");
    assert_eq!(
        question(&fixture),
        "Unmount 4 drives? The contents of R: and S: will be lost."
    );
    fixture.key(Key::Escape);
    assert!(fixture.take_sent().is_empty(), "Esc is Cancel");

    fixture.press("Unmount all");
    // The button of the question, not the toolbar's.
    fixture.press_last("Unmount all");
    let mut sent = fixture.take_sent();
    sent.sort_by_key(|command| format!("{command:?}"));
    let mut expected: Vec<_> = ids.iter().map(|id| UiCommand::Unmount(*id)).collect();
    expected.sort_by_key(|command| format!("{command:?}"));
    assert_eq!(sent, expected);
}

#[test]
fn unmount_all_without_such_disks_asks_nothing() {
    let (disk, server) = (ram_disk("Scratch"), profile("Server"));
    let ids = (disk.id, server.id);
    let fixture = Fixture::new(vec![disk, server]);
    mounted(&fixture, ids.0, 'R', false);
    fixture.set_state(ids.1, MountState::Mounted, Some('S'));

    fixture.press("Unmount all");
    assert_eq!(fixture.take_sent().len(), 2);
    assert_eq!(question(&fixture), "");
}

/// The tray's *Unmount all* with the window hidden: the question needs the window.
#[test]
fn unmount_all_from_the_tray_brings_the_question_up() {
    let disk = ram_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);
    let tray = with_tray(&fixture);
    mounted(&fixture, id, 'R', true);
    fixture.ui.window().hide().unwrap();

    fixture
        .ui
        .tray_event(TrayEvent::Chosen(tray.item("Unmount all").id));
    assert!(fixture.take_sent().is_empty());
    assert_eq!(
        question(&fixture),
        "Unmount 1 drive? The contents of R: will be lost."
    );
    assert!(fixture.ui.is_window_up());
}

#[test]
fn quitting_names_the_disks_that_would_lose_their_contents() {
    let (r, s, t, server) = (
        ram_disk("R disk"),
        ram_disk("S disk"),
        ram_disk("T disk"),
        profile("Server"),
    );
    let ids = [r.id, s.id, t.id, server.id];
    let fixture = Fixture::new(Vec::new());
    fixture.ui.set_config(Config {
        profiles: vec![r, s, t, server],
        settings: Settings {
            close_to_tray: false,
            ..Settings::default()
        },
        ..Config::default()
    });
    mounted(&fixture, ids[0], 'R', true);
    mounted(&fixture, ids[1], 'S', true);
    mounted(&fixture, ids[2], 'T', true);
    fixture.set_state(ids[3], MountState::Mounted, Some('Z'));

    fixture.dispatch(WindowEvent::CloseRequested);
    assert_eq!(
        question(&fixture),
        "Unmount 4 drives and quit? The contents of R:, S: and T: will be lost."
    );
    fixture.press("Unmount and quit");
    assert_eq!(fixture.take_sent(), [UiCommand::Quit]);

    // Empty disks are not named.
    for id in &ids[..3] {
        fixture.ui.set_ram_holds_data(*id, false);
    }
    fixture.dispatch(WindowEvent::CloseRequested);
    assert_eq!(question(&fixture), "Unmount 4 drives and quit?");
}

#[test]
fn deleting_a_mounted_disk_that_holds_data_says_its_contents_go() {
    let disk = ram_disk("Scratch");
    let id = disk.id;
    let fixture = Fixture::new(vec![disk]);

    fixture.key(Key::DownArrow);
    fixture.key(Key::Delete);
    assert_eq!(question(&fixture), "Delete \"Scratch\"?", "no password");
    fixture.press("Cancel");

    mounted(&fixture, id, 'R', false);
    fixture.key(Key::Delete);
    assert_eq!(question(&fixture), "Unmount and delete \"Scratch\"?");
    fixture.press("Cancel");

    fixture.ui.set_ram_holds_data(id, true);
    fixture.key(Key::Delete);
    assert_eq!(
        question(&fixture),
        "Unmount and delete \"Scratch\"? Its contents will be lost."
    );
    fixture.press("Delete");
    assert_eq!(fixture.take_sent(), [UiCommand::Delete(id)]);
}
