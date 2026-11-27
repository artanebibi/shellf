//! Log file names and which old log files to delete.

use super::time::UtcParts;

/// How many log files to keep, counting the one being started.
pub const KEEP_LOG_FILES: usize = 10;

const PREFIX: &str = "shellf-";
const SUFFIX: &str = ".log";

/// `shellf-YYYYMMDD-HHMMSS.log` for the given (UTC) start time.
pub fn log_file_name(t: &UtcParts) -> String {
    format!(
        "{PREFIX}{:04}{:02}{:02}-{:02}{:02}{:02}{SUFFIX}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// True for names that [`log_file_name`] produces. Other files in the folder are left alone.
pub fn is_log_file_name(name: &str) -> bool {
    let Some(stamp) = name
        .strip_prefix(PREFIX)
        .and_then(|rest| rest.strip_suffix(SUFFIX))
    else {
        return false;
    };
    let bytes = stamp.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 8 || b.is_ascii_digit())
}

/// Of the existing file names, the log files to delete so that, together with the new
/// file `new_name`, at most `keep` remain. The names sort by time, so the oldest go first.
pub fn files_to_delete(existing: &[String], new_name: &str, keep: usize) -> Vec<String> {
    let mut logs: Vec<&String> = existing
        .iter()
        .filter(|name| is_log_file_name(name) && name.as_str() != new_name)
        .collect();
    logs.sort();
    let room = keep.saturating_sub(1);
    let excess = logs.len().saturating_sub(room);
    logs.into_iter().take(excess).cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts() -> UtcParts {
        UtcParts {
            year: 2026,
            month: 3,
            day: 7,
            hour: 9,
            minute: 5,
            second: 4,
            millis: 0,
        }
    }

    #[test]
    fn name_format() {
        assert_eq!(log_file_name(&parts()), "shellf-20260307-090504.log");
        assert!(is_log_file_name(&log_file_name(&parts())));
    }

    #[test]
    fn recognises_only_our_files() {
        for bad in [
            "shellf-20260307-090504.txt",
            "other-20260307-090504.log",
            "shellf-2026030-0905041.log",
            "shellf-20260307-09050.log",
            "shellf-2026030x-090504.log",
            "notes.log",
        ] {
            assert!(!is_log_file_name(bad), "{bad}");
        }
    }

    #[test]
    fn keeps_the_newest() {
        let existing: Vec<String> = (0..12)
            .map(|i| format!("shellf-202601{:02}-000000.log", i + 1))
            .chain(["readme.txt".to_string()])
            .collect();
        let new = "shellf-20260201-000000.log";
        let delete = files_to_delete(&existing, new, 10);
        // 12 old + 1 new; keep 9 old + new, so the 3 oldest go.
        assert_eq!(
            delete,
            vec![
                "shellf-20260101-000000.log",
                "shellf-20260102-000000.log",
                "shellf-20260103-000000.log",
            ]
        );
    }

    #[test]
    fn nothing_to_delete_when_few_files() {
        let existing = vec!["shellf-20260101-000000.log".to_string()];
        assert!(files_to_delete(&existing, "shellf-20260102-000000.log", 10).is_empty());
        // The new name itself is never deleted, even if it already exists.
        let existing = vec!["shellf-20260102-000000.log".to_string()];
        assert!(files_to_delete(&existing, "shellf-20260102-000000.log", 1).is_empty());
    }
}
