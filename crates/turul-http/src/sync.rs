//! The synchronisation types of this crate's concurrent protocols: the standard library's, or loom's model of them.

#[cfg(all(loom, test))]
pub(crate) use loom::sync::{Arc, Mutex};
#[cfg(not(all(loom, test)))]
pub(crate) use std::sync::{Arc, Mutex};

// Counted only by the server's connections.
#[cfg(all(loom, test))]
pub(crate) use loom::sync::atomic::{AtomicUsize, Ordering};
#[cfg(all(feature = "hyper", not(all(loom, test))))]
pub(crate) use std::sync::atomic::{AtomicUsize, Ordering};
