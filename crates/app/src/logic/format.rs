//! Plain-words text for the UI.

use std::time::Duration;

/// "Too many wrong attempts. Try again in N seconds." Rounds up, so it never says 0.
pub fn wait_message(remaining: Duration) -> String {
    let secs = whole_seconds_up(remaining).max(1);
    let unit = if secs == 1 { "second" } else { "seconds" };
    format!("Too many wrong attempts. Try again in {secs} {unit}.")
}

/// Seconds, rounded up.
pub fn whole_seconds_up(d: Duration) -> u64 {
    d.as_secs() + u64::from(d.subsec_nanos() > 0)
}

/// Status bar text, for example "Locks after 15 min idle".
pub fn auto_lock_status(minutes: u32) -> String {
    format!("Locks after {minutes} min idle")
}

/// "Type word #2, #5, #7 and #11".
pub fn challenge_prompt(positions: &[usize]) -> String {
    let words: Vec<String> = positions.iter().map(|p| format!("#{p}")).collect();
    match words.as_slice() {
        [] => String::new(),
        [one] => format!("Type word {one}"),
        [init @ .., last] => format!("Type word {} and {last}", init.join(", ")),
    }
}

/// Bytes as "12.3 MB" (1 MB = 1024 × 1024 bytes, as Task Manager counts).
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let b = bytes as f64;
    if b < KB {
        format!("{bytes} bytes")
    } else if b < KB * KB {
        format!("{:.1} KB", b / KB)
    } else if b < KB * KB * KB {
        format!("{:.1} MB", b / (KB * KB))
    } else {
        format!("{:.2} GB", b / (KB * KB * KB))
    }
}

/// How full the strength bar is for a zxcvbn score of 0 to 4: never empty, so even
/// "Very weak" shows a sliver of colour.
pub fn strength_fraction(score: u8) -> f32 {
    f32::from(score.min(4) + 1) / 5.0
}

/// A date as `2026-11-27` (UTC) from milliseconds since the Unix epoch; "unknown" for 0.
pub fn date_from_unix_ms(ms: u64) -> String {
    if ms == 0 {
        return "unknown".to_string();
    }
    let t = super::time::utc_parts(
        std::time::UNIX_EPOCH + std::time::Duration::from_millis(ms),
    );
    format!("{:04}-{:02}-{:02}", t.year, t.month, t.day)
}

/// Elapsed time in whole milliseconds.
pub fn millis(d: Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wait_message_rounds_up() {
        assert_eq!(
            wait_message(Duration::from_millis(1_200)),
            "Too many wrong attempts. Try again in 2 seconds."
        );
        assert_eq!(
            wait_message(Duration::from_millis(300)),
            "Too many wrong attempts. Try again in 1 second."
        );
        assert_eq!(
            wait_message(Duration::ZERO),
            "Too many wrong attempts. Try again in 1 second."
        );
        assert_eq!(
            wait_message(Duration::from_secs(60)),
            "Too many wrong attempts. Try again in 60 seconds."
        );
    }

    #[test]
    fn challenge_text() {
        assert_eq!(
            challenge_prompt(&[2, 5, 7, 11]),
            "Type word #2, #5, #7 and #11"
        );
        assert_eq!(challenge_prompt(&[3]), "Type word #3");
        assert_eq!(challenge_prompt(&[]), "");
    }

    #[test]
    fn bytes() {
        assert_eq!(format_bytes(512), "512 bytes");
        assert_eq!(format_bytes(2048), "2.0 KB");
        assert_eq!(format_bytes(80 * 1024 * 1024), "80.0 MB");
        assert_eq!(format_bytes(3 * 1024 * 1024 * 1024), "3.00 GB");
    }

    #[test]
    fn strength_bar() {
        assert!((strength_fraction(0) - 0.2).abs() < 1e-6);
        assert!((strength_fraction(4) - 1.0).abs() < 1e-6);
        assert!((strength_fraction(9) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn dates() {
        assert_eq!(date_from_unix_ms(0), "unknown");
        assert_eq!(date_from_unix_ms(1_795_787_109_000), "2026-11-27");
    }

    #[test]
    fn status_text() {
        assert_eq!(auto_lock_status(15), "Locks after 15 min idle");
    }
}
