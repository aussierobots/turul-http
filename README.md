# turul-http

[![CI](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml?query=branch%3Amain)
[![Clippy](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml?query=branch%3Amain)
[![Loom](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml?query=branch%3Amain)
[![Safe Rust](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml?query=branch%3Amain)
[![Coverage](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.github.com%2Frepos%2Faussierobots%2Fturul-http%2Fcommits%2Fmain%2Fstatus&query=%24.statuses%5B0%5D.description&label=coverage)](https://github.com/aussierobots/turul-http/actions/workflows/coverage.yml?query=branch%3Amain)
[![MSRV](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.rust-version&label=MSRV)](Cargo.toml)
[![Licence](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.license&label=licence)](#license)
[![Development status: pre-release](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.version&label=pre--release)](#status)

An HTTP/1.1 server and client, streaming bodies and server-sent events for Rust, on [turul-rt](https://github.com/aussierobots/turul-rt). The same program runs on Turul Native or on Tokio.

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
use turul_rt::net::TcpListener;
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

The server and client here are HTTP/1.1 only; TLS and HTTP/2 are not built. On WebAssembly the host speaks the protocol: the `wasi` feature serves and calls over `wasi:http`, and `fetch` calls from a browser. `scripts/check-wasm.sh` runs both, under `wasmtime` and in a headless browser. It is being built for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework).

## Learn more

- [HTTP and streaming contract](docs/adr/ADR-001-http-streaming-contract.md) (Proposed), [public API design](docs/adr/ADR-002-public-surface-and-backend-selection.md) (Accepted) and [host adapters](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) (Proposed)
- [Performance](docs/plans/performance.md), measured on one machine
- [Load harnesses](benchmarks/rpc/README.md) and [connection bursts](docs/plans/connection-burst-investigation.md)

To contribute, read [CLAUDE.md](CLAUDE.md) and run `scripts/check-changed.sh` before you push. CI builds against the turul-rt revision in [`ci/turul-rt.rev`](ci/turul-rt.rev).

## License

MIT OR Apache-2.0
