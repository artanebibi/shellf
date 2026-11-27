# 056 Which keys the terminal encodes itself

- **Context:** Plain Ctrl keys must reach the shell (spec "UI layout"), app shortcuts are Ctrl+Shift, and Windows keyboard layouts produce characters through dead keys, AltGr and the IME.
- **Decision:** GPUI key bindings run first (Ctrl+Shift shortcuts, Ctrl+Tab, and Tab/Shift+Tab bound in the terminal's own context). Then the terminal encodes named keys, Ctrl+key and Alt+key with `encode_key`; plain typing, Shift, AltGr (Ctrl+Alt that types a character) and IME results arrive as text through GPUI's input handler and are sent as typed. IME composition shows in the IME's own window; only the result is sent.
- **Why:** Every layout types what its keys say, and no app shortcut can steal a plain Ctrl key from the shell.
