// SPDX-License-Identifier: GPL-3.0-or-later

//! The rules of a RAM disk profile (spec §7.3, FR-RAM-02, FR-RAM-03, FR-RAM-08, FR-RAM-11).

use std::fmt;
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

use drivemount_vfs::DriveLetter;

use super::{Field, FieldError, Problem, Surroundings, Validation};
use crate::profile::{MIB, MIN_RAM_MIB, Persistence, RamProfile};

/// The timer's range, in minutes (FR-RAM-03).
const SAVE_EVERY_MINS: std::ops::RangeInclusive<u32> = 5..=1440;
/// The server name of the drives' volume prefix, `\drivemount\<slug>` (FR-MNT-05).
const PREFIX_SERVER: &str = "drivemount";

/// The size box's warning, which does not stop a save (OD-10).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeWarning {
    /// More than half of this PC's physical memory, which is `physical_memory` bytes.
    MoreThanHalf {
        /// This PC's physical memory, in bytes.
        physical_memory: u64,
    },
}

impl fmt::Display for SizeWarning {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MoreThanHalf { physical_memory } => write!(
                f,
                "More than half of this PC's memory ({}). Other programs may run short, and Windows \
                 may move the disk's contents to the page file.",
                memory_text(*physical_memory)
            ),
        }
    }
}

/// The RAM disk's part of [`validate_profile`](super::validate_profile). `letters` are those an image
/// folder may not be on: every profile's own and every one held now.
pub(super) fn check(
    result: &mut Validation,
    ram: &RamProfile,
    letters: &[DriveLetter],
    surroundings: &Surroundings<'_>,
) {
    let size =
        check_ram_size(ram.size_mib, surroundings.physical_memory).and_then(
            |()| match surroundings.image_used {
                Some(used) if ram.size_bytes() < used => Err(Problem::SizeBelowImage { used }),
                _ => Ok(()),
            },
        );
    if size.is_ok() {
        result.size_warning = surroundings
            .physical_memory
            .and_then(|memory| ram_size_warning(ram.size_mib, memory));
    }
    result.check(Field::Size, size);
    if let Err(error) = check_persistence(ram.persistence) {
        result.errors.push(error);
    }
    if let Some(dir) = &ram.image_dir {
        result.check(
            Field::ImageFolder,
            check_image_dir(dir, letters.iter().copied(), surroundings.probe_folder),
        );
    }
}

/// The largest RAM disk this PC allows: 80% of its physical memory, rounded down to a whole MiB
/// (OD-10).
#[must_use]
pub fn max_ram_mib(physical_memory: u64) -> u64 {
    let max = u128::from(physical_memory) * 4 / 5 / u128::from(MIB);
    u64::try_from(max).unwrap_or(u64::MAX)
}

/// Size: from 16 MiB to 80% of this PC's physical memory (FR-RAM-02). With the memory not known,
/// only the lower limit.
///
/// # Errors
///
/// [`Problem::SizeOutOfRange`], with the upper limit.
pub fn check_ram_size(size_mib: u64, physical_memory: Option<u64>) -> Result<(), Problem> {
    let max_mib = physical_memory.map(max_ram_mib);
    if size_mib < MIN_RAM_MIB || max_mib.is_some_and(|max| size_mib > max) {
        return Err(Problem::SizeOutOfRange { max_mib });
    }
    Ok(())
}

/// The warning for a size of more than half of this PC's physical memory (OD-10).
#[must_use]
pub fn ram_size_warning(size_mib: u64, physical_memory: u64) -> Option<SizeWarning> {
    let size = u128::from(size_mib) * u128::from(MIB);
    (size * 2 > u128::from(physical_memory))
        .then_some(SizeWarning::MoreThanHalf { physical_memory })
}

