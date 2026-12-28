//! The synchronisation types of this crate's concurrent protocols: the standard library's, or loom's model of them.

#[cfg(all(loom, test))]
pub(crate) use loom::sync::{Arc, Mutex, MutexGuard};
#[cfg(not(all(loom, test)))]
pub(crate) use std::sync::{Arc, Mutex};
// Held across statements only by the server's unread bodies.
#[cfg(all(any(feature = "hyper", loom), not(all(loom, test))))]
pub(crate) use std::sync::MutexGuard;

// Counted only by the server's connections.
#[cfg(all(loom, test))]
pub(crate) use loom::sync::atomic::{AtomicUsize, Ordering};
#[cfg(all(feature = "hyper", not(all(loom, test))))]
pub(crate) use std::sync::atomic::{AtomicUsize, Ordering};
