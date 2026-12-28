#![forbid(unsafe_code)]

//! `turul-http`: the transport contract. [`Handler`] serves requests, [`HttpClient`] sends them, and [`Body`] carries
//! bytes with back-pressure. Sockets reach it through [`Listener`] and [`Connector`], which [`TcpConnector`] provides over turul-rt's `Connect`; the `hyper` feature adds the
//! HTTP/1.1 server and client built on them. On WebAssembly, `wasi` serves and calls over `wasi:http`, and `fetch`
//! calls from a browser.

mod body;
mod client;
mod context;
#[cfg(any(feature = "hyper", loom))]
mod drain;
mod error;
mod handler;
mod io;
#[cfg(any(feature = "hyper", loom))]
mod lazy;
mod limits;
#[cfg(any(feature = "hyper", loom))]
mod places;
#[cfg(any(feature = "hyper", loom))]
mod pool;
#[cfg(all(
    target_arch = "wasm32",
    any(
        all(feature = "wasi", target_env = "p2"),
        all(feature = "fetch", target_os = "unknown")
    )
))]
mod race;
#[cfg_attr(not(feature = "hyper"), allow(dead_code))]
mod socket;
mod sync;
#[cfg(all(feature = "tls", not(target_arch = "wasm32")))]
pub mod tls;
#[cfg(any(feature = "hyper", loom))]
mod unread;

#[cfg(feature = "conformance")]
pub mod conformance;
#[cfg(all(feature = "fetch", target_arch = "wasm32", target_os = "unknown"))]
pub mod fetch;
#[cfg(feature = "hyper")]
pub mod hyper;
#[cfg(all(feature = "wasi", target_arch = "wasm32", target_env = "p2"))]
pub mod wasi;

pub use body::{Body, BodySender};
pub use bytes::Bytes;
pub use client::{HttpClient, SendOptions};
pub use context::{RequestContext, RequestId};
pub use error::{BodyError, HttpError, StreamsFull};
pub use handler::Handler;
pub use http::{self, HeaderMap, Method, Request, Response, StatusCode, Uri};
pub use io::{Acceptor, ConnectionInfo, Connector, TcpConnector};
pub use limits::Limits;
pub use turul_rt_core::net::Listener;

/// The contract's commonly used types and traits, for `use turul_http::prelude::*;`. It names no backend and holds
/// the same items whatever features are on. The traits a socket adapter implements are not in it.
pub mod prelude {
    pub use crate::{
        Body, BodyError, BodySender, Bytes, Handler, HeaderMap, HttpClient, HttpError, Limits,
        Method, Request, RequestContext as HttpRequestContext, RequestId, Response, SendOptions,
        StatusCode, StreamsFull, TcpConnector, Uri,
    };
}
