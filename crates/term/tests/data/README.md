# Replay traces

Byte-for-byte terminal output of four programs at start-up, used by `tests/replay.rs` for the
M1 acceptance criterion "vim, htop, tmux and mc render correctly". They are recorded program
output (what the program wrote to its terminal), not program files.

| File | Program | Bytes |
| --- | --- | --- |
| `vim.bin` | VIM 9.1, `vim -u NONE -N sample.txt` (a three-line file with `日本語`) | 3,134 |
| `htop.bin` | htop 3.3.0, `htop -u nobody` (meters and headers, no process rows) | 1,492 |
| `tmux.bin` | tmux 3.4, `tmux -L shellfrec -f tmux.conf new-session "echo hello from tmux; sleep 30"` | 859 |
| `mc.bin` | GNU Midnight Commander 4.8.30, `mc -u` in a directory with `docs/`, `src/`, `notes.txt`, `sample.txt` | 4,813 |

## How they were recorded

On Linux (util-linux `script` 2.39.3), 27 Nov 2026, one program at a time:

```sh
unshare -mu sh -c '
  hostname replay                      # no real host name in the output
  mount --bind "$SAMPLE_DIR" /srv      # no real paths in the output
  cd /srv && (sleep 5) | env -i HOME="$CLEAN_HOME" PATH=/usr/bin:/bin \
      TERM=xterm-256color LANG=C.UTF-8 \
    script -q -E never \
      -c "stty rows 30 cols 100; timeout --foreground -s KILL 3 <program>" raw.typescript'
```

- The size is 100 columns by 30 rows, `TERM=xterm-256color`.
- `timeout -s KILL` stops the program without letting it restore the screen, so each trace
  ends on the running program's screen, still on the alternate screen.
- `script`'s own first line (`Script started ...`) and last line (`Script done ...`) were cut.
- The tmux config only fixes the status bar text: `set -g status-left "[replay] "` and
  `set -g status-right "shellf-test"` (no host name or clock). The tmux server restores the
  terminal itself when its client dies, so the trace was cut just before that restore
  sequence (`ESC [1;30r ESC (B ESC [m ESC [?1l ESC >`).
- The programs' questions to the terminal (cursor position, device attributes, colours) are
  in the traces; the tests check that `shellf-term` answers them.
