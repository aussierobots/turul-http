//! The HTTP/1.1 server and client, on hyper's connection API and a [`Listener`](crate::Listener) or
//! [`Connector`](crate::Connector). HTTP/2 is not built.

mod bridge;
mod client;
mod race;
mod server;
mod timer;
#[cfg(all(test, not(loom)))]
mod timer_tests;

pub use client::{Client, ClientBuilder, ClientConfig};
pub use server::{Config, Server, ServerBuilder};
