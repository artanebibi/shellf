//! The one place the unlocked vault lives (threading rule 7: locking must really drop it).
//!
//! [`Slot`] holds at most one value behind a mutex, so background tasks can use it while the
//! UI thread can still drop it at any time. Every value put in gets a new generation number;
//! work started for one unlock can never touch the vault of a later unlock.
//!
//! If the UI asks to clear the slot while a background task is using the value, the clear is
//! remembered and done by that task the moment it finishes, so the UI thread never waits.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, TryLockError};

/// Identifies one value put into a [`Slot`].
pub type Generation = u64;

struct Inner<T> {
    value: Option<T>,
    generation: Generation,
}

/// Holds at most one value; see the module docs.
pub struct Slot<T> {
    inner: Mutex<Inner<T>>,
    clear_pending: AtomicBool,
}

impl<T> Default for Slot<T> {
    fn default() -> Self {
        Self::new()
    }
}

impl<T> Slot<T> {
    /// An empty slot.
    pub fn new() -> Self {
        Self {
            inner: Mutex::new(Inner {
                value: None,
                generation: 0,
            }),
            clear_pending: AtomicBool::new(false),
        }
    }

    fn guard(&self) -> MutexGuard<'_, Inner<T>> {
        // A panic while holding the lock leaves the data as it was; keep using it.
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.apply_pending(&mut guard);
        guard
    }

    fn apply_pending(&self, inner: &mut Inner<T>) {
        if self.clear_pending.swap(false, Ordering::AcqRel) {
            inner.value = None;
        }
    }

    /// Stores `value`, dropping any older one, and returns its generation. May wait for a
    /// background task that is using the old value, so call it from a background task.
    pub fn put(&self, value: T) -> Generation {
        let mut inner = self.guard();
        inner.generation += 1;
        inner.value = Some(value);
        inner.generation
    }

    /// Drops the value now, or as soon as the task using it finishes. Never blocks.
    pub fn clear(&self) {
        match self.inner.try_lock() {
            Ok(mut inner) => {
                inner.value = None;
                self.clear_pending.store(false, Ordering::Release);
            }
            Err(TryLockError::Poisoned(poisoned)) => {
                poisoned.into_inner().value = None;
            }
            Err(TryLockError::WouldBlock) => {
                self.clear_pending.store(true, Ordering::Release);
                // The holder may have released the lock in between; try once more.
                if let Ok(mut inner) = self.inner.try_lock() {
                    self.apply_pending(&mut inner);
                }
            }
        }
    }

    /// Drops the value only if it is still generation `generation`. May wait, like `put`.
    pub fn clear_if(&self, generation: Generation) {
        let mut inner = self.guard();
        if inner.generation == generation {
            inner.value = None;
        }
    }

    /// Runs `f` on the value of generation `generation`. `None` if the slot is empty, holds
    /// a newer value, or was cleared while `f` ran (then the value is dropped right after).
    /// Holds the lock while `f` runs, so call it from a background task.
    pub fn with<R>(&self, generation: Generation, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut inner = self.guard();
        if inner.generation != generation {
            return None;
        }
        let result = f(inner.value.as_mut()?);
        if self.clear_pending.load(Ordering::Acquire) {
            self.apply_pending(&mut inner);
            return None;
        }
        Some(result)
    }

    /// True if a value of generation `generation` is stored. Never blocks; a slot that is
    /// busy counts as filled.
    pub fn holds(&self, generation: Generation) -> bool {
        match self.inner.try_lock() {
            Ok(inner) => inner.generation == generation && inner.value.is_some(),
            Err(_) => !self.clear_pending.load(Ordering::Acquire),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::mpsc;

    use super::*;

    /// Counts drops, to prove values really go away.
    struct Tracked(Arc<std::sync::atomic::AtomicUsize>);
    impl Drop for Tracked {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    #[test]
    fn put_with_clear() {
        let slot = Slot::new();
        let g = slot.put(5);
        assert_eq!(slot.with(g, |v| *v * 2), Some(10));
        assert!(slot.holds(g));
        slot.clear();
        assert!(!slot.holds(g));
        assert_eq!(slot.with(g, |v| *v), None);
    }

    #[test]
    fn generations_protect_newer_values() {
        let slot = Slot::new();
        let old = slot.put(1);
        let new = slot.put(2);
        assert_ne!(old, new);
        assert_eq!(slot.with(old, |v| *v), None);
        slot.clear_if(old);
        assert_eq!(slot.with(new, |v| *v), Some(2));
        slot.clear_if(new);
        assert_eq!(slot.with(new, |v| *v), None);
    }

    #[test]
    fn clear_while_busy_drops_after_the_task() {
        let drops = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let slot = Arc::new(Slot::new());
        let g = slot.put(Tracked(drops.clone()));
        let (started_tx, started_rx) = mpsc::channel();
        let (go_tx, go_rx) = mpsc::channel::<()>();
        let worker = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                slot.with(g, |_| {
                    started_tx.send(()).ok();
                    go_rx.recv().ok();
                    42
                })
            })
        };
        started_rx.recv().expect("worker started");
        slot.clear(); // must not block
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        go_tx.send(()).expect("release worker");
        let result = worker.join().expect("worker");
        assert_eq!(result, None, "a cleared slot reports no result");
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert!(!slot.holds(g));
    }

    #[test]
    fn pending_clear_does_not_hit_a_later_value() {
        let slot = Slot::new();
        let _ = slot.put(1);
        // Simulate a clear that happened while busy and was applied by nobody yet.
        slot.clear_pending.store(true, Ordering::SeqCst);
        let g = slot.put(2);
        assert_eq!(slot.with(g, |v| *v), Some(2));
    }
}
