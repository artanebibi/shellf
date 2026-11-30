//! Calendar dates from a `SystemTime`, in UTC, without a date library.

use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A point in time split into UTC calendar fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcParts {
    pub year: i64,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
    pub millis: u32,
}

/// Splits `time` into UTC fields. Times before 1970 count as 1970-01-01.
pub fn utc_parts(time: SystemTime) -> UtcParts {
    let since_epoch = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let secs = since_epoch.as_secs();
    let days = i64::try_from(secs / 86_400).unwrap_or(i64::MAX / 2);
    let rest = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    UtcParts {
        year,
        month,
        day,
        // `rest` is below 86 400, so these fit in u32.
        hour: (rest / 3600) as u32,
        minute: ((rest % 3600) / 60) as u32,
        second: (rest % 60) as u32,
        millis: since_epoch.subsec_millis(),
    }
}

/// "2026-11-30 14:05" (UTC), for default names such as a recorded macro's.
pub fn stamp_minutes(time: SystemTime) -> String {
    let p = utc_parts(time);
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}",
        p.year, p.month, p.day, p.hour, p.minute
    )
}

/// "2026-11-30" (UTC), for file names such as a backup's.
#[allow(dead_code)] // Used by the vault backup (next part of M6).
pub fn date_stamp(time: SystemTime) -> String {
    let p = utc_parts(time);
    format!("{:04}-{:02}-{:02}", p.year, p.month, p.day)
}

/// "20261130-140501" (UTC), for file names that must not repeat.
#[allow(dead_code)] // Used by the vault backup (next part of M6).
pub fn file_stamp(time: SystemTime) -> String {
    let p = utc_parts(time);
    format!(
        "{:04}{:02}{:02}-{:02}{:02}{:02}",
        p.year, p.month, p.day, p.hour, p.minute, p.second
    )
}

#[cfg(test)]
mod stamp_tests {
    use super::*;

    #[test]
    fn stamps() {
        // 2026-11-30 14:05:01 UTC.
        let t = UNIX_EPOCH + Duration::from_secs(1_796_047_501);
        assert_eq!(stamp_minutes(t), "2026-11-30 14:05");
        assert_eq!(date_stamp(t), "2026-11-30");
        assert_eq!(file_stamp(t), "20261130-140501");
    }
}

/// Days since 1970-01-01 to (year, month, day). Howard Hinnant's `civil_from_days`.
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    // `day` is 1..=31 and `month` 1..=12 by construction.
    (year, month as u32, day as u32)
}

/// "just now", "5 min ago", "3 h ago", "2 days ago" for a moment `at` seen from `now`
/// (both seconds since 1970).
pub fn ago(now: u64, at: u64) -> String {
    let secs = now.saturating_sub(at);
    match secs {
        0..60 => "just now".to_owned(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        86400..172800 => "yesterday".to_owned(),
        _ => format!("{} days ago", secs / 86400),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ago_in_words() {
        assert_eq!(ago(100, 90), "just now");
        assert_eq!(ago(100, 200), "just now");
        assert_eq!(ago(4000, 100), "1 h ago");
        assert_eq!(ago(700, 100), "10 min ago");
        assert_eq!(ago(100_000, 0), "yesterday");
        assert_eq!(ago(900_000, 0), "10 days ago");
    }

    fn at(secs: u64) -> UtcParts {
        utc_parts(UNIX_EPOCH + Duration::from_secs(secs))
    }

    #[test]
    fn epoch() {
        let p = at(0);
        assert_eq!(
            (p.year, p.month, p.day, p.hour, p.minute, p.second),
            (1970, 1, 1, 0, 0, 0)
        );
    }

    #[test]
    fn known_dates() {
        // 2026-11-27 13:45:09 UTC
        let p = at(1_795_787_109);
        assert_eq!((p.year, p.month, p.day), (2026, 11, 27));
        assert_eq!((p.hour, p.minute, p.second), (13, 45, 9));
        // Leap day 2024-02-29 00:00:00 UTC
        let p = at(1_709_164_800);
        assert_eq!((p.year, p.month, p.day), (2024, 2, 29));
        // 2000-03-01
        let p = at(951_868_800);
        assert_eq!((p.year, p.month, p.day), (2000, 3, 1));
    }

    #[test]
    fn millis() {
        let p = utc_parts(UNIX_EPOCH + Duration::from_millis(1_234));
        assert_eq!((p.second, p.millis), (1, 234));
    }
}
