//! Idle values kept by key, with a limit for each key. A value the pool does not keep is dropped, which is what closes
//! a connection.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::PoisonError;

use crate::sync::Mutex;

pub(crate) struct Pool<K, T> {
    idle: Mutex<HashMap<K, Vec<T>>>,
}

impl<K: Eq + Hash, T> Pool<K, T> {
    pub(crate) fn new() -> Self {
        Self {
            idle: Mutex::new(HashMap::new()),
        }
    }

    /// Values held now, across keys.
    pub(crate) fn len(&self) -> usize {
        self.locked().values().map(Vec::len).sum()
    }

    /// The value put last under `key`, which is then the caller's alone.
    pub(crate) fn take(&self, key: &K) -> Option<T> {
        self.locked().get_mut(key)?.pop()
    }

    /// The value, of any key, that `age` puts first, which is then the caller's alone.
    pub(crate) fn take_oldest<A: Ord>(&self, age: impl Fn(&T) -> A) -> Option<T> {
        let mut idle = self.locked();
        let (_, at, values) = idle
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

    /// Keeps `value` under `key` unless the key already has `limit`. First every value of every key that `keep` refuses
    /// is dropped, and every key left empty, so that keys not used again hold neither values nor memory.
    pub(crate) fn put(&self, key: K, value: T, limit: usize, keep: impl Fn(&T) -> bool) {
        let mut idle = self.locked();
        idle.retain(|_, values| {
            values.retain(&keep);
            !values.is_empty()
        });
        let values = idle.entry(key).or_default();
        if values.len() < limit {
            values.push(value);
        }
    }

    fn locked(&self) -> impl std::ops::DerefMut<Target = HashMap<K, Vec<T>>> + '_ {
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
