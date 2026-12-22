//! The connections a server is serving: how many there are, and a wait for there to be none.

use event_listener::Event;

use crate::sync::{Arc, AtomicUsize, Ordering};

pub(crate) struct Connections {
    live: AtomicUsize,
    none: Event,
}

/// One connection, counted while it lives.
pub(crate) struct Connection(Arc<Connections>);

impl Connections {
    pub(crate) fn new() -> Self {
        Self {
            live: AtomicUsize::new(0),
            none: Event::new(),
        }
    }

    pub(crate) fn count(&self) -> usize {
        self.live.load(Ordering::SeqCst)
    }

    pub(crate) fn admit(connections: &Arc<Self>) -> Connection {
        connections.live.fetch_add(1, Ordering::SeqCst);
        Connection(Arc::clone(connections))
    }

    /// Completes when no connection is being served. Only as final as whatever stops connections being admitted.
    pub(crate) async fn idle(&self) {
        while self.count() != 0 {
            let none = self.none.listen();
            if self.count() == 0 {
                break;
            }
            none.await;
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if self.0.live.fetch_sub(1, Ordering::SeqCst) == 1 {
            self.0.none.notify(usize::MAX);
        }
    }
}

#[cfg(all(loom, test))]
mod model {
    use super::*;
    use loom::future::block_on;
    use loom::thread;

    /// The wait ends however the last connections close around it: a lost wake-up would leave the model blocked.
    #[test]
    fn model_the_wait_sees_the_last_connection_close() {
        loom::model(|| {
            let connections = Arc::new(Connections::new());
            let first = Connections::admit(&connections);
            let second = Connections::admit(&connections);
            let closing = thread::spawn(move || drop(first));
            let other = thread::spawn(move || drop(second));
            block_on(connections.idle());
            assert_eq!(connections.count(), 0);
            closing.join().unwrap();
            other.join().unwrap();
        });
    }
}