/// Persistence: *None* or *Save on unmount*, with a timer of 5–1440 minutes if it has one.
/// *Continuous* is M6's, so only a file from a newer DriveMount has it.
///
/// # Errors
///
/// [`Problem::ContinuousNotYet`] on the Persistence box, or [`Problem::SaveEveryOutOfRange`] on the
/// timer's.
pub fn check_persistence(persistence: Persistence) -> Result<(), FieldError> {
    match persistence {
        Persistence::None | Persistence::Snapshot { every_mins: None } => Ok(()),
        Persistence::Snapshot {
            every_mins: Some(mins),
        } if SAVE_EVERY_MINS.contains(&mins) => Ok(()),
        Persistence::Snapshot { .. } => Err(FieldError {
            field: Field::SaveEvery,
            problem: Problem::SaveEveryOutOfRange,
        }),
        Persistence::Continuous { .. } => Err(FieldError {
            field: Field::Persistence,
            problem: Problem::ContinuousNotYet,
        }),
    }
}

/// A chosen image folder (FR-RAM-08): the full path of a folder on a drive (`C:\images`) or a share
/// (`\\nas\images`), not on any of `letters` nor under `\\drivemount\`, and then, by `probe`, there
/// and writable. A process doing I/O on its own WinFsp drive cannot be killed (spike M5-01), so
/// `probe` is never called for a folder on one. Relative paths, `C:images`, `\images` and the
/// `\\?\` and `\\.\` forms are refused. Pass [`probe_image_dir`] as `probe`.
///
/// So that the tests run anywhere, an absolute path of the platform it runs on is a full path too.
///
/// # Errors
///
/// The first thing wrong with it.
pub fn check_image_dir(
    dir: &Path,
    letters: impl IntoIterator<Item = DriveLetter>,
    probe: impl FnOnce(&Path) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let text = dir.to_str().ok_or(Problem::FolderNotFull)?;
    match windows_root(text) {
        Some(Root::Drive(letter)) => {
            if letters.into_iter().any(|taken| taken.as_char() == letter) {
                return Err(Problem::FolderOnDriveMount);
            }
        }
        Some(Root::Share(server)) => {
            if server.eq_ignore_ascii_case(PREFIX_SERVER) {
                return Err(Problem::FolderOnDriveMount);
            }
        }
        Some(Root::Device) => return Err(Problem::FolderNotFull),
        None if dir.is_absolute() => {}
        None => return Err(Problem::FolderNotFull),
    }
    probe(dir)
}

/// What a Windows path starts at.
enum Root<'a> {
    /// `X:\`, with the letter in upper case.
    Drive(char),
    /// `\\server\share`.
    Share(&'a str),
    /// `\\?\` or `\\.\`, which skip Windows' own checks of a path.
    Device,
}

fn windows_root(path: &str) -> Option<Root<'_>> {
    let is_separator = |c: char| c == '\\' || c == '/';
    let chars: Vec<char> = path.chars().take(4).collect();
    match chars.as_slice() {
        [letter, ':', separator, ..]
            if letter.is_ascii_alphabetic() && is_separator(*separator) =>
        {
            Some(Root::Drive(letter.to_ascii_uppercase()))
        }
        [first, second, '?' | '.', fourth]
            if is_separator(*first) && is_separator(*second) && is_separator(*fourth) =>
        {
            Some(Root::Device)
        }
        [first, second, ..] if is_separator(*first) && is_separator(*second) => {
            let mut parts = path[2..].split(is_separator);
            let server = parts.next().unwrap_or_default();
            let share = parts.next().unwrap_or_default();
            (!server.is_empty() && !share.is_empty()).then_some(Root::Share(server))
        }
        _ => None,
    }
}

/// Whether a chosen image folder is there and takes a file, as Save checks it (spec §7.3): it makes a
/// file in it and deletes it again. A folder on a network path that is down can take a while.
///
/// # Errors
///
/// [`Problem::FolderMissing`] or [`Problem::FolderNotWritable`].
pub fn probe_image_dir(dir: &Path) -> Result<(), Problem> {
    match fs::metadata(dir) {
        Ok(metadata) if metadata.is_dir() => {}
        Ok(_) => return Err(Problem::FolderMissing),
        Err(error) if error.kind() == ErrorKind::NotFound => return Err(Problem::FolderMissing),
        Err(_) => return Err(Problem::FolderNotWritable),
    }
    tempfile::Builder::new()
        .prefix(".drivemount-")
        .tempfile_in(dir)
        .map(drop)
        .map_err(|_| Problem::FolderNotWritable)
}

