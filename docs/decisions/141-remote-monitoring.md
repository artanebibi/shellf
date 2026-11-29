# 141: Remote monitoring bar

- **Context:** decision 064 asks for a monitoring bar under every terminal (`docs/design/m6-monitoring.png`) without extra connections.
- **Decision:** one `exec` channel per connection on the session's own SSH connection (`SessionHandle::open_exec`) runs a one-line POSIX `sh` loop printing `/proc/stat`, `meminfo`, `net/dev`, `uptime`, `who` and `df -P` every 2 s between `@section` markers; `logic::monitor` parses it (fixture tests, 256 KiB buffer bound) and computes CPU % and Mb/s from consecutive reports. Non-Linux servers print `@nolinux` and the bar shows one sentence. It starts when a connected pane is drawn, stops when switched off (browser button or Settings → Sessions, setting `remote_monitoring`, on by default), on reconnect and on lock.
- **Why:** no new network traffic, no agent to install; the figures are machine data, so they live only in the tab's memory, are never logged and are dropped on lock.
