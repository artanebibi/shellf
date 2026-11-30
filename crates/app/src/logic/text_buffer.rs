//! The editing state behind a text field: content, selection and IME composition.
//!
//! The content lives in a zeroizing buffer and is never grown in place, so no stale copy of
//! a typed password is left behind in freed memory (hard rule 7). For masked fields the
//! platform IME only ever sees bullets: every offset it gets is a character index into a
//! bullet string, never the real text.

use std::ops::Range;

use zeroize::{Zeroize, Zeroizing};

/// What a masked field shows for each character.
pub const BULLET: char = '\u{2022}';

/// Content plus selection of one text field. `Debug` never shows the content.
pub struct TextBuffer {
    text: Zeroizing<String>,
    selected: Range<usize>,
    reversed: bool,
    marked: Option<Range<usize>>,
    masked: bool,
    max_chars: usize,
    /// Keeps line breaks (`\n`); never masked.
    multiline: bool,
}

impl std::fmt::Debug for TextBuffer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TextBuffer")
            .field("masked", &self.masked)
            .finish_non_exhaustive()
    }
}

impl TextBuffer {
    /// An empty buffer that accepts at most `max_chars` characters.
    pub fn new(masked: bool, max_chars: usize) -> Self {
        Self {
            text: Zeroizing::new(String::new()),
            selected: 0..0,
            reversed: false,
            marked: None,
            masked,
            max_chars,
            multiline: false,
        }
    }

    /// An empty multi-line buffer: line breaks are kept as `\n` (Windows `\r\n` too).
    pub fn new_multiline(max_chars: usize) -> Self {
        Self {
            multiline: true,
            ..Self::new(false, max_chars)
        }
    }

    pub fn is_multiline(&self) -> bool {
        self.multiline
    }

    /// The start of the line holding `offset` (bytes).
    pub fn line_start(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        self.text[..offset].rfind('\n').map_or(0, |i| i + 1)
    }

    /// The end of the line holding `offset` (bytes), before its line break.
    pub fn line_end(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        self.text[offset..]
            .find('\n')
            .map_or(self.text.len(), |i| offset + i)
    }

    /// The content. Keep the borrow short and never log it.
    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn is_masked(&self) -> bool {
        self.masked
    }

    pub fn set_masked(&mut self, masked: bool) {
        self.masked = masked;
    }

    /// Wipes the content and resets the selection.
    pub fn clear(&mut self) {
        self.text.zeroize();
        self.selected = 0..0;
        self.reversed = false;
        self.marked = None;
    }

    /// Moves the content out (still zeroizing) and leaves the buffer empty.
    pub fn take(&mut self) -> Zeroizing<String> {
        let taken = std::mem::replace(&mut self.text, Zeroizing::new(String::new()));
        self.clear();
        taken
    }

    pub fn selected_range(&self) -> Range<usize> {
        self.selected.clone()
    }

    pub fn selection_reversed(&self) -> bool {
        self.reversed
    }

    pub fn marked_range(&self) -> Option<Range<usize>> {
        self.marked.clone()
    }

    pub fn unmark(&mut self) {
        self.marked = None;
    }

