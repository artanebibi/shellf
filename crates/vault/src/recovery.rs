//! The 12-word recovery key (spec F9 and Security).
//!
//! Words come from the EFF Large Wordlist (`data/eff_large_wordlist.txt`, 7,776 words,
//! CC BY 4.0). 12 words chosen uniformly at random give about 155 bits.

use std::collections::HashMap;
use std::fmt;
use std::sync::OnceLock;

use zeroize::Zeroizing;

/// Number of words in a recovery phrase.
pub const WORD_COUNT: usize = 12;

/// Number of words the user types back at setup to prove they wrote the phrase down.
pub const CHALLENGE_WORDS: usize = 4;

/// Credit line for the About screen (hard rule 9: CC BY data needs credit there).
pub const WORD_LIST_CREDIT: &str = "Recovery key words: EFF Large Wordlist by the Electronic \
    Frontier Foundation (eff.org/dice), licensed under CC BY 4.0.";

/// Number of words in the list.
const LIST_LEN: usize = 7776;

const WORD_LIST_TEXT: &str = include_str!("../data/eff_large_wordlist.txt");

struct WordList {
    words: Vec<&'static str>,
    index: HashMap<&'static str, u16>,
}

fn list() -> &'static WordList {
    static LIST: OnceLock<WordList> = OnceLock::new();
    LIST.get_or_init(|| {
        // Lines are `ddddd<TAB>word`.
        let words: Vec<&'static str> = WORD_LIST_TEXT
            .lines()
            .filter_map(|line| line.split_once('\t').map(|(_, word)| word.trim()))
            .filter(|word| !word.is_empty())
            .collect();
        assert_eq!(words.len(), LIST_LEN, "bundled word list is damaged");
        let index = words
            .iter()
            .enumerate()
            .map(|(i, &word)| (word, i as u16))
            .collect();
        WordList { words, index }
    })
}

/// The recovery phrase. Wiped from memory on drop; `Debug` never shows the words.
pub struct RecoveryPhrase {
    /// Positions of the 12 words in the list.
    indices: Zeroizing<[u16; WORD_COUNT]>,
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
        let mut indices = Zeroizing::new([0u16; WORD_COUNT]);
        for slot in indices.iter_mut() {
            *slot = crate::random::below(LIST_LEN as u32) as u16;
        }
        Self { indices }
    }

    /// Parses typed text: words separated by any whitespace, case-insensitive, surrounding
    /// spaces ignored. (Four list words contain a hyphen, so hyphens are not separators.)
    pub fn parse(input: &str) -> Result<Self, PhraseError> {
        let found = input.split_whitespace().count();
        if found != WORD_COUNT {
            return Err(PhraseError::WrongWordCount { found });
        }
        let list = list();
        let mut indices = Zeroizing::new([0u16; WORD_COUNT]);
        for (i, word) in input.split_whitespace().enumerate() {
            let lower = Zeroizing::new(word.to_lowercase());
            indices[i] = *list
                .index
                .get(lower.as_str())
                .ok_or(PhraseError::UnknownWord { position: i + 1 })?;
        }
        Ok(Self { indices })
    }

    /// The 12 words in order, lower case. Show them only at setup or after the user typed
    /// the master password again.
    pub fn words(&self) -> Vec<&str> {
        let list = list();
        self.indices
            .iter()
            .map(|&i| list.words[usize::from(i)])
            .collect()
    }

    /// A second copy of the phrase (also wiped on drop). Private, so copies stay deliberate.
    pub(crate) fn duplicate(&self) -> Self {
        Self {
            indices: Zeroizing::new(*self.indices),
        }
    }

    /// The canonical text (12 lower-case words joined by single spaces): the Argon2id input
    /// for the recovery slot and the form stored in the vault body.
    pub(crate) fn canonical(&self) -> Zeroizing<String> {
        let words = &list().words;
        let len = self
            .indices
            .iter()
            .map(|&i| words[usize::from(i)].len())
            .sum::<usize>()
            + WORD_COUNT
            - 1;
        // Reserved up front, so the string never reallocates and leaves no copy behind.
        let mut text = Zeroizing::new(String::with_capacity(len));
        for (n, &i) in self.indices.iter().enumerate() {
            if n > 0 {
                text.push(' ');
            }
            text.push_str(words[usize::from(i)]);
        }
        debug_assert_eq!(text.len(), len);
        text
    }
}

impl fmt::Debug for RecoveryPhrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("RecoveryPhrase([redacted])")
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
        // Partial Fisher-Yates shuffle of 1..=12.
        let mut all: [usize; WORD_COUNT] = std::array::from_fn(|i| i + 1);
        for i in 0..CHALLENGE_WORDS {
            let j = i + crate::random::below((WORD_COUNT - i) as u32) as usize;
            all.swap(i, j);
        }
        let mut positions = [0usize; CHALLENGE_WORDS];
        positions.copy_from_slice(&all[..CHALLENGE_WORDS]);
        positions.sort_unstable();
        Self { positions }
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
        let words = phrase.words();
        std::array::from_fn(|i| {
            let expected = words.get(self.positions[i].wrapping_sub(1));
            let typed = Zeroizing::new(answers[i].trim().to_lowercase());
            expected.is_some_and(|word| *word == typed.as_str())
        })
    }
}