#[derive(Clone, Copy)]
enum Rounding {
    Down,
    Up,
    Nearest,
}

/// A size in MiB as the form shows it: MB below 1 GB, otherwise GB to a tenth, rounded down so it
/// never promises more than is allowed ("16 MB", "12.7 GB").
#[must_use]
pub fn size_text(mib: u64) -> String {
    bytes_text(mib.saturating_mul(MIB), Rounding::Down)
}

/// This PC's memory as the form shows it, rounded to the nearest tenth of a GB ("15.9 GB"), as the
/// warning above half of it says it too.
#[must_use]
pub fn memory_text(bytes: u64) -> String {
    bytes_text(bytes, Rounding::Nearest)
}

/// What [`Problem::SizeOutOfRange`] says.
pub(super) fn size_range_text(max_mib: Option<u64>) -> String {
    match max_mib {
        Some(max) => format!(
            "Size must be {} to {}",
            size_text(MIN_RAM_MIB),
            size_text(max)
        ),
        None => format!("Size must be at least {}", size_text(MIN_RAM_MIB)),
    }
}

/// Bytes as the form shows sizes, rounded up, so a size of what is shown is always enough: what an
/// image holds ("4.1 GB").
#[must_use]
pub fn bytes_text_up(bytes: u64) -> String {
    bytes_text(bytes, Rounding::Up)
}

