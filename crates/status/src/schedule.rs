//! When each machine is checked next (spec F14: an interval per machine, "with a little
//! random spread so checks don't all fire at once"). Pure logic; the checker drives it.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use shellf_core::SessionId;

/// The spread: each wait is the interval plus or minus up to a tenth of it.
const SPREAD_TENTHS: u64 = 1;
/// Machines added together start within this window, not all at once.
const START_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug)]
struct Entry {
    interval: Duration,
    next: Instant,
    running: bool,
}

/// The check times of every machine with checks on.
#[derive(Debug)]
pub struct Schedule {
    entries: HashMap<SessionId, Entry>,
    rng: u64,
}

impl Schedule {
    /// `seed` makes the spread repeatable in tests; any value works.
    pub fn new(seed: u64) -> Self {
        Self {
            entries: HashMap::new(),
            rng: seed | 1,
        }
    }

    /// A number in `0..n` (xorshift; the spread needs no strong randomness).
    fn random(&mut self, n: u64) -> u64 {
        self.rng ^= self.rng << 13;
        self.rng ^= self.rng >> 7;
        self.rng ^= self.rng << 17;
        if n == 0 { 0 } else { self.rng % n }
    }

    /// `interval` with the random spread applied.
    fn spread(&mut self, interval: Duration) -> Duration {
        let ms = interval.as_millis() as u64;
        let spread = ms * SPREAD_TENTHS / 10;
        Duration::from_millis(ms - spread + self.random(2 * spread + 1))
    }

    /// Replaces the set of machines. New ones are due within the next few seconds; ones
    /// that stay keep their time unless their interval changed; others are dropped.
    pub fn set(&mut self, targets: impl IntoIterator<Item = (SessionId, Duration)>, now: Instant) {
        let mut entries = HashMap::new();
        for (id, interval) in targets {
            let entry = match self.entries.remove(&id) {
                Some(mut old) if old.interval == interval => {
                    old.next = old.next.min(now + interval);
                    old
                }
                Some(old) => Entry {
                    interval,
                    next: now + self.spread(interval).min(START_WINDOW),
                    running: old.running,
                },
                None => Entry {
                    interval,
                    next: now + Duration::from_millis(self.random(START_WINDOW.as_millis() as u64)),
                    running: false,
                },
            };
            entries.insert(id, entry);
        }
        self.entries = entries;
    }

    /// Takes up to `limit` machines whose time has come, earliest first, and marks them
    /// running. A running machine is not handed out again until [`Schedule::finished`].
    pub fn take_due(&mut self, now: Instant, limit: usize) -> Vec<SessionId> {
        let mut due: Vec<(Instant, SessionId)> = self
            .entries
            .iter()
            .filter(|(_, e)| !e.running && e.next <= now)
            .map(|(id, e)| (e.next, *id))
            .collect();
        due.sort();
        due.truncate(limit);
        for (_, id) in &due {
            if let Some(entry) = self.entries.get_mut(id) {
                entry.running = true;
            }
        }
        due.into_iter().map(|(_, id)| id).collect()
    }

    /// A check finished: the next one is one interval (with spread) from now.
    pub fn finished(&mut self, id: SessionId, now: Instant) {
        let Some(interval) = self.entries.get(&id).map(|e| e.interval) else {
            return;
        };
        let wait = self.spread(interval);
        if let Some(entry) = self.entries.get_mut(&id) {
            entry.running = false;
            entry.next = now + wait;
        }
    }

    /// "Check now": due at once (unless a check is already running). Returns whether the
    /// machine has checks on.
    pub fn check_now(&mut self, id: SessionId, now: Instant) -> bool {
        match self.entries.get_mut(&id) {
            Some(entry) => {
                entry.next = now;
                true
            }
            None => false,
        }
    }

    /// When the earliest waiting machine is due.
    pub fn next_due(&self) -> Option<Instant> {
        self.entries
            .values()
            .filter(|e| !e.running)
            .map(|e| e.next)
            .min()
    }

    /// Whether `id` has checks on.
    pub fn contains(&self, id: SessionId) -> bool {
        self.entries.contains_key(&id)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Drops every machine (on lock).
    pub fn clear(&mut self) {
        self.entries.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const MIN: Duration = Duration::from_secs(60);

    fn ids(n: usize) -> Vec<SessionId> {
        (0..n).map(|_| SessionId::new()).collect()
    }

    #[test]
    fn new_machines_start_spread_over_the_start_window() {
        let now = Instant::now();
        let mut s = Schedule::new(7);
        let ids = ids(500);
        s.set(ids.iter().map(|id| (*id, MIN)), now);
        assert!(s.take_due(now + START_WINDOW, usize::MAX).len() == 500);
        let mut s = Schedule::new(7);
        s.set(ids.iter().map(|id| (*id, MIN)), now);
        let early = s.take_due(now + Duration::from_secs(1), usize::MAX).len();
        assert!(early > 20 && early < 250, "{early}");
    }

    #[test]
    fn limit_and_running_are_respected() {
        let now = Instant::now();
        let mut s = Schedule::new(1);
        s.set(ids(100).into_iter().map(|id| (id, MIN)), now);
        let later = now + START_WINDOW;
        assert_eq!(s.take_due(later, 32).len(), 32);
        assert_eq!(s.take_due(later, 32).len(), 32);
        assert_eq!(s.take_due(later, 100).len(), 36);
        assert!(s.take_due(later, 100).is_empty());
        assert_eq!(s.next_due(), None);
    }

    #[test]
    fn finished_waits_one_interval_with_spread() {
        let now = Instant::now();
        let mut s = Schedule::new(3);
        let id = SessionId::new();
        s.set([(id, MIN)], now);
        let start = now + START_WINDOW;
        assert_eq!(s.take_due(start, 1), vec![id]);
        s.finished(id, start);
        let next = s.next_due().expect("scheduled");
        assert!(next >= start + Duration::from_secs(54) && next <= start + Duration::from_secs(66));
        assert!(s.take_due(start + Duration::from_secs(53), 1).is_empty());
        assert_eq!(s.take_due(start + Duration::from_secs(66), 1), vec![id]);
    }

    #[test]
    fn check_now_and_set_keep_or_drop() {
        let now = Instant::now();
        let mut s = Schedule::new(5);
        let [a, b] = [SessionId::new(), SessionId::new()];
        s.set([(a, MIN), (b, MIN)], now);
        let start = now + START_WINDOW;
        s.take_due(start, 2);
        s.finished(a, start);
        s.finished(b, start);
        assert!(s.check_now(a, start));
        assert_eq!(s.take_due(start, 2), vec![a]);
        s.set([(b, MIN)], start);
        assert!(!s.contains(a));
        assert!(!s.check_now(a, start));
        assert_eq!(s.len(), 1);
        s.clear();
        assert!(s.is_empty());
    }
}
