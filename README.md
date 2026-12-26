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

## Crates

| Crate | Contains |
| --- | --- |
| [`turul-http`](crates/turul-http) | Handlers, bodies, server and client. Names no backend |
| [`turul-sse`](crates/turul-sse) | Server-sent event encoder and decoder. Needs no runtime unless you enable `stream` |

## Examples

| Example | Shows |
| --- | --- |
| [`http-hello-server`](examples/http-hello-server) | Serve requests and call the server with the client |
| [`http-json-echo`](examples/http-json-echo) | Read and answer JSON |
| [`http-client`](examples/http-client) | Reuse a connection, set a deadline, cancel a request |
| [`http-graceful-shutdown`](examples/http-graceful-shutdown) | Shut down with work in flight |
| [`sse-ticker`](examples/sse-ticker) | Stream events and read them back |
| [`wasi-http-server`](examples/wasi-http-server) | Serve and call over `wasi:http`, built for `wasm32-wasip2` |

## Status

The native server and client are HTTP/1.1 only, with or without TLS; [HTTP/2](docs/adr/ADR-004-http2.md) is planned and not built. A server drops a client that has stopped reading after 30 s (`Config::write_timeout`, a provisional default). `scripts/check-wasm.sh` runs the WebAssembly adapters, under `wasmtime` and in a headless browser. It is being built for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework).

## Learn more

- [HTTP and streaming contract](docs/adr/ADR-001-http-streaming-contract.md) (Accepted), [public API design](docs/adr/ADR-002-public-surface-and-backend-selection.md) (Accepted), [host adapters](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) (Proposed), [HTTP/2](docs/adr/ADR-004-http2.md) (Proposed) and [admission limits](docs/adr/ADR-005-admission-limits.md) (Proposed)
- [Performance](docs/plans/performance.md), measured on one machine
- [Load harnesses](benchmarks/rpc/README.md) and [connection bursts](docs/plans/connection-burst-investigation.md)

To contribute, read [CLAUDE.md](CLAUDE.md) and run `scripts/check-changed.sh` before you push. CI builds against the turul-rt revision in [`ci/turul-rt.rev`](ci/turul-rt.rev).

## License

MIT OR Apache-2.0
