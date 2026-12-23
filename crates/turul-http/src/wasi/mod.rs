//! HTTP over `wasi:http` on a WASI preview 2 host: [`serve`] drives a [`Handler`](crate::Handler) for one incoming
//! request, and [`WasiClient`] sends requests. The host owns the sockets and the protocol.
//!
//! Both work only under a runtime that drives `wstd`'s reactor, inside its `block_on`.

mod body;
mod client;
mod server;

pub use client::WasiClient;
pub use server::{ServeConfig, serve};
pub use wasip2;

use std::future::{Future, poll_fn};
use std::pin::pin;
use std::task::Poll;

use http::HeaderMap;
use wasip2::http::types::Fields;

/// `future`'s output, or `None` once `stop` completes first.
async fn unless<F: Future>(stop: impl Future, future: F) -> Option<F::Output> {
    let (mut stop, mut future) = (pin!(stop), pin!(future));
    poll_fn(|cx| {
        if let Poll::Ready(output) = future.as_mut().poll(cx) {
            return Poll::Ready(Some(output));
        }
        stop.as_mut().poll(cx).map(|_| None)
    })
    .await
}

/// `headers` as the host takes them, without those that belong to a connection, which the host owns.
fn to_fields(headers: &HeaderMap) -> Option<Fields> {
    let entries: Vec<(String, Vec<u8>)> = headers
        .iter()
        .filter(|(name, _)| {
            !matches!(
                name.as_str(),
                "connection" | "host" | "keep-alive" | "transfer-encoding" | "upgrade" | "te"
            )
        })
        .map(|(name, value)| (name.as_str().to_owned(), value.as_bytes().to_vec()))
        .collect();
    Fields::from_list(&entries).ok()
}

/// The host's headers. A name or value this crate cannot hold makes them unusable.
fn from_fields(fields: &Fields) -> Option<HeaderMap> {
    let mut headers = HeaderMap::new();
    for (name, value) in fields.entries() {
        headers.append(
            http::HeaderName::from_bytes(name.as_bytes()).ok()?,
            http::HeaderValue::from_bytes(&value).ok()?,
        );
    }
    Some(headers)
}
