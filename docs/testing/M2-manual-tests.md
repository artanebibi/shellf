# M2 manual tests (owner, on Windows)

Unzip the test build and run `shellf.exe`. Your vault from M1 opens as before: sessions,
folders and settings from M1 are kept, and the new options start at their defaults.

You need one SSH server you can log in to with a password (and, for test 4, with a key).

## Saved sessions and logins

1. **A new session needs only three things.** Press Ctrl+Shift+N (or New). Fill in host,
   username and country, leave everything else, and click **Save and connect**. A tab opens
   and connects, and the session appears in the sidebar.
2. **Saved password.** Make a session with auth method Password and no saved password. When
   it asks for the password, tick **Save in the vault** and log in. Close the tab, then
   double-click the session: it connects with no prompt at all.
3. **Wrong saved password.** Edit that session, type a wrong password, keep "Save password in
   the vault" ticked, Save, and open it. shellf asks again and offers to replace the saved
   one; give the right one and it is saved instead.
4. **Key in the vault.** New session → auth method Private key → **Stored in the vault** →
   pick your key file. If the key has a passphrase, enter it and tick "Save passphrase in the
   vault". Save and connect: no prompt.
5. **One click.** Settings → Terminal → Sessions → "Open saved sessions with one click". Now a
   single click on a session opens it. Turn it off again if you prefer double-click.

## Folders, search, menus

6. **Folders inside folders.** Right-click empty sidebar space → New folder. Make a folder
   inside it (right-click the folder → New folder). Drag a session into a folder and back out,
   and drag one folder into another. Dragging a folder into its own subfolder is refused.
7. **Open/closed is remembered.** Close a folder (click its arrow or press Left), restart
   shellf and unlock: the folder is still closed.
8. **Search.** Type part of a name, host, username or tag in the search box: only matching
   sessions show, inside their folders. Esc clears the search.
9. **Right-click menus.** On a session: Open, Edit, Duplicate, Copy host, Delete. On a folder:
   New session here, Rename, Open all as tabs, Theme and tab colour, Delete.
10. **200 sessions.** Settings → Diagnostics → **Add 200 test sessions**. Restart and unlock:
    the sidebar should appear at once, with a "Test sessions" folder. Delete that folder with
    "Delete everything in it" when you are done.

## Themes

11. **Live preview.** Press Ctrl+Shift+T. Move through the list with the arrow keys: the
    terminal and the window change as you go. Esc puts the old theme back; Enter keeps the new
    one, also after a restart.
12. **Import a Windows Terminal scheme.** In Windows Terminal, open Settings → "Open JSON file",
    copy one entry from `"schemes"` into a new file `my-theme.json`. In shellf, open the
    picker → Import… and choose it, or drag the file onto the shellf window. It appears in the
    list and previews when selected.
13. **Folder theme.** Right-click a folder → Theme and tab colour → pick a theme (for example
    Gruvbox Dark) and a tab colour. Open a session inside it: its tab uses that theme and
    shows the coloured border; other tabs keep yours.
14. **Editor.** In the picker, choose "Duplicate and edit". Drag in the colour field and type a
    hex code: the terminal follows. Make the text colour close to the background: a plain
    warning says it is hard to read. Save, then delete your copy.
15. **Window theme.** Settings → Appearance → set a window theme different from the terminal
    theme, then back to "Follow the terminal theme". Try a light theme (Solarized Light or
    Catppuccin Latte): every screen, including the lock screen after a restart, is readable.

## Other new options

16. **Save a quick connect.** Type `user@host` in the quick connect box, press Enter, then use
    **Save as session…**: the form opens filled in; add the country and Save.
17. **Command on login.** Edit a session → Advanced → On login → command `uptime`. Open it: the
    output shows and the tab says the command finished (exit status 0). Tick "Stay open" and
    open it again: a shell follows the command.
18. **Auto-reconnect.** Edit a session → Advanced → Keys → Auto-reconnect. Connect, then turn
    Wi-Fi off: the tab shows "Reconnecting in N s… (Esc stops)". Turn Wi-Fi on: it reconnects.
19. **Lock.** Press Ctrl+Shift+L: only the unlock screen shows, no session names. After
    unlocking, the sidebar is back.

If something fails, tell me the test number and what you saw.
