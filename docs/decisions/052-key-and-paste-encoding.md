# 052 Key and paste encoding details

- **Context:** The spec asks for xterm behaviour; a few cases are left open by it.
- **Decision:** F13-F24 are sent as Shift+F1-F12 (xterm's terminfo `kf13`-`kf24`). Ctrl+2..8 give NUL, ESC, FS, GS, RS, US, DEL like the VT220; Ctrl with any other non-letter sends the character unchanged. Ctrl+Backspace sends the other code (DEL vs ^H). Paste markers (`ESC [200~`, `ESC [201~`) are removed from pasted text even when bracketed paste is off, until none is left. `is_multiline` ignores line breaks at the very end, so pasting `ls\n` is one line. Mouse positions that do not fit the program's encoding are not sent.
- **Why:** These match what xterm users expect, and the paste rules keep pasted text from ending a bracketed paste early or slipping past the multi-line warning with extra commands.
