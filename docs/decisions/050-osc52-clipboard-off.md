# 050 Remote programs cannot use the clipboard (OSC 52) in M1

- **Context:** OSC 52 lets a program on the server write the local clipboard, or read it back (`ESC ]52;c;?`). Reading leaks whatever the user copied (often passwords) to the server; writing happens silently, without any user action.
- **Decision:** `shellf-term` turns OSC 52 off in alacritty (`Osc52::Disabled`) and its event listener drops `ClipboardStore` and `ClipboardLoad` as well. Nothing is answered and nothing is copied. Writes may come back later as an opt-in setting per session; reads never.
- **Why:** The clipboard belongs to the user, not to the remote machine; copy and paste stay explicit (selection, Ctrl+Shift+C/V).
