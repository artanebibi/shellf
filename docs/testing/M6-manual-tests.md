# M6 manual tests: macros, backup, installer (owner, on Windows)

Unzip the test build. You can run `shellf.exe` directly, or install with `shellf-x64.msi`
(test 10). Your vault opens as before; nothing in it changes until you use the new features.

You need one SSH server you can log in to.

## Macros

1. **Record.** Open a session and press Ctrl+Shift+R. The first time, a note says that
   everything you type is recorded, passwords too, and kept encrypted in the vault. The title bar shows a red **Recording… Stop**. Type `cd /tmp`,
   Enter, wait two seconds, type `ls`, Enter. Press Ctrl+Shift+R again.
2. **Edit.** The macro editor opens on the new macro ("Recorded <date and time>"). It reads
   like `cd /tmp{enter}`, then on the next line `{wait 2000}ls{enter}` (line breaks are only
   for reading; `{enter}` presses Enter). Give it a name. Type `{foo}` somewhere: a plain
   error with the line and column shows; remove it again.
3. **Run.** Open a second session, press Ctrl+Shift+O (or click **Macros** in the title bar),
   pick the macro and click **Run in this pane**: the commands run, with the pause.
4. **MultiExec.** Open two panes, turn MultiExec on (Ctrl+Shift+M), and use **Run in MultiExec
   panes**: both panes run it. Make a macro with `{wait 5000}` in it, run it, and press Esc
   in the terminal during the wait: it stops, and nothing more is typed.
5. **Start macro.** Edit a saved session → Advanced → On login → **Macro to run at start** →
   your macro. Connect: it runs once you are logged in. With Auto-reconnect on, drop the
   connection (turn Wi-Fi off and on): it runs again after the reconnect.
6. **Lock.** Start recording, then press Ctrl+Shift+L and unlock: the recording is gone (not
   saved) and nothing was typed while locked.

## Backup and restore

7. **Back up.** Settings → Vault → **Backup and restore** → **Back up the vault…** → save it
   in Documents. Then change your master password (Settings → Master password).
8. **Restore.** Lock (Ctrl+Shift+L). On the unlock screen, click **Restore from a backup…**,
   pick the file. Your new password does not open it; the old one does (and so does your
   recovery key, which then asks you for a new master password). Click **Replace the vault on
   this PC**: your sessions from the backup are there. In `%APPDATA%\shellf` there is now a
   `vault-before-restore-<date>-<time>.bin` (your vault from before, still encrypted). If you
   had "open with the Windows account" on, it is off now; switch it on again if you want.
9. **Export unencrypted.** Same section → **Export unencrypted…**: a wrong password is
   refused; with the right one, a `.json` file is saved that holds everything in plain text.
   Delete it afterwards.

## Installer

10. **Install.** Double-click `shellf-x64.msi`. SmartScreen may warn (the build is not signed):
    More info → Run anyway. No admin prompt. shellf is in the Start menu and opens your
    vault as usual.
11. **Uninstall.** Settings → Apps → shellf → Uninstall. The Start-menu entry goes;
    `%APPDATA%\shellf` (your vault and settings) is still there.

## Accessibility

12. **Keyboard only.** In the macro editor, the restore screen and Settings → Backup and
    restore, use only Tab, Shift+Tab, Enter, Space and Esc: every button and field can be
    reached, the focused one has a visible ring, and Esc closes dialogs.
13. **High contrast.** Turn on a Windows contrast theme (Settings → Accessibility → Contrast
    themes), then restart shellf: the window uses shellf's High Contrast theme. Choosing a
    window theme in Settings → Appearance overrides it.
14. **What shellf protects.** Settings → Security starts with a short note on what shellf
    protects and what it cannot (malware running as you, hibernation files), and suggests
    BitLocker.

If something fails, tell me the test number and what you saw.
