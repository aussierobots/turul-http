//! Idle values kept by key, with a limit for each key. A value the pool does not keep is dropped, which is what closes
//! a connection.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::PoisonError;

use crate::sync::Mutex;

pub(crate) struct Pool<K, T> {
    idle: Mutex<Idle<K, T>>,
}

struct Idle<K, T> {
    values: HashMap<K, Vec<T>>,
    /// Returns left before every key is swept again.
    until_sweep: usize,
}

impl<K: Eq + Hash, T> Pool<K, T> {
    pub(crate) fn new() -> Self {
        Self {
            idle: Mutex::new(Idle {
                values: HashMap::new(),
                until_sweep: 0,
            }),
        }
    }

    /// Values held now, across keys.
    pub(crate) fn len(&self) -> usize {
        self.locked().values.values().map(Vec::len).sum()
    }

    /// The value put last under `key`, which is then the caller's alone.
    pub(crate) fn take(&self, key: &K) -> Option<T> {
        self.locked().values.get_mut(key)?.pop()
    }

    /// The value, of any key, that `age` puts first, which is then the caller's alone.
    pub(crate) fn take_oldest<A: Ord>(&self, age: impl Fn(&T) -> A) -> Option<T> {
        let mut idle = self.locked();
        let (_, at, values) = idle
            .values
            .values_mut()
            .filter_map(|values| {
                let (at, value) = values
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, value)| age(value))?;
                Some((age(value), at, values))
            })
            .min_by(|a, b| a.0.cmp(&b.0))?;
        Some(values.remove(at))
    }

    /// Keeps `value` under `key` unless the key already has `limit`, after dropping what `keep` refuses of that key.
    /// The other keys are swept once in as many returns as the pool held values at the last sweep, and keys left empty
    /// go with them: a return costs the same however much is held, and what is refused under a key not used again is
    /// dropped within that many returns.
    pub(crate) fn put(&self, key: K, value: T, limit: usize, keep: impl Fn(&T) -> bool) {
        let mut idle = self.locked();
        let sweep = idle.until_sweep == 0;
        if sweep {
            idle.values.retain(|_, values| {
                values.retain(&keep);
                !values.is_empty()
            });
            idle.until_sweep = idle.values.values().map(Vec::len).sum();
        } else {
            idle.until_sweep -= 1;
        }
        let values = idle.values.entry(key).or_default();
        if !sweep {
            values.retain(&keep);
        }
        if values.len() < limit {
            values.push(value);
        }
    }

    fn locked(&self) -> impl std::ops::DerefMut<Target = Idle<K, T>> + '_ {
        self.idle.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

#[cfg(all(loom, test))]
mod model {
    use super::*;
    use crate::sync::{Arc, AtomicUsize, Ordering};
    use loom::thread;

    struct Held(Arc<AtomicUsize>);

    impl Drop for Held {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }

    /// Two releases and a checkout on one key with room for one: every value ends up kept, taken or dropped, once, and
    /// the key never holds more than its limit.
    #[test]
    fn model_each_value_is_kept_taken_or_dropped_once() {
        loom::model(|| {
            let pool = Arc::new(Pool::<u8, Held>::new());
            let dropped = Arc::new(AtomicUsize::new(0));
            let release = |pool: Arc<Pool<u8, Held>>, dropped: Arc<AtomicUsize>| {
                thread::spawn(move || pool.put(0, Held(dropped), 1, |_| true))
            };
            let first = release(Arc::clone(&pool), Arc::clone(&dropped));
            let second = release(Arc::clone(&pool), Arc::clone(&dropped));
            let taken = pool.take(&0);
            first.join().unwrap();
            second.join().unwrap();
            let kept = pool.len();
            assert!(kept <= 1);
            assert_eq!(
                kept + usize::from(taken.is_some()) + dropped.load(Ordering::SeqCst),
                2
            );
        });
    }
}

#[cfg(all(test, not(loom)))]
mod tests {
    use super::*;
    use std::cell::Cell;

    /// What `keep` is asked over 1,000 returns to one key of a pool holding one value under each of 100 others.
    #[test]
    fn a_return_does_not_look_at_every_value_held() {
        let pool = Pool::<u32, u32>::new();
        for key in 0..100 {
            pool.put(key, key, 8, |_| true);
        }
        let asked = Cell::new(0usize);
        for _ in 0..1_000 {
            pool.take(&0);
            pool.put(0, 0, 8, |_| {
                asked.set(asked.get() + 1);
                true
            });
        }
        assert!(asked.get() <= 3_000, "{} values looked at", asked.get());
    }

    /// Values refused under keys no longer used are dropped within as many returns as the pool holds values.
    #[test]
    fn refused_values_of_unused_keys_go_within_a_bounded_number_of_returns() {
        let pool = Pool::<u32, u32>::new();
        for key in 0..100 {
            pool.put(key, key, 8, |_| true);
        }
        // Every value under another key is refused from now on.
        for _ in 0..=101 {
            pool.take(&1_000);
            pool.put(1_000, 1_000, 8, |value| *value == 1_000);
        }
        assert_eq!(pool.len(), 1);
    }
}
