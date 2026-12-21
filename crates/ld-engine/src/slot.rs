//! Single-writer / many-reader publication slot.
//!
//! Readers lock only long enough to clone an `Arc`; the writer uses
//! `try_lock` and simply retries on the next tick if a reader happens to hold
//! the lock, so no reader can ever block the engine. The writer recycles the
//! previous generation when no reader still holds it, which keeps the steady
//! state free of allocations.

use std::sync::{Arc, Mutex, TryLockError};

pub struct Slot<T> {
    cur: Mutex<Arc<T>>,
}

impl<T> Slot<T> {
    pub fn new(v: T) -> Self {
        Self {
            cur: Mutex::new(Arc::new(v)),
        }
    }

    /// Cheap snapshot (Arc clone). Never observes a torn value.
    pub fn get(&self) -> Arc<T> {
        match self.cur.lock() {
            Ok(g) => Arc::clone(&g),
            Err(p) => Arc::clone(&p.into_inner()),
        }
    }

    /// Non-blocking swap. Ok(old) on success, Err(new) if a reader holds the lock.
    pub(crate) fn try_swap(&self, new: Arc<T>) -> Result<Arc<T>, Arc<T>> {
        match self.cur.try_lock() {
            Ok(mut g) => Ok(std::mem::replace(&mut *g, new)),
            Err(TryLockError::Poisoned(p)) => {
                let mut g = p.into_inner();
                Ok(std::mem::replace(&mut *g, new))
            }
            Err(TryLockError::WouldBlock) => Err(new),
        }
    }
}

/// Writer side of a `Slot`, owning a recyclable spare buffer.
pub struct Publisher<T> {
    slot: Arc<Slot<T>>,
    spare: Option<Arc<T>>,
}

impl<T: Default> Publisher<T> {
    pub fn new(slot: Arc<Slot<T>>) -> Self {
        Self { slot, spare: None }
    }

    /// Fill a buffer and publish it. `fill` must overwrite every field it
    /// cares about: the buffer may hold an older generation's data.
    /// Returns false if the publish was skipped because a reader held the lock.
    pub fn publish(&mut self, fill: impl FnOnce(&mut T)) -> bool {
        let mut buf = match self.spare.take() {
            Some(a) if Arc::strong_count(&a) == 1 && Arc::weak_count(&a) == 0 => a,
            _ => Arc::new(T::default()),
        };
        if let Some(v) = Arc::get_mut(&mut buf) {
            fill(v);
        }
        match self.slot.try_swap(buf) {
            Ok(old) => {
                self.spare = Some(old);
                true
            }
            Err(buf) => {
                self.spare = Some(buf);
                false
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn publish_and_read() {
        let slot = Arc::new(Slot::new(0u32));
        let mut p = Publisher::new(Arc::clone(&slot));
        assert!(p.publish(|v| *v = 5));
        assert_eq!(*slot.get(), 5);
        assert!(p.publish(|v| *v = 7));
        assert_eq!(*slot.get(), 7);
    }

    #[test]
    fn reader_holding_old_value_is_not_overwritten() {
        let slot = Arc::new(Slot::new(Vec::<u8>::new()));
        let mut p = Publisher::new(Arc::clone(&slot));
        p.publish(|v| {
            v.clear();
            v.push(1)
        });
        let held = slot.get();
        p.publish(|v| {
            v.clear();
            v.push(2)
        });
        p.publish(|v| {
            v.clear();
            v.push(3)
        });
        assert_eq!(*held, vec![1]);
        assert_eq!(*slot.get(), vec![3]);
    }

    #[test]
    fn writer_skips_when_reader_holds_lock() {
        let slot = Arc::new(Slot::new(0u32));
        let mut p = Publisher::new(Arc::clone(&slot));
        let guard = slot.cur.lock().unwrap();
        assert!(!p.publish(|v| *v = 9));
        drop(guard);
        assert!(p.publish(|v| *v = 9));
        assert_eq!(*slot.get(), 9);
    }
}
