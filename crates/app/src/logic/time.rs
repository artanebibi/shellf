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

#[cfg(test)]
mod tests {
    use super::*;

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
