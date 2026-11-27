//! Master password strength meter and policy (spec F9: "a master password (with a strength
//! meter)"). Uses zxcvbn. See docs/decisions for the policy.

use zeroize::Zeroizing;

/// A master password needs at least this many characters.
pub const MIN_PASSWORD_CHARS: usize = 12;

/// ...and at least this zxcvbn score (0 to 4; 3 is "Good").
pub const MIN_SCORE: u8 = 3;

/// Only this many characters are rated (zxcvbn's own limit), so long input stays fast.
const RATED_CHARS: usize = 100;

/// Problem text when the password is empty.
const EMPTY_PROBLEM: &str = "Type a password.";
/// Problem text when zxcvbn gives no warning of its own.
const GENERIC_PROBLEM: &str = "Add another word or two. Uncommon words are better.";

/// The result of checking a candidate master password. Contains no part of the password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrengthReport {
    /// zxcvbn score, 0 (very weak) to 4 (strong).
    pub score: u8,
    /// Plain words for the meter: "Very weak", "Weak", "Fair", "Good" or "Strong".
    pub label: &'static str,
    /// True when the password meets the policy and may be used.
    pub acceptable: bool,
    /// One plain sentence on why it is not acceptable yet (or zxcvbn's warning), if any.
    pub problem: Option<String>,
    /// Short tips, such as "Add another word or two".
    pub suggestions: Vec<String>,
}

/// The meter label for a zxcvbn score.
pub fn label(score: u8) -> &'static str {
    match score {
        0 => "Very weak",
        1 => "Weak",
        2 => "Fair",
        3 => "Good",
        _ => "Strong",
    }
}

/// Rates a candidate master password. Fast enough to call on every keystroke; only the
/// first 100 characters are rated, so very long input cannot stall the caller.
///
/// Our copy of the rated text is wiped. zxcvbn itself keeps internal copies (its own
/// truncated string and the matched pieces in its result), which are freed without being
/// wiped; that is outside this crate's control.
pub fn evaluate(password: &str) -> StrengthReport {
    // Pre-sized to the whole input, so it never reallocates and leaves no copy behind.
    let mut rated = Zeroizing::new(String::with_capacity(password.len()));
    rated.extend(password.chars().take(RATED_CHARS));
    let entropy = zxcvbn::zxcvbn(&rated, &[]);
    let score = u8::from(entropy.score()).min(4);
    let long_enough = password.chars().count() >= MIN_PASSWORD_CHARS;
    let acceptable = long_enough && score >= MIN_SCORE;

    let feedback = entropy.feedback();
    let warning = feedback.and_then(|f| f.warning()).map(|w| w.to_string());
    let problem = if password.is_empty() {
        Some(EMPTY_PROBLEM.to_owned())
    } else if !long_enough {
        Some(format!(
            "Use at least {MIN_PASSWORD_CHARS} characters. A short sentence works well."
        ))
    } else if score < MIN_SCORE {
        Some(warning.unwrap_or_else(|| GENERIC_PROBLEM.to_owned()))
    } else {
        None
    };
    let suggestions = feedback
        .map(|f| {
            f.suggestions()
                .iter()
                .map(|s| s.to_string())
                .filter(|s| problem.as_deref() != Some(s.as_str()))
                .collect()
        })
        .unwrap_or_default();

    StrengthReport {
        score,
        label: label(score),
        acceptable,
        problem,
        suggestions,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels() {
        assert_eq!(label(0), "Very weak");
        assert_eq!(label(1), "Weak");
        assert_eq!(label(2), "Fair");
        assert_eq!(label(3), "Good");
        assert_eq!(label(4), "Strong");
    }

    #[test]
    fn empty() {
        let r = evaluate("");
        assert_eq!(r.score, 0);
        assert_eq!(r.label, "Very weak");
        assert!(!r.acceptable);
        assert_eq!(r.problem.as_deref(), Some("Type a password."));
    }

    #[test]
    fn common_password_is_refused_with_warning() {
        let r = evaluate("password");
        assert!(!r.acceptable);
        assert!(r.score < 3);
        // Too short wins over the zxcvbn warning.
        assert!(
            r.problem
                .as_deref()
                .is_some_and(|p| p.contains("12 characters"))
        );

        let r = evaluate("passwordpassword");
        assert!(!r.acceptable);
        let problem = r.problem.expect("problem");
        assert!(!problem.is_empty());
        assert!(!problem.contains("passwordpassword"));
    }

    #[test]
    fn short_but_random_is_refused() {
        let r = evaluate("x7#Kq!9vZ@");
        assert!(!r.acceptable, "{r:?}");
        assert!(
            r.problem
                .as_deref()
                .is_some_and(|p| p.contains("12 characters"))
        );
    }

    #[test]
    fn long_low_score_gets_a_problem() {
        let r = evaluate("aaaaaaaaaaaaaaaa");
        assert!(!r.acceptable);
        assert!(r.score < 3);
        assert!(r.problem.is_some());
    }

    #[test]
    fn a_few_uncommon_words_pass() {
        let r = evaluate("correct zebra quantum marmalade");
        assert!(r.acceptable, "{r:?}");
        assert!(r.score >= 3);
        assert!(matches!(r.label, "Good" | "Strong"));
        assert_eq!(r.problem, None);
    }

    #[test]
    fn long_input_is_fast_and_counted_fully() {
        let long = "correct zebra quantum marmalade ".repeat(10_000);
        let start = std::time::Instant::now();
        let r = evaluate(&long);
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
        assert!(r.acceptable);
    }

    #[test]
    fn report_contains_no_part_of_the_password() {
        let pw = "hunter2hunter2";
        let r = evaluate(pw);
        let printed = format!("{r:?}");
        assert!(!printed.contains("hunter"), "{printed}");
    }
}
