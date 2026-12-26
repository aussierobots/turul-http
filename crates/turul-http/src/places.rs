//! Places under a limit: taken at once or not at all, owned by what holds them, and given back when dropped.

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::PoisonError;

use crate::sync::{Arc, AtomicUsize, Mutex, Ordering};

/// At most `limit` places.
pub(crate) struct Places {
    taken: AtomicUsize,
    limit: usize,
}

pub(crate) struct Place(Arc<Places>);

impl Places {
    pub(crate) fn new(limit: usize) -> Arc<Self> {
        Arc::new(Self {
            taken: AtomicUsize::new(0),
            limit,
        })
    }

    pub(crate) fn take(places: &Arc<Self>) -> Option<Place> {
        let mut taken = places.taken.load(Ordering::SeqCst);
        while taken < places.limit {
            match places.taken.compare_exchange(
                taken,
                taken + 1,
                Ordering::SeqCst,
                Ordering::SeqCst,
            ) {
                Ok(_) => return Some(Place(Arc::clone(places))),
                Err(now) => taken = now,
            }
        }
        None
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        self.0.taken.fetch_sub(1, Ordering::SeqCst);
    }
}

/// The place one request may hold, until the request is over.
pub(crate) struct Held(Mutex<Slot>);

enum Slot {
    Free,
    /// Held for what dropping it does.
    Taken(#[expect(dead_code)] Place),
    Over,
}

impl Held {
    pub(crate) fn new() -> Self {
        Self(Mutex::new(Slot::Free))
    }

    /// Whether the request holds a place, taking one if it holds none. A request that is over takes nothing.
    pub(crate) fn take(&self, places: &Arc<Places>) -> bool {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        match *slot {
            Slot::Taken(_) => true,
            Slot::Over => false,
            Slot::Free => match Places::take(places) {
                Some(place) => {
                    *slot = Slot::Taken(place);
                    true
                }
                None => false,
            },
        }
    }

    /// Gives back the place of a request that turned out to need none.
    pub(crate) fn give_back(&self) {
        let mut slot = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if matches!(*slot, Slot::Taken(_)) {
            *slot = Slot::Free;
        }
    }

    pub(crate) fn end(&self) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = Slot::Over;
    }
}

/// Places counted in all and for each key, either of which may be without limit.
pub(crate) struct Keyed<K> {
    total: Option<usize>,
    each: Option<usize>,
    taken: Mutex<Taken<K>>,
}

struct Taken<K> {
    total: usize,
    /// Only keys that hold a place.
    by_key: HashMap<K, usize>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Full {
    Key,
    Total,
}

pub(crate) struct KeyedPlace<K: Eq + Hash + Clone> {
    of: Arc<Keyed<K>>,
    key: K,
}

impl<K: Eq + Hash + Clone> Keyed<K> {
    pub(crate) fn new(total: Option<usize>, each: Option<usize>) -> Arc<Self> {
        Arc::new(Self {
            total,
            each,
            taken: Mutex::new(Taken {
                total: 0,
                by_key: HashMap::new(),
            }),
        })
    }

    /// The key's own limit is looked at first.
    pub(crate) fn take(keyed: &Arc<Self>, key: &K) -> Result<KeyedPlace<K>, Full> {
        let mut taken = keyed.locked();
        let of_key = taken.by_key.get(key).copied().unwrap_or(0);
        if keyed.each.is_some_and(|limit| of_key >= limit) {
            return Err(Full::Key);
        }
        if keyed.total.is_some_and(|limit| taken.total >= limit) {
            return Err(Full::Total);
        }
        taken.total += 1;
        taken.by_key.insert(key.clone(), of_key + 1);
        Ok(KeyedPlace {
            of: Arc::clone(keyed),
            key: key.clone(),
        })
    }

    fn locked(&self) -> impl std::ops::DerefMut<Target = Taken<K>> + '_ {
        self.taken.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl<K: Eq + Hash> Taken<K> {
    fn leave(&mut self, key: &K) {
        if let Some(count) = self.by_key.get_mut(key) {
            *count -= 1;
            if *count == 0 {
                self.by_key.remove(key);
            }
        }
    }
}

impl<K: Eq + Hash + Clone> KeyedPlace<K> {
    /// The same place for another key, with the total never let go of in between. `None`, and the place given up,
    /// where that key is at its limit.
    pub(crate) fn hand_to(mut self, key: &K) -> Option<Self> {
        let of = Arc::clone(&self.of);
        let mut taken = of.locked();
        let of_key = taken.by_key.get(key).copied().unwrap_or(0);
        if of.each.is_some_and(|limit| of_key >= limit) {
            drop(taken);
            return None;
        }
        taken.leave(&self.key);
        let of_key = taken.by_key.get(key).copied().unwrap_or(0);
        taken.by_key.insert(key.clone(), of_key + 1);
        drop(taken);
        self.key = key.clone();
        Some(self)
    }
}

impl<K: Eq + Hash + Clone> Drop for KeyedPlace<K> {
    fn drop(&mut self) {
        let mut taken = self.of.locked();
        taken.total -= 1;
        taken.leave(&self.key);
    }
}

#[cfg(test)]
#[cfg(not(loom))]
mod tests {
    use super::*;

    #[test]
    fn a_keyed_place_counts_for_its_key_and_the_total_and_can_change_key() {
        let keyed = Keyed::new(Some(2), Some(1));
        let Ok(first) = Keyed::take(&keyed, &'a') else {
            panic!("a place")
        };
        assert_eq!(Keyed::take(&keyed, &'a').err(), Some(Full::Key));
        let Ok(_second) = Keyed::take(&keyed, &'b') else {
            panic!("a place")
        };
        assert_eq!(Keyed::take(&keyed, &'c').err(), Some(Full::Total));
        let moved = first.hand_to(&'c').expect("c has room");
        assert_eq!(Keyed::take(&keyed, &'a').err(), Some(Full::Total));
        drop(moved);
        assert!(Keyed::take(&keyed, &'a').is_ok());
    }
}

#[cfg(all(loom, test))]
mod model {
    use super::*;
    use loom::thread;

    /// A reservation racing the request's end leaves no place taken, however the two fall.
    #[test]
    fn model_a_request_that_is_over_holds_no_place() {
        loom::model(|| {
            let places = Places::new(1);
            let held = Arc::new(Held::new());
            let (asking, of) = (Arc::clone(&held), Arc::clone(&places));
            let asked = thread::spawn(move || asking.take(&of));
            held.end();
            asked.join().unwrap();
            assert!(!held.take(&places));
            assert!(Places::take(&places).is_some());
        });
    }

    #[test]
    fn model_two_takers_of_the_last_place_get_it_once() {
        loom::model(|| {
            let places = Places::new(1);
            let other = Arc::clone(&places);
            let taking = thread::spawn(move || Places::take(&other));
            let mine = Places::take(&places);
            let theirs = taking.join().unwrap();
            assert_eq!(
                usize::from(mine.is_some()) + usize::from(theirs.is_some()),
                1
            );
        });
    }
}
