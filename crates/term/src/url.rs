//! Finding `http`/`https` URLs in the grid (spec F3: clickable URLs).

use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Point};
use alacritty_terminal::term::Term;
use alacritty_terminal::term::cell::Flags;

/// The URL under `point`: an OSC 8 hyperlink with an `http(s)` target, or `http://...` /
/// `https://...` text, also when it continues on wrapped lines.
pub(crate) fn url_at<T>(term: &Term<T>, mut point: Point) -> Option<String> {
    let grid = term.grid();
    if grid[point].flags.contains(Flags::WIDE_CHAR_SPACER) && point.column.0 > 0 {
        point.column -= 1;
    }
    if let Some(link) = grid[point].hyperlink() {
        let uri = link.uri();
        if has_web_scheme(uri) {
            return Some(uri.to_owned());
        }
    }

    // The logical line around the point, one entry per character.
    let start = term.line_search_left(point);
    let end = term.line_search_right(point);
    let mut chars = Vec::new();
    let mut at = None;
    for line in start.line.0..=end.line.0 {
        let row = &grid[alacritty_terminal::index::Line(line)];
        for col in 0..term.columns() {
            let cell = &row[Column(col)];
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            if line == point.line.0 && col == point.column.0 {
                at = Some(chars.len());
            }
            chars.push(cell.c);
        }
    }
    let at = at?;
    find_url(&chars, at)
}

fn has_web_scheme(text: &str) -> bool {
    let lower = text.get(..8).unwrap_or(text).to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

fn is_url_char(c: char) -> bool {
    !c.is_whitespace()
        && !c.is_control()
        && !matches!(c, '<' | '>' | '"' | '`' | '{' | '}' | '|' | '\\' | '^')
        && (c as u32) < 0x2500 // box drawing and later symbols end a URL (panel borders)
}

/// Finds the URL in `chars` that covers index `at`.
pub(crate) fn find_url(chars: &[char], at: usize) -> Option<String> {
    let mut i = 0;
    while i < chars.len() {
        let rest: String = chars[i..chars.len().min(i + 8)].iter().collect();
        let starts_word = i == 0 || !chars[i - 1].is_alphanumeric();
        if starts_word && has_web_scheme(&rest) {
            let scheme_len = if rest.to_ascii_lowercase().starts_with("https://") {
                8
            } else {
                7
            };
            let mut end = i + scheme_len;
            while end < chars.len() && is_url_char(chars[end]) {
                end += 1;
            }
            let end = trim_end(&chars[i..end]) + i;
            if end > i + scheme_len {
                if (i..end).contains(&at) {
                    return Some(chars[i..end].iter().collect());
                }
                i = end;
                continue;
            }
        }
        i += 1;
    }
    None
}

/// Length of the URL after dropping trailing punctuation that is likely part of the
/// sentence: `.,;:!?'` and closing brackets without a matching opening one.
fn trim_end(url: &[char]) -> usize {
    let mut len = url.len();
    loop {
        let Some(&last) = url[..len].last() else {
            return len;
        };
        let count = |c: char| url[..len].iter().filter(|&&x| x == c).count();
        let drop = match last {
            '.' | ',' | ';' | ':' | '!' | '?' | '\'' | '*' => true,
            ')' => count('(') < count(')'),
            ']' => count('[') < count(']'),
            _ => false,
        };
        if !drop {
            return len;
        }
        len -= 1;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, at: usize) -> Option<String> {
        let chars: Vec<char> = text.chars().collect();
        find_url(&chars, at)
    }

    #[test]
    fn plain_url() {
        assert_eq!(
            find("see https://example.com/a?b=1 now", 10).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(find("see https://example.com/a now", 1), None);
        assert_eq!(find("see https://example.com/a now", 26), None);
    }

    #[test]
    fn trailing_punctuation_is_trimmed() {
        assert_eq!(
            find("(see http://example.com/x).", 6).as_deref(),
            Some("http://example.com/x")
        );
        assert_eq!(
            find("http://en.wikipedia.org/wiki/Rust_(language), ok", 3).as_deref(),
            Some("http://en.wikipedia.org/wiki/Rust_(language)")
        );
        assert_eq!(
            find("'https://example.com/'.", 3).as_deref(),
            Some("https://example.com/")
        );
    }

    #[test]
    fn needs_a_host_and_web_scheme() {
        assert_eq!(find("http:// alone", 2), None);
        assert_eq!(find("ftp://example.com", 2), None);
        assert_eq!(find("xhttp://example.com", 3), None);
        assert_eq!(
            find("HTTPS://EXAMPLE.COM", 3).as_deref(),
            Some("HTTPS://EXAMPLE.COM")
        );
    }

    #[test]
    fn stops_at_quotes_and_brackets() {
        assert_eq!(
            find("<a href=\"https://example.com/p\">", 12).as_deref(),
            Some("https://example.com/p")
        );
        assert_eq!(
            find("│https://example.com│", 5).as_deref(),
            Some("https://example.com")
        );
    }
}