fn bytes_text(bytes: u64, rounding: Rounding) -> String {
    const GIB: u64 = 1 << 30;

    let divide = |amount: u64, unit: u64| match rounding {
        Rounding::Down => amount / unit,
        Rounding::Up => amount.div_ceil(unit),
        Rounding::Nearest => (amount + unit / 2) / unit,
    };
    let mib = divide(bytes, MIB);
    if mib < 1024 {
        return format!("{mib} MB");
    }
    let tenths = divide(bytes, GIB / 10);
    match (tenths / 10, tenths % 10) {
        (whole, 0) => format!("{whole} GB"),
        (whole, tenth) => format!("{whole}.{tenth} GB"),
    }
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use uuid::Uuid;

    use super::*;
    use crate::profile::{DriveChoice, Profile, Protocol, validate_profile};

    const GIB: u64 = 1 << 30;
    /// What a PC sold as 16 GB reports: a little less, as firmware keeps some.
    const PHYSICAL: u64 = 17_064_103_936;

    fn letter(letter: char) -> DriveLetter {
        DriveLetter::new(letter).unwrap()
    }

    fn disk(ram: RamProfile) -> Profile {
        let mut profile = Profile::new("Scratch", Protocol::Ram(ram));
        profile.id = Uuid::from_u128(1);
        profile
    }

    fn no_key(_: &Path) -> std::io::Result<drivemount_vfs::Secret<Vec<u8>>> {
        panic!("a RAM disk has no key file");
    }

    fn surroundings<'a>(
        probe: &'a dyn Fn(&Path) -> Result<(), Problem>,
        held: &'a [DriveLetter],
    ) -> Surroundings<'a> {
        Surroundings {
            read_key: &no_key,
            probe_folder: probe,
            physical_memory: Some(PHYSICAL),
            image_used: None,
            held_letters: held,
        }
    }

    fn there(_: &Path) -> Result<(), Problem> {
        Ok(())
    }

    fn marked(validation: &crate::profile::Validation) -> Vec<(Field, Problem)> {
        let errors = validation.errors.iter();
        errors.map(|error| (error.field, error.problem)).collect()
    }

    // ---- Size. ----

    #[test]
    fn the_limit_is_80_percent_of_memory_in_whole_mib() {
        assert_eq!(max_ram_mib(16 * GIB), 13_107);
        assert_eq!(max_ram_mib(PHYSICAL), 13_018);
        assert_eq!(max_ram_mib(0), 0);
        assert_eq!(max_ram_mib(u64::MAX), u64::MAX / 5 * 4 / MIB);
    }

    #[test]
    fn a_size_is_16_mib_to_80_percent() {
        let max = max_ram_mib(PHYSICAL);
        for size in [16, 17, 4096, max] {
            assert_eq!(check_ram_size(size, Some(PHYSICAL)), Ok(()), "{size}");
        }
        for size in [0, 15, max + 1, u64::MAX] {
            assert_eq!(
                check_ram_size(size, Some(PHYSICAL)),
                Err(Problem::SizeOutOfRange { max_mib: Some(max) }),
                "{size}"
            );
        }
    }

    /// FR-RAM-02's acceptance: 81% of RAM cannot be saved.
    #[test]
    fn eighty_one_percent_is_refused() {
        let size = 16 * 1024 * 81 / 100;
        assert_eq!(
            check_ram_size(size, Some(16 * GIB)),
            Err(Problem::SizeOutOfRange {
                max_mib: Some(13_107)
            })
        );
        assert_eq!(check_ram_size(16 * 1024 * 80 / 100, Some(16 * GIB)), Ok(()));
    }

    #[test]
    fn with_the_memory_unknown_only_the_lower_limit_holds() {
        assert_eq!(check_ram_size(u64::MAX, None), Ok(()));
        assert_eq!(
            check_ram_size(15, None),
            Err(Problem::SizeOutOfRange { max_mib: None })
        );
        assert_eq!(
            Problem::SizeOutOfRange { max_mib: None }.to_string(),
            "Size must be at least 16 MB"
        );
    }

    #[test]
    fn the_size_message_names_the_limit_without_overstating_it() {
        assert_eq!(
            Problem::SizeOutOfRange {
                max_mib: Some(max_ram_mib(PHYSICAL))
            }
            .to_string(),
            "Size must be 16 MB to 12.7 GB"
        );
        assert_eq!(
            Problem::SizeOutOfRange {
                max_mib: Some(13_107)
            }
            .to_string(),
            "Size must be 16 MB to 12.7 GB"
        );
        assert_eq!(size_text(800), "800 MB");
        assert_eq!(size_text(1023), "1023 MB");
        assert_eq!(size_text(1024), "1 GB");
        assert_eq!(size_text(4096 + 512), "4.5 GB");
        assert_eq!(memory_text(PHYSICAL), "15.9 GB");
        assert_eq!(memory_text(64 * GIB), "64 GB");
    }

    #[test]
    fn above_half_of_memory_warns() {
        let half_mib = PHYSICAL / 2 / MIB;
        assert_eq!(ram_size_warning(half_mib, PHYSICAL), None);
        assert_eq!(
            ram_size_warning(half_mib + 1, PHYSICAL),
            Some(SizeWarning::MoreThanHalf {
                physical_memory: PHYSICAL
            })
        );
        assert_eq!(ram_size_warning(8192, 16 * GIB), None, "exactly half");
        assert_eq!(
            SizeWarning::MoreThanHalf {
                physical_memory: PHYSICAL
            }
            .to_string(),
            "More than half of this PC's memory (15.9 GB). Other programs may run short, and \
             Windows may move the disk's contents to the page file."
        );
    }

    #[test]
    fn the_warning_does_not_stop_a_save_and_an_error_replaces_it() {
        let probe = there;
        let validation = validate_profile(
            &disk(RamProfile::new(10_000)),
            &[],
            &surroundings(&probe, &[]),
        );
        assert!(validation.can_save());
        assert!(validation.size_warning.is_some());

        let validation = validate_profile(
            &disk(RamProfile::new(14_000)),
            &[],
            &surroundings(&probe, &[]),
        );
        assert!(!validation.can_save());
        assert_eq!(validation.size_warning, None);
    }

    /// FR-RAM-11: an image is not cut to fit.
    #[test]
    fn a_size_below_what_the_image_holds_is_refused() {
        let probe = there;
        let used = 1536 * MIB + 1;
        let image = Surroundings {
            image_used: Some(used),
            ..surroundings(&probe, &[])
        };
        let validation = validate_profile(&disk(RamProfile::new(1536)), &[], &image);
        assert_eq!(
            marked(&validation),
            [(Field::Size, Problem::SizeBelowImage { used })]
        );
        assert_eq!(
            Problem::SizeBelowImage { used }.to_string(),
            "The saved image holds 1.6 GB: choose at least that much"
        );
        assert!(validate_profile(&disk(RamProfile::new(1537)), &[], &image).can_save());
        let small = Problem::SizeBelowImage {
            used: 100 * MIB + 1,
        };
        assert_eq!(
            small.to_string(),
            "The saved image holds 101 MB: choose at least that much"
        );
    }

    // ---- Persistence. ----

    #[test]
    fn none_and_save_on_unmount_are_allowed() {
        for persistence in [
            Persistence::None,
            Persistence::Snapshot { every_mins: None },
            Persistence::Snapshot {
                every_mins: Some(5),
            },
            Persistence::Snapshot {
                every_mins: Some(30),
            },
            Persistence::Snapshot {
                every_mins: Some(1440),
            },
        ] {
            assert_eq!(check_persistence(persistence), Ok(()), "{persistence:?}");
        }
    }

    #[test]
    fn the_timer_is_5_to_1440_minutes() {
        for mins in [0, 4, 1441, u32::MAX] {
            assert_eq!(
                check_persistence(Persistence::Snapshot {
                    every_mins: Some(mins)
                }),
                Err(FieldError {
                    field: Field::SaveEvery,
                    problem: Problem::SaveEveryOutOfRange
                }),
                "{mins}"
            );
        }
        assert_eq!(
            Problem::SaveEveryOutOfRange.to_string(),
            "Save every 5 to 1440 minutes"
        );
    }

    #[test]
    fn continuous_waits_for_m6() {
        assert_eq!(
            check_persistence(Persistence::Continuous { delay_ms: 1000 }),
            Err(FieldError {
                field: Field::Persistence,
                problem: Problem::ContinuousNotYet
            })
        );
        assert_eq!(
            Problem::ContinuousNotYet.to_string(),
            "Continuous saving needs a newer DriveMount"
        );
    }

    // ---- Image folder. ----

    fn image_dir(text: &str, letters: &[DriveLetter]) -> Result<(), Problem> {
        check_image_dir(Path::new(text), letters.iter().copied(), there)
    }

    #[test]
    fn a_folder_is_a_full_path_of_a_drive_or_a_share() {
        for dir in [
            r"C:\images",
            r"c:\",
            "D:/images/ram",
            r"\\nas\images",
            r"\\nas\images\ram",
            "//nas/images",
        ] {
            assert_eq!(image_dir(dir, &[]), Ok(()), "{dir}");
        }
    }

    #[test]
    fn a_relative_or_device_path_is_refused() {
        for dir in [
            "images",
            r"images\ram",
            r"C:images",
            r"\images",
            "C:",
            r"\\nas",
            r"\\nas\",
            r"\\?\C:\images",
            r"\\.\C:\images",
            "//?/C:/images",
            r"\\?\UNC\nas\images",
            "",
        ] {
            assert_eq!(image_dir(dir, &[]), Err(Problem::FolderNotFull), "{dir}");
        }
        assert_eq!(
            Problem::FolderNotFull.to_string(),
            "Choose a folder by its full path"
        );
    }

    /// FR-RAM-08's acceptance: a folder on R: is refused when R: is a DriveMount drive.
    #[test]
    fn a_folder_on_a_drivemount_drive_is_refused_without_looking_at_it() {
        let never = |_: &Path| -> Result<(), Problem> { panic!("looked at a DriveMount drive") };
        let letters = [letter('R'), letter('Z')];
        for dir in [
            r"R:\images",
            r"r:\",
            "Z:/x",
            r"\\drivemount\scratch-1",
            r"\\DriveMount\x\y",
        ] {
            assert_eq!(
                check_image_dir(Path::new(dir), letters, never),
                Err(Problem::FolderOnDriveMount),
                "{dir}"
            );
        }
        assert_eq!(image_dir(r"S:\images", &letters), Ok(()));
        assert_eq!(
            Problem::FolderOnDriveMount.to_string(),
            "Choose a folder that is not on a DriveMount drive"
        );
    }

    #[test]
    fn the_letters_are_every_profiles_and_every_held_one() {
        let probe = there;
        let on = |dir: &str| {
            let mut ram = RamProfile::new(64);
            ram.image_dir = Some(PathBuf::from(dir));
            let mut profile = disk(ram);
            profile.drive = DriveChoice::Letter(letter('R'));
            profile
        };
        let mut other = disk(RamProfile::new(64));
        other.id = Uuid::from_u128(2);
        other.name = "Other".to_owned();
        other.drive = DriveChoice::Letter(letter('M'));
        let held = [letter('Y')];
        let surroundings = surroundings(&probe, &held);

        for dir in [r"R:\own", r"M:\other", r"Y:\held"] {
            let validation =
                validate_profile(&on(dir), std::slice::from_ref(&other), &surroundings);
            assert_eq!(
                marked(&validation),
                [(Field::ImageFolder, Problem::FolderOnDriveMount)],
                "{dir}"
            );
        }
        let validation = validate_profile(&on(r"D:\free"), &[other], &surroundings);
        assert!(validation.can_save());
    }

    #[test]
    fn the_default_folder_is_not_looked_at() {
        let never = |_: &Path| -> Result<(), Problem> { panic!("looked at the default folder") };
        assert!(
            validate_profile(&disk(RamProfile::new(64)), &[], &surroundings(&never, &[]))
                .can_save()
        );
    }

    #[test]
    fn a_folder_that_is_there_and_takes_a_file_passes() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(probe_image_dir(dir.path()), Ok(()));
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            0,
            "the probe is gone"
        );
        assert_eq!(check_image_dir(dir.path(), [], probe_image_dir), Ok(()));
    }

    #[test]
    fn a_missing_folder_or_a_file_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            probe_image_dir(&dir.path().join("gone")),
            Err(Problem::FolderMissing)
        );
        let file = dir.path().join("file");
        fs::write(&file, b"").unwrap();
        assert_eq!(probe_image_dir(&file), Err(Problem::FolderMissing));
        assert_eq!(
            Problem::FolderMissing.to_string(),
            "This folder does not exist"
        );
    }

    #[test]
    fn a_folder_that_cannot_be_written_is_refused() {
        let dir = tempfile::tempdir().unwrap();
        let original = fs::metadata(dir.path()).unwrap().permissions();
        let mut read_only = original.clone();
        read_only.set_readonly(true);
        fs::set_permissions(dir.path(), read_only).unwrap();
        let probed = probe_image_dir(dir.path());
        fs::set_permissions(dir.path(), original).unwrap();

        // Windows' read-only attribute does not stop files being made in a folder, and root can
        // write anywhere, so only where it means something.
        if cfg!(unix) && !is_root() {
            assert_eq!(probed, Err(Problem::FolderNotWritable));
        }
        assert_eq!(
            Problem::FolderNotWritable.to_string(),
            "This folder cannot be written"
        );
    }

    fn is_root() -> bool {
        std::env::var_os("USER").is_some_and(|user| user == "root")
    }

    #[test]
    fn every_rule_marks_its_own_box() {
        let probe = |_: &Path| Err(Problem::FolderMissing);
        let ram = RamProfile {
            size_mib: 8,
            persistence: Persistence::Snapshot {
                every_mins: Some(2),
            },
            image_dir: Some(PathBuf::from(r"E:\gone")),
            network_drive: true,
        };
        let validation = validate_profile(&disk(ram), &[], &surroundings(&probe, &[]));
        assert_eq!(
            marked(&validation),
            [
                (
                    Field::Size,
                    Problem::SizeOutOfRange {
                        max_mib: Some(max_ram_mib(PHYSICAL))
                    }
                ),
                (Field::SaveEvery, Problem::SaveEveryOutOfRange),
                (Field::ImageFolder, Problem::FolderMissing),
            ]
        );
    }
}
