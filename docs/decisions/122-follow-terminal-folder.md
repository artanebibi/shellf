# 122 "Follow terminal folder" reads OSC 7, then the window title

- **Context:** Spec F6: the file panel follows `cd` in the shell. The SSH protocol does not report the shell's folder, and changing the user's shell (injecting a prompt hook) would alter their environment.
- **Decision:** `shellf_sftp::CwdTracker` scans terminal output on the session task (never the UI thread) for OSC 7 (`ESC]7;file://host/path`, sent by fish, VTE's `vte.sh`, or a one-line zsh/bash hook), and falls back to an OSC 0/2 title of the form `user@host: folder`, which Debian's and Ubuntu's default `.bashrc` set; `~` is resolved against the SFTP home folder. Once OSC 7 is seen, titles are ignored. shellf sends nothing to the shell. The folder is kept in memory only.
- **Why:** Works out of the box on the most common servers, exact where the shell supports OSC 7, never types into the user's shell, and stores no remote paths on disk.
