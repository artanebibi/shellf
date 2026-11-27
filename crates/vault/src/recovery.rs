//! The 12-word recovery key (spec F9 and Security).
//!
//! Words come from the EFF Large Wordlist (`data/eff_large_wordlist.txt`, 7,776 words,
//! CC BY 4.0). 12 words chosen uniformly at random give about 155 bits.

/// Number of words in a recovery phrase.
pub const WORD_COUNT: usize = 12;

/// Number of words the user types back at setup to prove they wrote the phrase down.
pub const CHALLENGE_WORDS: usize = 4;

/// Credit line for the About screen (hard rule 9: CC BY data needs credit there).
pub const WORD_LIST_CREDIT: &str = "Recovery key words: EFF Large Wordlist by the Electronic \
    Frontier Foundation (eff.org/dice), licensed under CC BY 4.0.";

/// The recovery phrase. Wiped from memory on drop; `Debug` never shows the words.
pub struct RecoveryPhrase {
    _private: (),
}

/// Why typed text is not a valid recovery phrase. Never contains the typed words.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum PhraseError {
    /// Not exactly 12 words.
    #[error("a recovery key has 12 words; this has {found}")]
    WrongWordCount { found: usize },
    /// Word number `position` (1-based) is not in the word list.
    #[error("word {position} is not in the recovery word list")]
    UnknownWord { position: usize },
}

impl RecoveryPhrase {
    /// 12 words chosen uniformly at random (no modulo bias) from the OS random source.
    pub fn generate() -> Self {
        unimplemented!("vault worker")
    }

    /// Parses typed text: words separated by any whitespace, case-insensitive, surrounding
    /// spaces ignored. (Four list words contain a hyphen, so hyphens are not separators.)
    pub fn parse(input: &str) -> Result<Self, PhraseError> {
        let _ = input;
        unimplemented!("vault worker")
    }

    /// The 12 words in order, lower case. Show them only at setup or after the user typed
    /// the master password again.
    pub fn words(&self) -> Vec<&str> {
        unimplemented!("vault worker")
    }
}

/// The positions the user must type back at setup (spec F9: 4 of the 12 words).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Challenge {
    positions: [usize; CHALLENGE_WORDS],
}

impl Challenge {
    /// 4 distinct random positions, 1-based, in ascending order.
    pub fn random() -> Self {
        unimplemented!("vault worker")
    }

    /// The positions to ask for, 1-based, ascending.
    pub fn positions(&self) -> &[usize; CHALLENGE_WORDS] {
        &self.positions
    }

    /// For each answer (in the order of `positions`), whether it matches the phrase.
    /// Case-insensitive, surrounding spaces ignored.
    pub fn check(
        &self,
        phrase: &RecoveryPhrase,
        answers: &[&str; CHALLENGE_WORDS],
    ) -> [bool; CHALLENGE_WORDS] {
        let _ = (phrase, answers);
        unimplemented!("vault worker")
    }
}

/// The 7,776 words of the list, in list order.
pub fn word_list() -> &'static [&'static str] {
    unimplemented!("vault worker")
}
