# TLS and clients

## TLS

For TLS on Linux and macOS, turn on the `tls` feature and wrap the sockets. You supply the [`rustls`](https://docs.rs/rustls) configuration, and with it the certificates and the crypto provider (`aws-lc-rs` is `rustls`'s default):

```rust
use turul_http::tls::{TlsConnector, TlsListener};

let listener = TlsListener::new(TcpListener::bind(address).await?, server_config)?;
let server = Server::builder().listener(listener).handler(hello).build()?;

let connector = TlsConnector::new(Net::current()?, client_config)?; // `http` and `https`
let client = Client::builder().connector(connector).build()?;
```

A client without a TLS connector refuses an `https` address; it never sends it in the clear. If the server configuration asks clients for certificates, a handler reads the verified ones with `cx.peer_certificates()`. On WebAssembly the host does TLS.

A client that trusts what the operating system trusts is configuration, not a type of this crate. With [`rustls-platform-verifier`](https://docs.rs/rustls-platform-verifier) and `rustls`'s `aws-lc-rs` provider:

```rust
use std::sync::Arc;

use rustls_platform_verifier::BuilderVerifierExt;

let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
let client_config = rustls::ClientConfig::builder_with_provider(provider)
    .with_safe_default_protocol_versions()?
    .with_platform_verifier()?
    .with_no_client_auth();

let connector = TlsConnector::new(Net::current()?, Arc::new(client_config))?;
let client = Client::builder().connector(connector).build()?;
```

Build one client and share it, in an `Arc`: it holds the connection pool.

## Moving a client from `reqwest`

The client is HTTP and no more. What `reqwest` does beyond it is done this way:

| `reqwest` | Here |
| --- | --- |
| `timeout`, over the whole response | `SendOptions::deadline` reaches the response head; read the body under the runtime's `timeout`: `runtime.timeout(left, response.into_body().collect(limit))` |
| `read_timeout`, between chunks | the same `timeout` around each frame read |
| `connect_timeout` | `ClientConfig::connect_timeout` |
| `is_timeout`, `is_connect` | `HttpError::Timeout`, `HttpError::Connect`; a failed certificate check is a `Connect` whose source holds the `rustls::Error` |
| `redirect` | not followed: the response is returned, and following it is yours, with what to drop on another origin |
| `default_headers`, `user_agent`, `bearer_auth`, `basic_auth`, `query`, `json` | build them into the `http::Request` |
| `resolve`, `dns_resolver` | your own `Connect`, wrapped in `TlsConnector`; the host name and certificate name still come from the URI |
| `HTTP_PROXY` and `proxy` | **not supported**: a client that moves stops using a proxy |
| HTTP/2 and its keep-alive | **not built** ([ADR-004](adr/ADR-004-http2.md)) |

## What bounds each stage of a request

| Stage | Bound by | Default |
| --- | --- | --- |
| Connecting, TLS included | `ClientConfig::connect_timeout`, and `SendOptions::deadline` | none |
| Waiting for the response head | `SendOptions::deadline` | none |
| Each wait for more of the body | the runtime's `timeout` around the read | none |
| The whole exchange, body included | the runtime's `timeout`; no one setting covers it | none |
| A response stream's lifetime, on the server | nothing of its own: `request_timeout` ends when the handler returns. End it in the task that produces it | none |
| Server shutdown | the grace given to `Server::shutdown` | given by the caller |

## A destination someone else names

Where a URL comes from a peer, such as a push notification target, the client checks nothing about it: it connects to what it is given. Accepting only `https`, refusing private, loopback and link-local addresses, and deciding about redirects are the application's. Check the address that is connected to, in your own `Connect` wrapped in `TlsConnector`, since a name can resolve differently between a check and the connection.
