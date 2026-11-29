//! Remote monitoring (decision 141): the shell loop that runs on the server, the parser for
//! its output and the figures the monitoring bar shows.
//!
//! The server runs [`SCRIPT`] in one `exec` channel per connection. Every few seconds it
//! prints one report: sections that start with `@name` lines and end with `@end`. [`Feed`]
//! cuts the byte stream into reports, [`parse`] turns one into a [`Sample`], and
//! [`Monitor`] compares two samples to get rates (CPU %, network speed).
//!
//! Everything here is machine data: it lives in memory only, is never logged and goes with
//! the session (which the lock drops).

use std::collections::VecDeque;
use std::fmt;

/// The POSIX `sh` loop the server runs. Linux only: elsewhere it prints `@nolinux` once.
pub const SCRIPT: &str = "if [ ! -r /proc/stat ] || [ ! -r /proc/meminfo ]; then \
echo @nolinux; exit 0; fi; \
while :; do \
echo @host; (hostname || cat /proc/sys/kernel/hostname) 2>/dev/null; \
echo @stat; head -n 1 /proc/stat; \
echo @mem; grep -E '^(MemTotal|MemAvailable):' /proc/meminfo; \
echo @net; cat /proc/net/dev; \
echo @uptime; cat /proc/uptime; \
echo @who; who 2>/dev/null; \
echo @df; df -P 2>/dev/null; \
echo @end; \
sleep 2; done";

/// The longest report [`Feed`] keeps; a server that prints more is cut off (memory bound).
const MAX_REPORT: usize = 256 * 1024;

/// How many CPU readings the bar's graph shows.
pub const HISTORY: usize = 40;

/// How many mounts the bar shows at most.
const MAX_DISKS: usize = 4;

/// One report from the server, raw counters.
#[derive(Clone, Default, PartialEq)]
pub struct Sample {
    pub host: String,
    /// Total and idle CPU time (jiffies) since boot.
    pub cpu_total: u64,
    pub cpu_idle: u64,
    /// Memory in KiB.
    pub mem_total: u64,
    pub mem_available: u64,
    /// Bytes received and sent by every interface except loopback since boot.
    pub net_rx: u64,
    pub net_tx: u64,
    pub uptime_secs: u64,
    /// Logged-in users and how many sessions each has, in first-seen order.
    pub users: Vec<(String, u32)>,
    /// Mount points and their use in percent.
    pub disks: Vec<(String, u8)>,
}

impl fmt::Debug for Sample {
    // Machine data: never printed (hard rule 7 in spirit, project logging rule).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Sample(..)")
    }
}

/// What the server's output turned into.
#[derive(Debug, PartialEq)]
pub enum Report {
    Sample(Sample),
    /// The server is not Linux (no `/proc`): the bar shows one plain sentence.
    NotLinux,
}

/// Cuts the output stream into reports.
#[derive(Default)]
pub struct Feed {
    buffer: Vec<u8>,
}

impl Feed {
    /// Adds bytes from the channel; returns every complete report in them.
    pub fn push(&mut self, bytes: &[u8]) -> Vec<Report> {
        self.buffer.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let text = String::from_utf8_lossy(&self.buffer);
            if text.lines().any(|l| l.trim() == "@nolinux") {
                self.buffer.clear();
                out.push(Report::NotLinux);
                break;
            }
            let Some(end) = find_line(&self.buffer, b"@end") else {
                break;
            };
            let report = String::from_utf8_lossy(&self.buffer[..end]).into_owned();
            self.buffer.drain(..end + b"@end".len());
            out.push(Report::Sample(parse(&report)));
        }
        if self.buffer.len() > MAX_REPORT {
            self.buffer.clear();
        }
        out
    }
}

/// The byte offset of a line that is exactly `marker` (followed by a newline).
fn find_line(buffer: &[u8], marker: &[u8]) -> Option<usize> {
    let mut start = 0;
    while let Some(nl) = buffer[start..].iter().position(|&b| b == b'\n') {
        let line = &buffer[start..start + nl];
        let line = line.strip_suffix(b"\r").unwrap_or(line);
        if line == marker {
            return Some(start);
        }
        start += nl + 1;
    }
    None
}