/// The 7,776 words of the list, in list order.
pub fn word_list() -> &'static [&'static str] {
    &list().words
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "abacus abdomen abdominal abide abiding ability ablaze able abnormal \
                          abrasion abrasive abreast";

    #[test]
    fn word_list_is_complete() {
        let words = word_list();
        assert_eq!(words.len(), 7776);
        assert_eq!(words[0], "abacus");
        assert_eq!(words[7775], "zoom");
        assert!(words.contains(&"t-shirt"));
        assert_eq!(list().index.len(), 7776, "words are unique");
        assert!(
            words
                .iter()
                .all(|w| w.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'))
        );
    }

    #[test]
    fn generate_gives_twelve_list_words() {
        let a = RecoveryPhrase::generate();
        let b = RecoveryPhrase::generate();
        assert_eq!(a.words().len(), 12);
        assert_ne!(a.words(), b.words(), "155 bits should not repeat");
        let back = RecoveryPhrase::parse(&a.canonical()).expect("parse");
        assert_eq!(back.words(), a.words());
    }

    #[test]
    fn parse_normalises() {
        let messy = "  ABACUS\tabdomen\n\nAbdominal abide  abiding ability ablaze able \
                     abnormal abrasion abrasive ABREAST \r\n";
        let phrase = RecoveryPhrase::parse(messy).expect("parse");
        assert_eq!(
            phrase.canonical().as_str(),
            SAMPLE.split_whitespace().collect::<Vec<_>>().join(" ")
        );
        assert_eq!(phrase.words()[0], "abacus");
    }

    #[test]
    fn parse_keeps_hyphens() {
        let text = "t-shirt yo-yo drop-down felt-tip abacus abacus abacus abacus abacus \
                    abacus abacus abacus";
        let phrase = RecoveryPhrase::parse(text).expect("parse");
        assert_eq!(
            &phrase.words()[..4],
            &["t-shirt", "yo-yo", "drop-down", "felt-tip"]
        );
        // "t shirt" is two words, so the count is wrong.
        let split = "t shirt yo-yo drop-down felt-tip abacus abacus abacus abacus abacus \
                     abacus abacus abacus";
        assert_eq!(
            RecoveryPhrase::parse(split).err(),
            Some(PhraseError::WrongWordCount { found: 13 })
        );
    }

    #[test]
    fn parse_wrong_count() {
        assert_eq!(
            RecoveryPhrase::parse("").err(),
            Some(PhraseError::WrongWordCount { found: 0 })
        );
        assert_eq!(
            RecoveryPhrase::parse("abacus abdomen").err(),
            Some(PhraseError::WrongWordCount { found: 2 })
        );
    }

    #[test]
    fn parse_unknown_word_never_echoes_it() {
        let text = "abacus abdomen abdominal abide abiding ability ablaze able abnormal \
                    abrasion xylophonic abreast";
        let err = RecoveryPhrase::parse(text).expect_err("error");
        assert_eq!(err, PhraseError::UnknownWord { position: 11 });
        let printed = format!("{err} {err:?}");
        assert!(!printed.contains("xylophonic"), "{printed}");
        assert!(!printed.contains("abacus"), "{printed}");
    }

    #[test]
    fn debug_is_redacted() {
        let phrase = RecoveryPhrase::parse(SAMPLE).expect("parse");
        let printed = format!("{phrase:?}");
        assert_eq!(printed, "RecoveryPhrase([redacted])");
    }

    #[test]
    fn challenge_properties() {
        for _ in 0..500 {
            let c = Challenge::random();
            let p = c.positions();
            assert!(p.iter().all(|&x| (1..=12).contains(&x)), "{p:?}");
            assert!(
                p.windows(2).all(|w| w[0] < w[1]),
                "ascending and distinct: {p:?}"
            );
        }
    }

    #[test]
    fn challenge_covers_every_position() {
        let mut seen = [0usize; 13];
        for _ in 0..3000 {
            for &p in Challenge::random().positions() {
                seen[p] += 1;
            }
        }
        // Each position appears with probability 1/3 per challenge: about 1000 times.
        for (pos, &count) in seen.iter().enumerate().skip(1) {
            assert!((800..1200).contains(&count), "position {pos}: {count}");
        }
    }

    #[test]
    fn challenge_check() {
        let phrase = RecoveryPhrase::parse(SAMPLE).expect("parse");
        let c = Challenge {
            positions: [1, 5, 8, 12],
        };
        assert_eq!(
            c.check(&phrase, &["abacus", " ABIDING ", "Able", "abrasive"]),
            [true, true, true, false]
        );
        assert_eq!(
            c.check(&phrase, &["", "", "", "abreast"]),
            [false, false, false, true]
        );
    }

    #[test]
    fn word_selection_is_roughly_uniform() {
        // 12 words × 6,000 phrases = 72,000 draws: check halves and the mean of the indices.
        let mut low = 0usize;
        let mut sum = 0u64;
        let draws = 6000 * WORD_COUNT;
        for _ in 0..6000 {
            for &i in RecoveryPhrase::generate().indices.iter() {
                assert!(usize::from(i) < LIST_LEN);
                if usize::from(i) < LIST_LEN / 2 {
                    low += 1;
                }
                sum += u64::from(i);
            }
        }
        let half = draws / 2;
        assert!(
            low.abs_diff(half) < draws / 50,
            "{low} of {draws} in the lower half"
        );
        let mean = sum as f64 / draws as f64;
        assert!((mean - 3887.5).abs() < 60.0, "mean index {mean}");
    }
}
