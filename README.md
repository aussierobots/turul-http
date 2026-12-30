# turul-http

[![CI](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml?query=branch%3Amain)
[![Clippy](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml?query=branch%3Amain)
[![Loom](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml?query=branch%3Amain)
[![Safe Rust](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml?query=branch%3Amain)
[![Coverage](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.github.com%2Frepos%2Faussierobots%2Fturul-http%2Fcommits%2Fmain%2Fstatus&query=%24.statuses%5B0%5D.description&label=coverage)](https://github.com/aussierobots/turul-http/actions/workflows/coverage.yml?query=branch%3Amain)
[![MSRV](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.rust-version&label=MSRV)](Cargo.toml)
[![Licence](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.license&label=licence)](#license)
[![Development status: pre-release](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.version&label=pre--release)](#status)

An HTTP/1.1 server and client, streaming bodies and server-sent events for Rust, on [turul-rt](https://github.com/aussierobots/turul-rt). A native program runs on Turul Native or on Tokio; on WebAssembly, the same handlers run over `wasi:http`, and a browser page calls with `fetch`.

> **Pre-release.** Version 0.0.1, not on crates.io, and the API will change.

## Quick start

You need Rust 1.94 or later, and turul-rt cloned beside this repository:

```bash
git clone https://github.com/aussierobots/turul-rt
git clone https://github.com/aussierobots/turul-http
cd turul-http
cargo run -p example-http-hello-server -- 127.0.0.1:8080
```

Then, from another terminal, `curl http://127.0.0.1:8080/hello`. Without an address the example calls itself and exits.

A server is an async function and a listener:

```rust
use turul_http::hyper::Server;
use turul_http::prelude::*;
use turul_rt::prelude::*;

async fn hello(_: Request<Body>, _: HttpRequestContext) -> Response<Body> {
    Response::new(Body::from("hello"))
}

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 8080).into()).await?;
    let mut server = Server::builder().listener(listener).handler(hello).build()?;
    Err(server.failed().await.into())
}
```

The example runs on Turul Native. To run it on Tokio, build in that backend and choose it when the program starts:

```bash
TURUL_BACKEND=tokio cargo run -p example-http-hello-server --features turul-rt/tokio -- 127.0.0.1:8080
```

## Limits and timeouts

Set them in `hyper::Config` and `hyper::ClientConfig`, through the builders' `config`. Nothing needs setting: the defaults are below.

| Server setting | Default | When it is reached |
| --- | --- | --- |
| `max_connections` | 1,024 | a new connection is closed |
| `max_handlers` | none | `503`, without calling the handler. Cancel and status requests are refused too: serve them on a second listener |
| `max_streams` | none | `RequestContext::reserve_stream` refuses; a stream that did not ask is answered `503` after what its handler did |
| `request_timeout` | none | `503`. Set one to bound a handler that never answers: by default it holds its connection until the client leaves |
| `header_read_timeout` | 30 s | the connection is closed; it covers the TLS handshake and each wait between requests |
| `write_timeout` | 30 s, provisional | a client that has stopped reading is dropped |
| `unread_body_timeout` | 30 s, provisional | a connection whose request body nobody takes, under a streaming response, is dropped |

| Client setting | Default | When it is reached |
| --- | --- | --- |
| `max_idle_per_authority` | 8 | the connection is closed, not kept |
| `idle_timeout` | 30 s | the connection is not reused |
| `max_connections_per_authority` | none | the send fails at once with `HttpError::Saturated` |
| `max_connections` | none | the connection idle longest makes way; with none idle, `HttpError::Saturated` |
| `connect_timeout` | none | `HttpError::Connect`, timed out |

The sockets and their settings are the runtime's ([TCP options](https://github.com/aussierobots/turul-rt/blob/main/crates/turul-rt/README.md#tcp-options)). A listener asks for a queue of 1,024 connections waiting to be accepted, or what `Net::listener().backlog(n)` says; the system may cap it (`somaxconn`: 128 by default on macOS). TCP keepalive is on, both ways, and `Net::with_tcp` changes it: hand that `Net` to the client, or bind the server's listener with it. On Linux a connection the client opens also ends when what it sent goes unacknowledged for 30 s, a peer that has stopped reading included; an accepted connection has no such limit, so `write_timeout` is what governs it.

A send also takes its own deadline and cancellation token (`SendOptions`). `None` turns a limit or timeout off; a timeout of zero is refused when the server or client is built.

`Limits`, in both, holds the sizes: a head of 64 KiB and 100 fields, and a request body of 8 MiB. `max_frame_bytes` (64 KiB) applies where it is passed to `Body::channel`, and `max_sse_event_bytes` (64 KiB) to an event stream. A full body channel makes its sender wait, and an event stream cuts off a reader that keeps it waiting past `send_grace` (10 s). TLS is configured by the rustls configuration given to `TlsListener` and `TlsConnector`.

## Work of a request

`cx.spawn(work)` runs work that ends with the request: at a disconnect, a deadline or shutdown. A framework that knows a piece of work computes says so where it dispatches it, `cx.task().class(TaskClass::Cpu).spawn(work)`; a handler that says nothing needs nothing.

## Where it runs

| Where | Runtime | Server | Client | `turul-http` feature |
| --- | --- | --- | --- | --- |
| Linux, macOS | Turul Native (default) or Tokio | `hyper::Server` | `hyper::Client` | `hyper` |
| WASI preview 2 (`wasm32-wasip2`) | the host's event loop | `wasi::serve` | `wasi::WasiClient` | `wasi` |
| Browser (`wasm32-unknown-unknown`) | the host's event loop | none | `fetch::FetchClient` | `fetch` |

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

### Moving a client from `reqwest`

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
| HTTP/2 and its keep-alive | **not built** ([ADR-004](docs/adr/ADR-004-http2.md)) |

Handlers, bodies and the `HttpClient` trait are the same everywhere. How a server starts is not: natively you give it a listener, and on WASI the host calls your component once for each request and you pass it to `wasi::serve`. Each adapter exists only on its own target.

To run the WASI example, with [Wasmtime](https://wasmtime.dev):

```bash
rustup target add wasm32-wasip2
cargo build -p example-wasi-http-server --target wasm32-wasip2
wasmtime serve -S cli target/wasm32-wasip2/debug/example_wasi_http_server.wasm
curl -d hello http://127.0.0.1:8080/echo      # from another terminal
```

On WebAssembly the host speaks the protocol, so what it decides is out of our hands:

- There are no sockets, worker threads or schedulers ([what differs](https://github.com/aussierobots/turul-rt/blob/main/crates/turul-rt/README.md#webassembly)).
- In a browser, the host chooses which headers and origins are allowed. A request body is collected before it is sent, and trailers are neither sent nor shown.
- A WASI build depends on `wstd` and `wstd-macro`, offered only under `Apache-2.0 WITH LLVM-exception`, which a licence check needs to allow.

There is no browser example yet, and the `fetch` client has not been run in a worker. [ADR-003](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) has the detail.

## Workloads

The defaults need no setting. The [workload guides](docs/workloads/README.md) say what to change for [short calls beside computing ones](docs/workloads/mixed-compute.md) or [many open streams](docs/workloads/io-responsive.md), and cover [streaming](docs/workloads/streaming.md), [overload](docs/workloads/overload.md) and [cancellation](docs/workloads/cancellation.md).

## Crates

| Crate | Contains |
| --- | --- |
| [`turul-http`](crates/turul-http) | Handlers, bodies, server and client. Names no backend |
| [`turul-sse`](crates/turul-sse) | Server-sent event encoder and decoder, which need no runtime; with `stream`, `EventStream` writes a response and `EventReader` reads one |

## Examples

Each native example is a short program, with what it checks in its `tests/`.

| Example | Shows |
| --- | --- |
| [`http-hello-server`](examples/http-hello-server) | Serve requests and call the server with the client |
| [`http-json-echo`](examples/http-json-echo) | Read and answer JSON |
| [`http-client`](examples/http-client) | Reuse a connection, set a deadline, cancel a request |
| [`http-graceful-shutdown`](examples/http-graceful-shutdown) | Shut down with work in flight |
| [`http-limits`](examples/http-limits) | Configure limits, refuse a stream before acting, mark work that computes |
| [`rpc-tools`](examples/rpc-tools) | JSON-RPC calls with `turul-rpc`: classify computing calls, cancel, bound with deadlines and limits |
| [`rpc-stream`](examples/rpc-stream) | Streamed JSON-RPC results as server-sent events, plain and over TLS |
| [`sse-ticker`](examples/sse-ticker) | Stream events and read them back |
| [`wasi-http-server`](examples/wasi-http-server) | Serve and call over `wasi:http`, built for `wasm32-wasip2` |

## Status

**Research is parked** (2026-12-31): performance qualification against tuned Tokio is [not met](docs/plans/performance.md#the-three-comparisons) and production readiness is not established. The next step is trying these crates in A2A and MCP ([checklist](docs/plans/park-review.md)).

The native server and client are HTTP/1.1 only, with or without TLS; [HTTP/2](docs/adr/ADR-004-http2.md) is planned and not built. A server drops a client that has stopped reading after 30 s (`Config::write_timeout`, a provisional default). `scripts/check-wasm.sh` runs the WebAssembly adapters, under `wasmtime` and in a headless browser. It is being built for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework).

## Roadmap

Not built, and in no promised order: HTTP/2 ([ADR-004](docs/adr/ADR-004-http2.md)); server adapters for Lambda and Cloudflare Workers; and moving turul-a2a and turul-mcp-framework onto this contract ([ADR-001 D12](docs/adr/ADR-001-http-streaming-contract.md#d12-execution-providers-and-frameworks)). HTTP chooses no execution resource: a handler can await a GPU, a sandboxed WASM guest or a remote service, none of which this repository provides or has tried.

## Learn more

- [HTTP and streaming contract](docs/adr/ADR-001-http-streaming-contract.md) (Accepted), [public API design](docs/adr/ADR-002-public-surface-and-backend-selection.md) (Accepted), [host adapters](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) (Proposed), [HTTP/2](docs/adr/ADR-004-http2.md) (Proposed) and [admission limits](docs/adr/ADR-005-admission-limits.md) (Proposed)
- [Workload guides](docs/workloads/README.md) and [performance](docs/plans/performance.md)
- [Load harnesses](benchmarks/rpc/README.md) and [connection bursts](docs/plans/connection-burst-investigation.md)

To contribute, read [CLAUDE.md](CLAUDE.md) and run `scripts/check-changed.sh` before you push. CI builds against the turul-rt revision in [`ci/turul-rt.rev`](ci/turul-rt.rev).

## License

MIT OR Apache-2.0
