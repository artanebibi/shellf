# M0 manual tests (owner, on Windows)

These check what only a real Windows PC can: the window, the screens, locking and the
performance numbers. Each test says what to do and what you should see. Tick the ones
that pass and send back the numbers from tests 10 and 11. If a step fails, write down the
step number and what you saw; a screenshot helps.

## Before you start

1. **Get `shellf.exe`.** Either download it from GitHub Actions (repository → **Actions** →
   latest run → **Artifacts** → `shellf-windows-x64`), or build it yourself: see
   "Building and checks" in `README.md` (`scripts\build-release.ps1`).
2. **Use a test folder.** Put `shellf.exe` in an empty folder, for example
   `C:\shellf-test\`, and create an empty folder named `data` next to it. This is
   *portable mode*: shellf keeps every file in `C:\shellf-test\data\` and nothing in
   `%APPDATA%`. To start a test from scratch, close shellf and empty the `data` folder.

## Tests

1. **First run.** Start `shellf.exe`. You see a welcome screen with a warning that a
   forgotten master password plus a lost recovery key means the data is gone. Nothing
   else (no sidebar, no toolbar).
2. **Strength meter.** Choose *Create master password*. Type `password`: the meter says
   *Very weak* or *Weak* and asks for at least 12 characters. Type four unrelated words
   (for example `copper violin harbor seven`): it says *Good* or *Strong*. *Continue*
   stays greyed out until the second field matches. Press **Enter** to continue.
3. **Recovery key.** After "Setting up your vault…" (a few seconds) you see 12 numbered
   words. There is no copy button. Write the words down. *Continue* works only after you
   tick "I have written down my recovery key".
4. **Confirm the key.** You are asked for 4 of the words. Type one wrong on purpose: that
   field gets a plain message. Fix it: the main window opens.
5. **Main window.** Six areas: toolbar (top), *Sessions* sidebar ("No sessions yet"), tab
   bar, a welcome message in the middle, *Files* panel (right) and status bar ("0 online
   · 0 offline", "Locks after 15 min idle"). Hovering *New*, *Split*, *MultiExec* or
   *Map* says it is coming in a later version. **Ctrl+Shift+S** and **Ctrl+Shift+B** hide
   and show the sidebar and the files panel.
6. **Restart and unlock** (acceptance test). Close shellf and start it again. Only the
   unlock screen shows: the name, one password field, *Unlock* and *Use recovery key*.
   Type your password and press Enter: the main window opens within about 2 seconds.
7. **Wrong-password delay** (acceptance test). Lock with **Ctrl+Shift+L**. Type a wrong
   password 5 times. From the 5th, a countdown appears ("Try again in 2 seconds"), then 4,
   8, 16, 32 and 60 seconds, and *Unlock* is greyed out meanwhile. Close and reopen shellf
   during a countdown: the countdown continues. Then unlock with the right password.
8. **Recovery key unlock** (acceptance test). Lock, choose *Use recovery key* and type the
   12 words with spaces. Try 11 words first: a plain message, and your words are not
   repeated back. With all 12 you must set a new master password; then the main window
   opens. Lock again: the old password no longer works, the new one does.
9. **Locking.**
   - (a) The toolbar *Lock* button and **Ctrl+Shift+L** lock immediately.
   - (b) **Win+L**, then log back in to Windows: shellf shows its unlock screen.
   - (c) Sleep the PC (Start → Power → Sleep), wake it: shellf is locked. On a laptop,
     also try closing and opening the lid.
   - (d) Type your password, press Enter, and press **Win+L** straight away (within a
     second): when you come back, shellf must still be locked.
   - (e) In *Settings*, set auto-lock to **1 minute**, then leave the keyboard and mouse
     alone for about 1½ minutes: shellf locks. Restart shellf: the 1-minute setting is
     kept.
10. **Numbers to send back.** Unlock, open *Settings* → *Diagnostics* and note: cold start
    (ms), memory, GPU memory (dedicated and shared), and "Keys pinned in memory". Also open
    Task Manager → *Details*, right-click a column header → *Select columns* → tick
    *Dedicated GPU memory* and *Shared GPU memory*, and note those values for
    `shellf.exe`. Targets: cold start under 300 ms; memory under 80 MB.
11. **GPU stress (30 tabs).** Close shellf. In the test folder, open PowerShell and run
    `.\shellf.exe --stress-tabs 30`. Unlock: 30 coloured test tabs appear. Click through a
    few and press **Ctrl+Tab** / **Ctrl+Shift+Tab**. Note Task Manager's dedicated and
    shared GPU memory again (target: under 150 MB) and whether switching tabs feels instant.
12. **Settings.** *Change master password* works (it takes about 2 seconds) and the new
    password is needed after the next lock. *Show recovery key* asks for the password
    first. A wrong password there 5 times starts the same countdown. *About* shows the
    version, "Built with GPUI" and the EFF word-list credit.
13. **One copy only.** With shellf running, start `shellf.exe` again: a box says "shellf is
    already running."
14. **Keyboard only.** Empty the `data` folder and do the first run without the mouse:
    **Tab** moves between buttons and fields, **Enter** or **Space** presses the focused
    button or ticks the box.
15. **Nothing readable on disk.** Open `data\vault.bin` in Notepad: unreadable characters,
    none of your words or settings. `data\settings.toml` holds only the auto-lock minutes
    and the window size. The newest file in `data\logs\` contains no password and no
    recovery words.
16. **Damaged vault (optional).** Close shellf and copy `vault.bin` somewhere safe. Open
    `data\vault.bin` in Notepad, delete a few characters in the middle, and save. Start
    shellf and unlock: it opens the backup copy and tells you so. Afterwards, close shellf
    and put your copy back.
