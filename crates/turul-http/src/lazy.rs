//! A value made when first asked for, by whoever asks, and marked over once. What is made or asked for after that is
//! known to be over, so that its user can end it.

use std::sync::PoisonError;

use crate::sync::{Arc, Mutex};

pub(crate) struct Lazy<T> {
    state: Mutex<State<T>>,
}

struct State<T> {
    made: Option<Arc<T>>,
    over: bool,
}

impl<T> Lazy<T> {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(State {
                made: None,
                over: false,
            }),
        }
    }

    /// The value, made now if it has not been, and whether it is over.
    pub(crate) fn get(&self, make: impl FnOnce() -> T) -> (Arc<T>, bool) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        let over = state.over;
        let value = state.made.get_or_insert_with(|| Arc::new(make()));
        (Arc::clone(value), over)
    }

    /// Marks it over and returns the value, if one has been made.
    pub(crate) fn end(&self) -> Option<Arc<T>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.over = true;
        state.made.as_ref().map(Arc::clone)
    }
}

#[cfg(all(loom, test))]
mod model {
    use super::*;
    use crate::sync::{AtomicUsize, Ordering};
    use loom::thread;

    /// One thread asks for the value while another ends it: a value that was made is ended by one of them, however
    /// the two fall.
    #[test]
    fn model_a_value_made_around_the_end_is_ended() {
        loom::model(|| {
            let lazy = Arc::new(Lazy::<AtomicUsize>::new());
            let asking = Arc::clone(&lazy);
            let asked = thread::spawn(move || {
                let (value, over) = asking.get(|| AtomicUsize::new(0));
                if over {
                    value.fetch_add(1, Ordering::SeqCst);
                }
                value
            });
            if let Some(value) = lazy.end() {
                value.fetch_add(1, Ordering::SeqCst);
            }
            let value = asked.join().unwrap();
            assert_eq!(value.load(Ordering::SeqCst), 1);
        });
    }
}
