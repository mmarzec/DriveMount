// SPDX-License-Identifier: GPL-3.0-or-later

//! The wall clock of this PC's time zone, for times shown to the user: a RAM disk's last save
//! (FR-RAM-05, FR-RAM-06).

use std::time::{SystemTime, UNIX_EPOCH};

use windows::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows::Win32::System::Time::{FileTimeToSystemTime, SystemTimeToTzSpecificLocalTime};

/// A moment as this PC's clock shows it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime {
    /// As 2026.
    pub year: u16,
    /// 1 to 12.
    pub month: u16,
    /// 1 to 31.
    pub day: u16,
    /// 0 to 23.
    pub hour: u16,
    /// 0 to 59.
    pub minute: u16,
}

impl LocalTime {
    /// Whether the two fall on the same day.
    #[must_use]
    pub const fn same_day(&self, other: &Self) -> bool {
        self.year == other.year && self.month == other.month && self.day == other.day
    }
}

/// Seconds from 1601 to 1970, where `FILETIME` starts against Unix time.
const FROM_1601: u64 = 11_644_473_600;

/// `at` on this PC's clock, with the time zone's daylight saving rule for that date. `None` for a
/// time before 1970 or one Windows cannot convert.
#[must_use]
pub fn local(at: SystemTime) -> Option<LocalTime> {
    let since = at.duration_since(UNIX_EPOCH).ok()?;
    let ticks = (since.as_secs() + FROM_1601)
        .checked_mul(10_000_000)?
        .checked_add(u64::from(since.subsec_nanos() / 100))?;
    #[expect(clippy::cast_possible_truncation, reason = "the two halves of 64 bits")]
    let file_time = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    let (mut utc, mut local) = (SYSTEMTIME::default(), SYSTEMTIME::default());
    // SAFETY: plain values in and out.
    unsafe {
        FileTimeToSystemTime(&raw const file_time, &raw mut utc).ok()?;
        SystemTimeToTzSpecificLocalTime(None, &raw const utc, &raw mut local).ok()?;
    }
    Some(LocalTime {
        year: local.wYear,
        month: local.wMonth,
        day: local.wDay,
        hour: local.wHour,
        minute: local.wMinute,
    })
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn a_time_is_shown_on_this_pcs_clock() {
        // 2026-12-20 12:00 UTC: whatever the zone, it is the 20th or a day either side.
        let noon = UNIX_EPOCH + Duration::from_secs(1_797_768_000);
        let shown = local(noon).unwrap();
        assert_eq!((shown.year, shown.month), (2026, 12));
        assert!((19..=21).contains(&shown.day), "{shown:?}");
        assert!(shown.hour < 24 && shown.minute < 60);
        let later = local(noon + Duration::from_secs(60)).unwrap();
        assert!(later > shown || later.minute == 0, "{shown:?} {later:?}");
        assert!(shown.same_day(&shown));
    }

    #[test]
    fn a_time_before_1970_has_none() {
        assert_eq!(local(UNIX_EPOCH - Duration::from_secs(1)), None);
    }
}
