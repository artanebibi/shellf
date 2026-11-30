//! The light/dark switch in Settings (owner feedback): it moves to the light or dark
//! version of the theme in use, not to the built-in default.

/// Word pairs that tell a theme's light and dark versions apart.
const PAIRS: [(&str, &str); 3] = [("Light", "Dark"), ("Latte", "Mocha"), ("Day", "Night")];

/// The light or dark counterpart of `name` among `names` (compared without regard to
/// case): "Solarized Dark" ↔ "Solarized Light", "Catppuccin Latte" ↔ "Catppuccin Mocha",
/// "shellf Warm" ↔ "shellf Warm Light". `None` when the theme has no counterpart.
pub fn counterpart<'a>(name: &str, names: impl IntoIterator<Item = &'a str>) -> Option<String> {
    let names: Vec<&str> = names.into_iter().collect();
    let words: Vec<&str> = name.split_whitespace().collect();
    let mut candidates = Vec::new();
    for (i, word) in words.iter().enumerate() {
        for (a, b) in PAIRS {
            let swap = if word.eq_ignore_ascii_case(a) {
                b
            } else if word.eq_ignore_ascii_case(b) {
                a
            } else {
                continue;
            };
            let mut swapped = words.clone();
            swapped[i] = swap;
            candidates.push(swapped.join(" "));
        }
    }
    // A theme named only for one side: "shellf Warm" + " Light", or the word taken off.
    for suffix in ["Light", "Dark"] {
        match words.last() {
            Some(last) if last.eq_ignore_ascii_case(suffix) => {
                candidates.push(words[..words.len() - 1].join(" "));
            }
            _ => candidates.push(format!("{name} {suffix}")),
        }
    }
    candidates.into_iter().find_map(|c| {
        names
            .iter()
            .find(|n| n.eq_ignore_ascii_case(&c) && !n.eq_ignore_ascii_case(name))
            .map(|n| (*n).to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const NAMES: [&str; 9] = [
        "shellf Warm",
        "shellf Warm Light",
        "Solarized Dark",
        "Solarized Light",
        "Catppuccin Latte",
        "Catppuccin Mocha",
        "One Half Dark",
        "One Half Light",
        "Dracula",
    ];

    #[test]
    fn pairs() {
        let c = |n| counterpart(n, NAMES);
        assert_eq!(c("Solarized Dark").as_deref(), Some("Solarized Light"));
        assert_eq!(c("solarized light").as_deref(), Some("Solarized Dark"));
        assert_eq!(c("Catppuccin Mocha").as_deref(), Some("Catppuccin Latte"));
        assert_eq!(c("One Half Light").as_deref(), Some("One Half Dark"));
        assert_eq!(c("shellf Warm").as_deref(), Some("shellf Warm Light"));
        assert_eq!(c("shellf Warm Light").as_deref(), Some("shellf Warm"));
        assert_eq!(c("Dracula"), None);
    }
}
