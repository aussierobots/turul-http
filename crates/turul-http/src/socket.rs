//! What a connection's socket reports to the server that writes to it. It stands alone because the benchmarks compile
//! the hyper adapter, which records it, without the rest of the crate.

use std::io;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::task::Poll;

/// Whoever writes the socket and whoever reads this are one task.
#[derive(Default, Debug)]
pub(crate) struct SocketState {
    /// Set while a TLS handshake is under way.
    pub(crate) handshaking: AtomicBool,
    blocked: AtomicBool,
    taken: AtomicUsize,
}

impl SocketState {
    /// Notes how a write, a flush or a close came out.
    pub(crate) fn saw<T>(&self, outcome: &Poll<io::Result<T>>) {
        match outcome {
            Poll::Pending => self.blocked.store(true, Ordering::Relaxed),
            Poll::Ready(Ok(_)) => {
                self.blocked.store(false, Ordering::Relaxed);
                self.taken.fetch_add(1, Ordering::Relaxed);
            }
            Poll::Ready(Err(_)) => {}
        }
    }

    /// Whether the socket refused the last thing it was given.
    pub(crate) fn blocked(&self) -> bool {
        self.blocked.load(Ordering::Relaxed)
    }

    /// Changes whenever the socket takes something.
    pub(crate) fn taken(&self) -> usize {
        self.taken.load(Ordering::Relaxed)
    }
}
