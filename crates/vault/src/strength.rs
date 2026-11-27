//! Master password strength meter and policy (spec F9: "a master password (with a strength
//! meter)"). Uses zxcvbn. See docs/decisions for the policy.

/// A master password needs at least this many characters.
pub const MIN_PASSWORD_CHARS: usize = 12;

/// ...and at least this zxcvbn score (0 to 4; 3 is "Good").
pub const MIN_SCORE: u8 = 3;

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

/// Rates a candidate master password. Fast enough to call on every keystroke; only the
/// first 100 characters are rated, so very long input cannot stall the caller.
pub fn evaluate(password: &str) -> StrengthReport {
    let _ = password;
    unimplemented!("vault worker")
}