    /// Where the caret is (byte offset).
    pub fn cursor(&self) -> usize {
        if self.reversed {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    pub fn move_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        self.selected = offset..offset;
        self.reversed = false;
    }

    pub fn select_to(&mut self, offset: usize) {
        let offset = self.clamp(offset);
        if self.reversed {
            self.selected.start = offset;
        } else {
            self.selected.end = offset;
        }
        if self.selected.end < self.selected.start {
            self.reversed = !self.reversed;
            self.selected = self.selected.end..self.selected.start;
        }
    }

    pub fn select_all(&mut self) {
        self.selected = 0..self.text.len();
        self.reversed = false;
    }

    /// The character boundary before `offset`.
    pub fn previous_boundary(&self, offset: usize) -> usize {
        self.text[..self.clamp(offset)]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    /// The character boundary after `offset`.
    pub fn next_boundary(&self, offset: usize) -> usize {
        let offset = self.clamp(offset);
        self.text[offset..]
            .chars()
            .next()
            .map_or(self.text.len(), |c| offset + c.len_utf8())
    }

    /// Replaces `range` (bytes) with `new_text` and puts the caret after it. Line breaks
    /// and tabs become spaces, other control characters are dropped, and text beyond the
    /// length limit is cut off.
    pub fn replace(&mut self, range: Range<usize>, new_text: &str) {
        let inserted = self.splice(range, new_text);
        self.selected = inserted.end..inserted.end;
        self.reversed = false;
        self.marked = None;
    }

    /// Replaces `range` with `new_text` as IME composition text (marked), with the
    /// selection given relative to the new text (bytes), or the caret after it.
    pub fn replace_and_mark(
        &mut self,
        range: Range<usize>,
        new_text: &str,
        selection_in_new: Option<Range<usize>>,
    ) {
        let inserted = self.splice(range, new_text);
        self.marked = (!inserted.is_empty()).then_some(inserted.clone());
        self.selected = match selection_in_new {
            Some(sel) => {
                let start = self.clamp(inserted.start + sel.start).min(inserted.end);
                let end = self.clamp(inserted.start + sel.end).min(inserted.end);
                start.min(end)..start.max(end)
            }
            None => inserted.end..inserted.end,
        };
        self.reversed = false;
    }

    /// Splices and returns the byte range of the inserted text.
    fn splice(&mut self, range: Range<usize>, new_text: &str) -> Range<usize> {
        let start = self.clamp(range.start.min(range.end));
        let end = self.clamp(range.end.max(range.start));
        let kept_chars = self.text[..start].chars().count() + self.text[end..].chars().count();
        let room = self.max_chars.saturating_sub(kept_chars);

        let mut next = Zeroizing::new(String::with_capacity(
            self.text
                .len()
                .max(start + new_text.len() + (self.text.len() - end)),
        ));
        next.push_str(&self.text[..start]);
        let mut added = 0;
        for c in new_text.chars() {
            if added >= room {
                break;
            }
            match c {
                '\n' if self.multiline => next.push('\n'),
                '\r' if self.multiline => continue,
                '\n' | '\r' | '\t' => next.push(' '),
                c if c.is_control() => continue,
                c => next.push(c),
            }
            added += 1;
        }
        let inserted_end = next.len();
        next.push_str(&self.text[end..]);
        self.text = next;
        start..inserted_end
    }

    /// Nearest character boundary at or before `offset`, within the content.
    fn clamp(&self, offset: usize) -> usize {
        let mut offset = offset.min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        offset
    }

    // ----- Offsets the platform IME sees (UTF-16, or bullet characters when masked) -----

    /// Byte offset to the IME's offset.
    pub fn to_ime(&self, offset: usize) -> usize {
        let prefix = &self.text[..self.clamp(offset)];
        if self.masked {
            prefix.chars().count()
        } else {
            prefix.chars().map(char::len_utf16).sum()
        }
    }

    /// The IME's offset to a byte offset.
    pub fn byte_from_ime(&self, ime_offset: usize) -> usize {
        let mut units = 0;
        for (i, c) in self.text.char_indices() {
            if units >= ime_offset {
                return i;
            }
            units += if self.masked { 1 } else { c.len_utf16() };
        }
        self.text.len()
    }

    pub fn range_to_ime(&self, range: &Range<usize>) -> Range<usize> {
        self.to_ime(range.start)..self.to_ime(range.end)
    }

    pub fn range_from_ime(&self, range: &Range<usize>) -> Range<usize> {
        self.byte_from_ime(range.start)..self.byte_from_ime(range.end)
    }

    /// The text the IME may read for an IME range: bullets for masked fields.
    pub fn ime_text(&self, range: &Range<usize>) -> String {
        let bytes = self.range_from_ime(range);
        if self.masked {
            let count = self.text[bytes].chars().count();
            std::iter::repeat_n(BULLET, count).collect()
        } else {
            self.text[bytes].to_string()
        }
    }

    // ----- Offsets in the text that is drawn (bullets when masked) -----

    /// Byte offset in the content to byte offset in the drawn text.
    pub fn to_display(&self, offset: usize) -> usize {
        if self.masked {
            self.text[..self.clamp(offset)].chars().count() * BULLET.len_utf8()
        } else {
            self.clamp(offset)
        }
    }

    /// Byte offset in the drawn text to byte offset in the content.
    pub fn byte_from_display(&self, display_offset: usize) -> usize {
        if self.masked {
            let index = display_offset / BULLET.len_utf8();
            self.text
                .char_indices()
                .nth(index)
                .map_or(self.text.len(), |(i, _)| i)
        } else {
            self.clamp(display_offset)
        }
    }

    /// Number of bullets a masked field draws.
    pub fn char_count(&self) -> usize {
        self.text.chars().count()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn multiline_keeps_line_breaks_and_finds_lines() {
        let mut b = TextBuffer::new_multiline(100);
        b.replace(0..0, "ab\r\ncd\nef\tg");
        assert_eq!(b.text(), "ab\ncd\nef g");
        assert_eq!((b.line_start(4), b.line_end(4)), (3, 5));
        assert_eq!((b.line_start(0), b.line_end(0)), (0, 2));
        assert_eq!((b.line_start(9), b.line_end(7)), (6, 10));
        let mut one = TextBuffer::new(false, 100);
        one.replace(0..0, "a\nb");
        assert_eq!(one.text(), "a b");
    }

    fn buffer(text: &str, masked: bool) -> TextBuffer {
        let mut b = TextBuffer::new(masked, 100);
        b.replace(0..0, text);
        b
    }

    #[test]
    fn typing_and_deleting() {
        let mut b = TextBuffer::new(false, 100);
        b.replace(0..0, "helo");
        b.move_to(3);
        b.replace(b.selected_range(), "l");
        assert_eq!(b.text(), "hello");
        assert_eq!(b.cursor(), 4);
        // Backspace
        let start = b.previous_boundary(b.cursor());
        b.replace(start..b.cursor(), "");
        assert_eq!(b.text(), "helo");
        assert_eq!(b.cursor(), 3);
    }

    #[test]
    fn multibyte_boundaries() {
        let b = buffer("aé😀b", false);
        assert_eq!(b.next_boundary(0), 1);
        assert_eq!(b.next_boundary(1), 3);
        assert_eq!(b.next_boundary(3), 7);
        assert_eq!(b.previous_boundary(7), 3);
        assert_eq!(b.previous_boundary(0), 0);
        assert_eq!(b.next_boundary(8), 8);
        // A range that splits a character is pulled back to a boundary.
        let mut b = b;
        b.replace(2..2, "x");
        assert_eq!(b.text(), "axé😀b");
    }

    #[test]
    fn selection() {
        let mut b = buffer("abcdef", false);
        b.move_to(3);
        b.select_to(1);
        assert_eq!(b.selected_range(), 1..3);
        assert!(b.selection_reversed());
        assert_eq!(b.cursor(), 1);
        b.select_to(5);
        assert_eq!(b.selected_range(), 3..5);
        b.select_all();
        assert_eq!(b.selected_range(), 0..6);
    }

    #[test]
    fn control_characters_and_limit() {
        let mut b = TextBuffer::new(false, 5);
        b.replace(0..0, "a\nb\u{7}c\tdefgh");
        assert_eq!(b.text(), "a bc ");
        b.move_to(2);
        b.replace(2..2, "zzz");
        assert_eq!(b.text(), "a bc ", "full buffer takes no more text");
    }

    #[test]
    fn take_and_clear_empty_the_buffer() {
        let mut b = buffer("secret", true);
        let taken = b.take();
        assert_eq!(taken.as_str(), "secret");
        assert!(b.is_empty());
        assert_eq!(b.selected_range(), 0..0);
        let mut b = buffer("secret", true);
        b.clear();
        assert!(b.is_empty());
        assert_eq!(b.cursor(), 0);
    }

    #[test]
    fn ime_offsets_plain_use_utf16() {
        let b = buffer("a😀b", false);
        assert_eq!(b.to_ime(1), 1);
        assert_eq!(b.to_ime(5), 3);
        assert_eq!(b.byte_from_ime(3), 5);
        assert_eq!(b.ime_text(&(0..3)), "a😀");
    }

    #[test]
    fn masked_ime_and_display_never_show_the_text() {
        let b = buffer("a😀b", true);
        assert_eq!(b.to_ime(5), 2);
        assert_eq!(b.byte_from_ime(2), 5);
        assert_eq!(b.ime_text(&(0..3)), "\u{2022}\u{2022}\u{2022}");
        assert_eq!(b.to_display(5), 6);
        assert_eq!(b.byte_from_display(6), 5);
        assert_eq!(b.byte_from_display(9), 6);
        assert_eq!(b.char_count(), 3);
        let b = buffer("zq-secret-9", true);
        assert!(!format!("{b:?}").contains("zq-secret"));
    }

    #[test]
    fn composition() {
        let mut b = buffer("ab", false);
        b.move_to(1);
        b.replace_and_mark(1..1, "xy", Some(1..1));
        assert_eq!(b.text(), "axyb");
        assert_eq!(b.marked_range(), Some(1..3));
        assert_eq!(b.selected_range(), 2..2);
        b.replace(b.marked_range().unwrap_or(1..3), "Z");
        assert_eq!(b.text(), "aZb");
        assert_eq!(b.marked_range(), None);
    }
}
