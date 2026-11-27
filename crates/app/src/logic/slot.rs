//! The one place the unlocked vault lives (threading rule 7: locking must really drop it).
//!
//! [`Slot`] holds at most one value behind a mutex, so background tasks can use it while the
//! UI thread can still drop it at any time. Every value put in gets a new generation number;
//! work started for one unlock can never touch the vault of a later unlock.
//!
//! If the UI asks to clear the slot while a background task holds the mutex, the clear is
//! remembered and done the moment the mutex is released (by whoever releases it), so the UI
//! thread never waits and a locked app never keeps the value.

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

/// The mutex held by one caller. On drop it releases the mutex and then applies a clear
/// that arrived meanwhile, so the value never outlives a lock.
struct Held<'a, T> {
    slot: &'a Slot<T>,
    guard: Option<MutexGuard<'a, Inner<T>>>,
}

impl<T> Held<'_, T> {
    fn inner(&mut self) -> &mut Inner<T> {
        // `guard` is `Some` from construction until `drop`.
        self.guard
            .as_deref_mut()
            .unwrap_or_else(|| unreachable!("guard taken before drop"))
    }
}

impl<T> Drop for Held<'_, T> {
    fn drop(&mut self) {
        if let Some(mut guard) = self.guard.take() {
            self.slot.apply_pending(&mut guard);
        }
        // A clear may have been asked for between the check above and the release.
        self.slot.apply_pending_if_free();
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

    fn hold(&self) -> Held<'_, T> {
        // A panic while holding the lock leaves the data as it was; keep using it.
        let mut guard = self.inner.lock().unwrap_or_else(|e| e.into_inner());
        self.apply_pending(&mut guard);
        Held {
            slot: self,
            guard: Some(guard),
        }
    }

    fn apply_pending(&self, inner: &mut Inner<T>) {
        if self.clear_pending.swap(false, Ordering::SeqCst) {
            inner.value = None;
        }
    }

    /// Applies a pending clear if nobody holds the mutex. If somebody does, their release
    /// applies it.
    fn apply_pending_if_free(&self) {
        if !self.clear_pending.load(Ordering::SeqCst) {
            return;
        }
        match self.inner.try_lock() {
            Ok(mut inner) => self.apply_pending(&mut inner),
            Err(TryLockError::Poisoned(poisoned)) => self.apply_pending(&mut poisoned.into_inner()),
            Err(TryLockError::WouldBlock) => {
                // The holder checks the flag again after it releases the mutex.
            }
        }
    }

    /// Stores `value`, dropping any older one, and returns its generation. May wait for a
    /// background task that is using the old value, so call it from a background task.
    pub fn put(&self, value: T) -> Generation {
        let mut held = self.hold();
        let inner = held.inner();
        inner.generation += 1;
        inner.value = Some(value);
        inner.generation
    }

    /// Replaces the value of generation `generation` with `value`, keeping the generation
    /// (for example the same vault with a new password). Returns `false`, dropping `value`,
    /// if that generation is no longer stored. May wait, like `put`.
    pub fn replace(&self, generation: Generation, value: T) -> bool {
        let mut held = self.hold();
        let inner = held.inner();
        if inner.generation == generation && inner.value.is_some() {
            inner.value = Some(value);
            true
        } else {
            false
        }
    }

    /// Takes the value of generation `generation` out, leaving the slot empty. `None` if the
    /// slot is empty, holds another generation, or was cleared (a pending clear is applied
    /// first). May wait, like `put`.
    pub fn take(&self, generation: Generation) -> Option<T> {
        let mut held = self.hold();
        let inner = held.inner();
        if inner.generation == generation {
            inner.value.take()
        } else {
            None
        }
    }

    /// Drops the value now, or as soon as the task using it releases it. Never blocks.
    pub fn clear(&self) {
        // Set the flag first: a holder that releases from now on will see it.
        self.clear_pending.store(true, Ordering::SeqCst);
        self.apply_pending_if_free();
    }

    /// Drops the value only if it is still generation `generation`. May wait, like `put`.
    pub fn clear_if(&self, generation: Generation) {
        let mut held = self.hold();
        let inner = held.inner();
        if inner.generation == generation {
            inner.value = None;
        }
    }

    /// Runs `f` on the value of generation `generation`. `None` if the slot is empty, holds
    /// a newer value, or was cleared while `f` ran (then the value is dropped right after).
    /// Holds the lock while `f` runs, so call it from a background task.
    pub fn with<R>(&self, generation: Generation, f: impl FnOnce(&mut T) -> R) -> Option<R> {
        let mut held = self.hold();
        let inner = held.inner();
        if inner.generation != generation {
            return None;
        }
        let result = f(inner.value.as_mut()?);
        if self.clear_pending.load(Ordering::SeqCst) {
            // `held` applies the clear when it drops.
            return None;
        }
        Some(result)
    }

    /// True if a value of generation `generation` is stored and no clear is pending. Never
    /// blocks; a busy slot with no pending clear counts as holding it.
    pub fn holds(&self, generation: Generation) -> bool {
        if self.clear_pending.load(Ordering::SeqCst) {
            return false;
        }
        match self.inner.try_lock() {
            Ok(inner) => inner.generation == generation && inner.value.is_some(),
            Err(TryLockError::Poisoned(p)) => {
                let inner = p.into_inner();
                inner.generation == generation && inner.value.is_some()
            }
            Err(TryLockError::WouldBlock) => true,
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::AtomicUsize;
    use std::sync::mpsc;

    use super::*;

    /// Counts drops, to prove values really go away.
    struct Tracked(Arc<AtomicUsize>);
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
    fn replace_keeps_the_generation() {
        let slot = Slot::new();
        let g = slot.put(1);
        assert!(slot.replace(g, 2));
        assert_eq!(slot.with(g, |v| *v), Some(2));
        assert!(!slot.replace(g + 1, 3));
        slot.clear();
        assert!(!slot.replace(g, 4), "a cleared slot is not refilled");
        assert!(!slot.holds(g));
    }

    #[test]
    fn clear_while_busy_drops_after_the_task() {
        let drops = Arc::new(AtomicUsize::new(0));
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
        assert!(!slot.holds(g), "a pending clear already counts");
        assert_eq!(drops.load(Ordering::SeqCst), 0);
        go_tx.send(()).expect("release worker");
        let result = worker.join().expect("worker");
        assert_eq!(result, None, "a cleared slot reports no result");
        assert_eq!(drops.load(Ordering::SeqCst), 1);
    }

    /// The race from the review: the holder has already checked the flag, the clear arrives,
    /// and only then is the mutex released. The value must still go.
    #[test]
    fn clear_between_check_and_release_is_not_lost() {
        let drops = Arc::new(AtomicUsize::new(0));
        let slot = Arc::new(Slot::new());
        let g = slot.put(Tracked(drops.clone()));

        // Hold the mutex the way `with` does, past its last flag check.
        let held = slot.hold();
        let (cleared_tx, cleared_rx) = mpsc::channel();
        let clearer = {
            let slot = slot.clone();
            std::thread::spawn(move || {
                slot.clear(); // try_lock fails: the mutex is held
                cleared_tx.send(()).ok();
            })
        };
        cleared_rx.recv().expect("clear ran");
        clearer.join().expect("clearer");
        assert_eq!(drops.load(Ordering::SeqCst), 0, "still held");
        drop(held); // release: the pending clear must be applied now
        assert_eq!(drops.load(Ordering::SeqCst), 1);
        assert!(!slot.holds(g));
        assert!(!slot.clear_pending.load(Ordering::SeqCst));
    }

    #[test]
    fn pending_clear_does_not_hit_a_later_value() {
        let slot = Slot::new();
        let _ = slot.put(1);
        // A clear that happened while busy and was applied by nobody yet.
        slot.clear_pending.store(true, Ordering::SeqCst);
        let g = slot.put(2);
        assert_eq!(slot.with(g, |v| *v), Some(2));
    }

    #[test]
    fn take_respects_generation_and_clears() {
        let slot = Slot::new();
        let generation = slot.put(String::from("vault"));
        assert_eq!(slot.take(generation + 1), None);
        assert_eq!(slot.take(generation).as_deref(), Some("vault"));
        assert_eq!(slot.take(generation), None, "taken values are gone");

        let generation = slot.put(String::from("vault"));
        slot.clear();
        assert_eq!(
            slot.take(generation),
            None,
            "a cleared value is never handed out"
        );
    }
}
