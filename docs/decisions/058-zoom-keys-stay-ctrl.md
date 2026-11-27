# 058 Terminal zoom keeps Ctrl+= and Ctrl+-

- **Context:** M1 review: every other app shortcut uses Ctrl+Shift so plain Ctrl keys reach the shell, but zoom uses Ctrl+= and Ctrl+-, and Ctrl+- is how some terminals type `^_` (undo in Emacs and readline).
- **Decision:** Keep Ctrl+= and Ctrl+- (and Ctrl+scroll) for zoom inside the terminal, as the spec's shortcut table lists them. `^_` stays available as Ctrl+/ and Ctrl+7 (decision 052).
- **Why:** The spec's shortcut table is explicit, and users know these keys from browsers and Windows Terminal; the one control code they shadow has other keys.
