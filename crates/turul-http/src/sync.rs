//! The synchronisation types of this crate's concurrent protocols: the standard library's, or loom's model of them.

#[cfg(all(loom, test))]
pub(crate) use loom::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
#[cfg(not(all(loom, test)))]
pub(crate) use std::sync::{
    Arc, Mutex,
    atomic::{AtomicUsize, Ordering},
};