/// Parses one report (the text before `@end`).
pub fn parse(report: &str) -> Sample {
    let mut sample = Sample::default();
    let mut section = "";
    for line in report.lines() {
        let line = line.trim_end_matches('\r');
        if let Some(name) = line.strip_prefix('@') {
            section = name;
            continue;
        }
        match section {
            "host" if sample.host.is_empty() => sample.host = line.trim().to_owned(),
            "stat" => parse_stat(line, &mut sample),
            "mem" => parse_mem(line, &mut sample),
            "net" => parse_net(line, &mut sample),
            "uptime" => {
                if let Some(secs) = line.split_whitespace().next() {
                    let secs = secs.split('.').next().unwrap_or("0");
                    sample.uptime_secs = secs.parse().unwrap_or(0);
                }
            }
            "who" => {
                if let Some(user) = line.split_whitespace().next() {
                    match sample.users.iter_mut().find(|(u, _)| u == user) {
                        Some((_, n)) => *n += 1,
                        None => sample.users.push((user.to_owned(), 1)),
                    }
                }
            }
            "df" => parse_df(line, &mut sample),
            _ => {}
        }
    }
    sample
}

fn parse_stat(line: &str, sample: &mut Sample) {
    let mut parts = line.split_whitespace();
    if parts.next() != Some("cpu") {
        return;
    }
    let values: Vec<u64> = parts.filter_map(|v| v.parse().ok()).collect();
    // user nice system idle iowait irq softirq steal (guest time is already in user).
    let total: u64 = values.iter().take(8).sum();
    let idle = values.get(3).copied().unwrap_or(0) + values.get(4).copied().unwrap_or(0);
    sample.cpu_total = total;
    sample.cpu_idle = idle;
}

fn parse_mem(line: &str, sample: &mut Sample) {
    let mut parts = line.split_whitespace();
    let (Some(key), Some(value)) = (parts.next(), parts.next()) else {
        return;
    };
    let value = value.parse().unwrap_or(0);
    match key {
        "MemTotal:" => sample.mem_total = value,
        "MemAvailable:" => sample.mem_available = value,
        _ => {}
    }
}

fn parse_net(line: &str, sample: &mut Sample) {
    let Some((name, rest)) = line.split_once(':') else {
        return;
    };
    if name.trim() == "lo" {
        return;
    }
    let values: Vec<u64> = rest
        .split_whitespace()
        .filter_map(|v| v.parse().ok())
        .collect();
    if values.len() >= 9 {
        sample.net_rx += values[0];
        sample.net_tx += values[8];
    }
}

fn parse_df(line: &str, sample: &mut Sample) {
    let parts: Vec<&str> = line.split_whitespace().collect();
    if parts.len() < 6 || parts[0] == "Filesystem" {
        return;
    }
    let (fs, percent, mount) = (parts[0], parts[4], parts[5..].join(" "));
    let Some(percent) = percent.strip_suffix('%').and_then(|p| p.parse::<u8>().ok()) else {
        return;
    };
    let pseudo = [
        "tmpfs", "devtmpfs", "udev", "overlay", "none", "shm", "efivarfs", "cgroup",
    ];
    let hidden = [
        "/dev",
        "/run",
        "/sys",
        "/proc",
        "/snap",
        "/boot/efi",
        "/var/lib/docker",
    ];
    if pseudo.contains(&fs)
        || fs.starts_with("/dev/loop")
        || hidden
            .iter()
            .any(|h| mount == *h || mount.starts_with(&format!("{h}/")))
    {
        return;
    }
    if sample.disks.len() < MAX_DISKS && !sample.disks.iter().any(|(m, _)| *m == mount) {
        sample.disks.push((mount, percent));
    }
}

/// The figures the bar shows, ready to draw.
#[derive(Clone, Default, PartialEq)]
pub struct Figures {
    pub host: String,
    /// CPU use in percent over the last interval, `None` before the second report.
    pub cpu: Option<f32>,
    /// Recent CPU readings, oldest first.
    pub cpu_history: VecDeque<f32>,
    pub mem_used_kib: u64,
    pub mem_total_kib: u64,
    /// Bytes per second, `None` before the second report.
    pub up_bps: Option<f64>,
    pub down_bps: Option<f64>,
    pub uptime_secs: u64,
    pub users: Vec<(String, u32)>,
    pub disks: Vec<(String, u8)>,
}

impl fmt::Debug for Figures {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Figures(..)")
    }
}

/// Turns consecutive samples into figures.
#[derive(Default)]
pub struct Monitor {
    last: Option<(Sample, f64)>,
    figures: Figures,
}

