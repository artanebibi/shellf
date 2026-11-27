# M1 manual tests (owner, on Windows)

M1 adds real SSH sessions. You need one of your own Linux servers (or any SSH server) to
connect to. Do the M0 setup first (`docs/testing/M0-manual-tests.md`, "Before you start"):
unzip `shellf.exe`, optional `data` folder for portable mode, unlock. Tick what passes and
send back anything that does not, with a screenshot and the newest file in `data\logs\`.

1. **Quick connect.** Type `user@your-server` in the box at the top right (or press
   **Ctrl+Shift+K**) and press Enter. The tab shows *Connecting*, then asks whether to trust
   the server's key and shows its SHA-256 fingerprint. (To compare, run
   `ssh-keygen -lf /etc/ssh/ssh_host_ed25519_key.pub` on the server.) Click **Trust**: the
   shell appears. Close the tab (**Ctrl+Shift+W**) and connect again: no key question.
2. **Known hosts.** *Settings → Known hosts* lists the server with today's date. **Remove**
   it: the next connect asks again.
3. **Logins.** Try each one that applies to you, using **New** (**Ctrl+Shift+N**):
   - (a) A password; a wrong one shows "try again".
   - (b) A key file with a passphrase.
   - (c) The Windows OpenSSH agent or Pageant.
   - (d) Two-factor (keyboard-interactive).
   - (e) Quick connect alone ("Auto") with your usual keys in `C:\Users\you\.ssh\`.
4. **Full-screen programs.** Run `vim`, `htop`, `tmux` and `mc`. Colours, bold, lines, boxes,
   the cursor and wide characters (try `echo 日本語 😀`) look right. Mouse clicks work in
   htop and mc; **Shift+drag** still selects text there.
5. **Resize.** Resize the window with htop open: it redraws at once, and the status bar shows
   the new size (for example `120×32`).
6. **Keys reach the shell.** In bash, **Ctrl+C**, **Ctrl+R**, **Ctrl+A/E**, arrows,
   **Home/End**, **PgUp/PgDn**, **F1–F12** (in mc), **Tab** completion all work. In tmux,
   **Ctrl+B** works. AltGr characters (`@`, `{`, `€`) and accents (é) type correctly.
7. **Copy and paste.** Select with the mouse (double-click selects a word, triple-click a
   line, **Alt+drag** a block). **Ctrl+Shift+C** copies, **Ctrl+Shift+V** pastes; pasting
   several lines asks first (Enter pastes, Esc cancels). Right-click copies a selection or
   pastes. While the "paste several lines?" question is open, switching tabs must not paste
   into the other tab.
8. **Scrollback and search.** `seq 1 20000`, then the mouse wheel scrolls back.
   **Ctrl+Shift+F** finds text in the history (Enter: older match, Shift+Enter: newer, Esc:
   close).
9. **Links and zoom.** **Ctrl+click** a `https://` link: it opens in your browser.
   **Ctrl+=** / **Ctrl+-** / **Ctrl+mouse wheel** change the font size, and it is kept after a
   restart.
10. **Speed.** `cat` a big file (for example `head -c 100M /dev/urandom | base64`): the text
    flies by, and the window stays responsive (you can switch tabs or open Settings).
11. **Disconnect and reconnect.** Type `exit`: the tab says the shell ended and "Press R to
    reconnect". Press **R**: it reconnects in the same tab.
12. **Lock with sessions open.** Start `ping 8.8.8.8` (or `top`), press **Ctrl+Shift+L**,
    unlock again: the session is still running. Typing while locked does nothing. Then turn
    on *Settings → Security → Disconnect SSH sessions when shellf locks*, lock and unlock:
    the tab says it was closed when shellf locked.
13. **Changed host key.** (Optional; needs a server whose host key you can regenerate, or a
    second server behind the same address.) A changed key shows a red warning with both
    fingerprints, and only *Close*.
14. **GPU memory with 30 tabs.** Run `.\shellf.exe --stress-tabs 30`, unlock: 30 coloured
    test terminals. Note GPU memory in *Settings → Diagnostics* and in Task Manager.
