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

> **Pre-release, for research and development.** Version 0.0.1, not on crates.io, not ready for production, and the API will change.

## What you get

- A server and a client over HTTP/1.1, with or without TLS.
- Request and response bodies that stream, with backpressure.
- Server-sent events, to send and to read.
- Work that is cancelled when its request ends: the client leaves, a deadline passes or the server shuts down.
- Limits and timeouts with defaults, so a first program needs no configuration.
- No `unsafe` code in these crates, and no runtime backend named in yours.

Not built: HTTP/2 and proxy support.

## Quick start

You need Rust 1.94 or later, and turul-rt cloned beside this repository:

```bash
git clone https://github.com/aussierobots/turul-rt
git clone https://github.com/aussierobots/turul-http
cd turul-http
cargo run -p example-http-hello-server -- 127.0.0.1:8080
```

Then, from another terminal:

```bash
curl http://127.0.0.1:8080/hello
```

Without an address the example calls itself and exits.

## In your own project

The crates are not published, so depend on them by path:

```toml
[dependencies]
turul-http = { path = "../turul-http/crates/turul-http", features = ["hyper"] }
turul-rt = { path = "../turul-rt/crates/turul-rt" }
```

A server is an async function and a listener. This is a whole `src/main.rs`:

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

It runs on Turul Native. To run on Tokio instead, add `features = ["tokio"]` to `turul-rt` and set `TURUL_BACKEND=tokio` when you start the program.

## Documentation

| To | Read |
| --- | --- |
| Change a limit or timeout, or run work beside a request | [Configuration](docs/configuration.md) |
| Serve or call over TLS, or move a client from `reqwest` | [TLS and clients](docs/tls-and-clients.md) |
| Run under WASI or call from a browser | [WebAssembly](docs/webassembly.md) |
| Stream events, handle overload or cancellation, or tune for a load | [Workload guides](docs/workloads/README.md) |
| See what was measured | [Performance](docs/plans/performance.md) |
| Understand why it is built this way | [Decision records](docs/adr/README.md) |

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

**Research is parked** (2026-12-31). The goal of beating a tuned Tokio server is [not met](docs/plans/performance.md#the-three-comparisons), and the crates are not ready for production. The next step is to try them in [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework); the [checklist](docs/plans/park-review.md) lists what is left. Also planned and not started: [HTTP/2](docs/adr/ADR-004-http2.md), and server adapters for Lambda and Cloudflare Workers.

## Contributing

Read [CLAUDE.md](CLAUDE.md) and run `scripts/check-changed.sh` before you push. CI builds against the turul-rt revision in [`ci/turul-rt.rev`](ci/turul-rt.rev).

## License

MIT OR Apache-2.0