impl Monitor {
    /// Adds a sample taken at `now_secs` (any monotonic clock in seconds).
    pub fn add(&mut self, sample: Sample, now_secs: f64) {
        let f = &mut self.figures;
        if let Some((prev, at)) = &self.last {
            let total = sample.cpu_total.saturating_sub(prev.cpu_total);
            let idle = sample.cpu_idle.saturating_sub(prev.cpu_idle);
            if total > 0 {
                let busy = total.saturating_sub(idle) as f32 * 100. / total as f32;
                let busy = busy.clamp(0., 100.);
                f.cpu = Some(busy);
                f.cpu_history.push_back(busy);
                while f.cpu_history.len() > HISTORY {
                    f.cpu_history.pop_front();
                }
            }
            let elapsed = now_secs - at;
            if elapsed > 0.05 {
                // A counter that went down (reboot, interface gone) reads as zero.
                let rate = |new: u64, old: u64| new.saturating_sub(old) as f64 / elapsed;
                f.down_bps = Some(rate(sample.net_rx, prev.net_rx));
                f.up_bps = Some(rate(sample.net_tx, prev.net_tx));
            }
        }
        f.host.clone_from(&sample.host);
        f.mem_total_kib = sample.mem_total;
        f.mem_used_kib = sample.mem_total.saturating_sub(sample.mem_available);
        f.uptime_secs = sample.uptime_secs;
        f.users.clone_from(&sample.users);
        f.disks.clone_from(&sample.disks);
        self.last = Some((sample, now_secs));
    }

    pub fn figures(&self) -> &Figures {
        &self.figures
    }
}

/// `0.49 GB / 7.76 GB` (memory in KiB in, binary gigabytes out, as `free -h` shows).
pub fn memory(used_kib: u64, total_kib: u64) -> String {
    let gb = |kib: u64| kib as f64 / (1024. * 1024.);
    format!("{:.2} GB / {:.2} GB", gb(used_kib), gb(total_kib))
}

/// A network speed in megabits per second: `0.00 Mb/s`; `-` before the first rate.
pub fn speed(bytes_per_sec: Option<f64>) -> String {
    match bytes_per_sec {
        Some(b) => format!("{:.2} Mb/s", b * 8. / 1_000_000.),
        None => "-".to_owned(),
    }
}

/// `61 min`, `5 h 3 min`, `12 d 4 h`.
pub fn uptime(secs: u64) -> String {
    let (mins, hours, days) = (secs / 60, secs / 3600, secs / 86400);
    if days > 0 {
        format!("{days} d {} h", hours % 24)
    } else if hours > 0 {
        format!("{hours} h {} min", mins % 60)
    } else {
        format!("{mins} min")
    }
}

/// `artan (x2), root`.
pub fn users(users: &[(String, u32)]) -> String {
    if users.is_empty() {
        return "no users".to_owned();
    }
    users
        .iter()
        .map(|(u, n)| {
            if *n > 1 {
                format!("{u} (x{n})")
            } else {
                u.clone()
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REPORT: &str = "@host\nweb-1\n@stat\ncpu  100 0 50 800 50 0 0 0 0 0\n@mem\n\
MemTotal:        8131256 kB\nMemAvailable:    7617196 kB\n@net\n\
Inter-|   Receive                                                |  Transmit\n \
face |bytes    packets errs drop fifo frame compressed multicast|bytes    packets errs drop fifo colls carrier compressed\n    \
lo: 5000 10 0 0 0 0 0 0 5000 10 0 0 0 0 0 0\n  \
eth0: 1000000 900 0 0 0 0 0 0 200000 800 0 0 0 0 0 0\n\
@uptime\n3671.52 7000.10\n@who\n\
artan    pts/0        2026-11-28 09:00 (10.0.0.5)\nartan    pts/1        2026-11-28 09:05\nroot     tty1         2026-11-28 08:00\n\
@df\nFilesystem     1024-blocks    Used Available Capacity Mounted on\n\
/dev/sdc        1055762868 9000000 992000000       2% /\n\
tmpfs              4065628       0   4065628       0% /dev/shm\n\
none               4065628       4   4065628       1% /run/user\n\
/dev/loop0           65536   65536         0     100% /snap/core/1\n\
rootfs             4062332    2000   4060332       1% /init\n\
//nas/share     100 50 50 50% /mnt/my share\n";

    #[test]
    fn parses_a_report() {
        let s = parse(REPORT);
        assert_eq!(s.host, "web-1");
        assert_eq!(s.cpu_total, 1000);
        assert_eq!(s.cpu_idle, 850);
        assert_eq!(s.mem_total, 8_131_256);
        assert_eq!(s.mem_available, 7_617_196);
        assert_eq!((s.net_rx, s.net_tx), (1_000_000, 200_000));
        assert_eq!(s.uptime_secs, 3671);
        assert_eq!(s.users, vec![("artan".into(), 2), ("root".into(), 1)]);
        assert_eq!(
            s.disks,
            vec![
                ("/".into(), 2),
                ("/init".into(), 1),
                ("/mnt/my share".into(), 50)
            ]
        );
    }

    #[test]
    fn feed_splits_reports_across_chunks() {
        let mut feed = Feed::default();
        let whole = format!("{REPORT}@end\n{REPORT}@end\n@host\npart");
        let (a, b) = whole.as_bytes().split_at(37);
        assert!(feed.push(a).is_empty());
        let reports = feed.push(b);
        assert_eq!(reports.len(), 2);
        assert!(matches!(&reports[0], Report::Sample(s) if s.host == "web-1"));
        let rest = feed.push(b"\n@end\n");
        assert!(matches!(&rest[..], [Report::Sample(s)] if s.host == "part"));
    }

    #[test]
    fn feed_handles_crlf_and_not_linux() {
        let mut feed = Feed::default();
        let r = feed.push(b"@host\r\nbox\r\n@end\r\n");
        assert!(matches!(&r[..], [Report::Sample(s)] if s.host == "box"));
        assert_eq!(feed.push(b"@nolinux\n"), vec![Report::NotLinux]);
    }

    #[test]
    fn feed_memory_is_bounded() {
        let mut feed = Feed::default();
        for _ in 0..100 {
            assert!(feed.push(&[b'x'; 10_000]).is_empty());
        }
        assert!(feed.buffer.len() <= MAX_REPORT);
    }

    #[test]
    fn monitor_computes_rates() {
        let mut m = Monitor::default();
        let first = parse(REPORT);
        m.add(first.clone(), 10.);
        assert_eq!(m.figures().cpu, None);
        assert_eq!(m.figures().up_bps, None);
        let mut second = first;
        second.cpu_total += 200;
        second.cpu_idle += 150;
        second.net_rx += 250_000;
        second.net_tx += 50_000;
        m.add(second, 12.5);
        let f = m.figures();
        assert_eq!(f.cpu, Some(25.));
        assert_eq!(f.cpu_history.len(), 1);
        assert_eq!(f.down_bps, Some(100_000.));
        assert_eq!(f.up_bps, Some(20_000.));
        assert_eq!(f.mem_used_kib, 8_131_256 - 7_617_196);
    }

    #[test]
    fn monitor_survives_counter_resets_and_caps_history() {
        let mut m = Monitor::default();
        let mut s = parse(REPORT);
        m.add(s.clone(), 0.);
        for i in 1..=60 {
            s.cpu_total += 100;
            s.cpu_idle += 100;
            m.add(s.clone(), f64::from(i));
        }
        assert_eq!(m.figures().cpu_history.len(), HISTORY);
        assert_eq!(m.figures().cpu, Some(0.));
        s.net_rx = 0;
        m.add(s, 61.);
        assert_eq!(m.figures().down_bps, Some(0.));
    }

    #[test]
    fn formats_figures() {
        assert_eq!(memory(514_060, 8_131_256), "0.49 GB / 7.75 GB");
        assert_eq!(speed(None), "-");
        assert_eq!(speed(Some(125_000.)), "1.00 Mb/s");
        assert_eq!(uptime(3000), "50 min");
        assert_eq!(uptime(3671), "1 h 1 min");
        assert_eq!(uptime(5 * 3600 + 180), "5 h 3 min");
        assert_eq!(uptime(12 * 86400 + 4 * 3600), "12 d 4 h");
        assert_eq!(
            users(&[("artan".into(), 2), ("root".into(), 1)]),
            "artan (x2), root"
        );
        assert_eq!(users(&[]), "no users");
    }

    #[test]
    fn script_is_one_posix_line_without_secrets() {
        assert!(!SCRIPT.contains('\n'));
        assert!(SCRIPT.contains("/proc/stat") && SCRIPT.contains("df -P"));
        assert!(format!("{:?}", parse(REPORT)) == "Sample(..)");
    }
}
