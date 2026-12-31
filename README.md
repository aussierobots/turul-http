# turul-http

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/assets/turul/logo-dark.png">
  <img src="docs/assets/turul/logo-light.png" alt="Turul HTTP" width="600">
</picture>

[Project website](https://aussierobots.com.au/turul-http.html) · [Turul family](https://aussierobots.com.au/turul.html)

[![CI](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/ci.yml?query=branch%3Amain)
[![Clippy](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/clippy.yml?query=branch%3Amain)
[![Loom](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/loom.yml?query=branch%3Amain)
[![Safe Rust](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml/badge.svg?branch=main)](https://github.com/aussierobots/turul-http/actions/workflows/safety.yml?query=branch%3Amain)
[![Coverage](https://img.shields.io/badge/dynamic/json?url=https%3A%2F%2Fapi.github.com%2Frepos%2Faussierobots%2Fturul-http%2Fcommits%2Fmain%2Fstatus&query=%24.statuses%5B0%5D.description&label=coverage)](https://github.com/aussierobots/turul-http/actions/workflows/coverage.yml?query=branch%3Amain)
[![MSRV](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.rust-version&label=MSRV)](Cargo.toml)
[![Licence](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.license&label=licence)](#licence)
[![Development status: pre-release](https://img.shields.io/badge/dynamic/toml?url=https%3A%2F%2Fraw.githubusercontent.com%2Faussierobots%2Fturul-http%2Fmain%2FCargo.toml&query=%24.workspace.package.version&label=pre-release)](#status)

**A safe Rust HTTP client and server, purpose-built for MCP servers, A2A agents and streaming applications.**

An agent holds event streams open while it answers short status and cancel requests. turul-http is made for that: write a handler as an async function and stream from it, with request and response bodies, server-sent events and TLS. Work started for a request stops with it, a slow reader makes the sender wait, and a first program needs no configuration. It runs on [turul-rt](https://github.com/aussierobots/turul-rt), natively and on WebAssembly.

```mermaid
flowchart TB
    subgraph apps["Your application"]
        direction LR
        mcp(["MCP server"])
        a2a(["A2A agent"])
        live(["Streaming API"])
        mcp ~~~ a2a ~~~ live
    end

    subgraph http["turul-http and turul-sse"]
        direction LR
        core["HTTP client<br/>and server"]
        stream["Streaming, SSE<br/>and backpressure"]
        cancel["Request-scoped<br/>cancellation"]
        tls["TLS and<br/>mutual TLS ★"]
        limits["Connection and<br/>stream limits ★"]
        core ~~~ stream ~~~ cancel ~~~ tls ~~~ limits
    end

    subgraph rt["turul-rt"]
        direction LR
        runtime["Tasks, timeouts<br/>and cancellation"]
    end

    subgraph runs["Where it runs"]
        direction LR
        native["Linux and macOS<br/>server and client"]
        wasi["WASI preview 2<br/>server and client"]
        web["Browser<br/>fetch client only"]
        native ~~~ wasi ~~~ web
    end

    apps ==> http ==> rt ==> runs

    classDef app fill:#0969da,stroke:#0a3069,color:#ffffff
    classDef feature fill:#6639ba,stroke:#3e1f79,color:#ffffff
    classDef nativeOnly fill:#9a6700,stroke:#4d2d00,color:#ffffff
    classDef target fill:#1a7f37,stroke:#044f1e,color:#ffffff
    class mcp,a2a,live app
    class core,stream,cancel,runtime feature
    class tls,limits nativeOnly
    class native,wasi,web target
    style apps fill:transparent,stroke:#8c959f
    style http fill:transparent,stroke:#8c959f
    style rt fill:transparent,stroke:#8c959f
    style runs fill:transparent,stroke:#8c959f
```

<sub>★ Native only. Under WASI and in a browser the host owns the connections, the protocol, TLS and connection limits.</sub>

*Pre-release 0.0.1, for research and development: not on crates.io, not yet ready for production, and the API will change.*

## A streaming server

This is a whole program.

```rust
use turul_http::hyper::Server;
use turul_http::prelude::*;
use turul_rt::prelude::*;
use turul_sse::{Event, EventStream, StreamConfig};

/// Reports the progress of something slow, one event a second.
async fn progress(_: Request<Body>, cx: HttpRequestContext) -> Response<Body> {
    let (events, response) = EventStream::response(StreamConfig::default(), cx.shutdown());
    // The work belongs to the request: if the client leaves, it is cancelled.
    cx.spawn(async move {
        for step in 1..=5 {
            sleep(Duration::from_secs(1)).await;
            let event = Event {
                data: format!("step {step} of 5"),
                ..Event::default()
            };
            // Waits while the client is not keeping up.
            if events.send(&event).await.is_err() {
                return;
            }
        }
    });
    response
}

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 8080).into()).await?;
    let mut server = Server::builder()
        .listener(listener)
        .handler(progress)
        .build()?;
    // Serves until the listener fails.
    Err(server.failed().await.into())
}
```

## Why turul-http

- **Streaming first.** Bodies stream in both directions, and a slow reader makes the producer wait instead of buffering without end.
- **Server-sent events built in.** `turul-sse` writes and reads them, with keep-alives, event ids, retry and a size limit.
- **Work ends with its request.** What you spawn on a request is cancelled at its next await when the client leaves, a deadline you set passes or the server shuts down.
- **TLS and mutual TLS.** `rustls` on the server and the client, and a handler can read the verified client certificate. ★
- **Sensible defaults, configurable limits.** Connections and message sizes are capped, and a client that stops reading is dropped. Set limits on handlers, streams, timeouts and the client's pool as you need them.
- **Portable.** Handlers and bodies carry over to WASI, and in a browser `fetch` sits behind the same client trait.
- **Safe Rust.** These crates forbid `unsafe`; dependencies that use it are [listed](docs/plans/unsafe-audit.tsv).

## Get started

You need Rust 1.94 or later. The crates are not published yet, so clone both repositories and start a program beside them:

```bash
git clone https://github.com/aussierobots/turul-rt
git clone https://github.com/aussierobots/turul-http
cargo new hello-stream
cd hello-stream
```

Add these under `[dependencies]` in `Cargo.toml`, and put the program above in `src/main.rs`:

```toml
turul-http = { path = "../turul-http/crates/turul-http", features = ["hyper"] }
turul-sse = { path = "../turul-http/crates/turul-sse", features = ["stream"] }
turul-rt = { path = "../turul-rt/crates/turul-rt" }
```

Start it with `cargo run`, then from another terminal watch the events arrive, one a second:

```bash
curl -N http://127.0.0.1:8080/
```

## Where it runs

| | Linux and macOS | WASI preview 2 | Browser |
| --- | --- | --- | --- |
| Server | `hyper::Server` | `wasi::serve` | none |
| Client | `hyper::Client` | `wasi::WasiClient` | `fetch::FetchClient` |
| TLS and mutual TLS | `rustls`, configured by you | the host's | the browser's |
| Connections and their limits | `turul-http`'s | the host's | the browser's |
| Cargo features | `hyper`, `tls` | `wasi` | `fetch` |

`turul-sse`'s encoder and decoder need no runtime and build for WebAssembly; its `EventStream` and `EventReader` are tested natively. What differs on WebAssembly is in [WebAssembly](docs/webassembly.md).

## Configuration

Limits and timeouts are set on the server and client builders: [every setting and its default](docs/configuration.md).

**Backend.** Turul Native is the default on Linux and macOS, and your code does not name it. Tokio is an opt-in backend: add `features = ["tokio"]` to the `turul-rt` dependency and start the program with `TURUL_BACKEND=tokio`.

## Documentation

| To | Read |
| --- | --- |
| Change a limit or timeout, or run work beside a request | [Configuration](docs/configuration.md) |
| Serve or call over TLS, or move a client from `reqwest` | [TLS and clients](docs/tls-and-clients.md) |
| Run under WASI or call from a browser | [WebAssembly](docs/webassembly.md) |
| Stream events, handle overload or cancellation, or tune for a load | [Workload guides](docs/workloads/README.md) |
| See what was measured | [Performance](docs/plans/performance.md) |
| Understand why it is built this way | [Decision records](docs/adr/README.md) |

## Examples

To see one run from a clone of this repository, with turul-rt cloned beside it:

```bash
cargo run -p example-sse-ticker   # streams five events, reads them back and exits
```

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

## Crates

| Crate | Contains |
| --- | --- |
| [`turul-http`](crates/turul-http) | Handlers, bodies, server and client. Names no backend |
| [`turul-sse`](crates/turul-sse) | Server-sent event encoder and decoder, which need no runtime; with `stream`, `EventStream` writes a response and `EventReader` reads one |

## Status

Research and development. Performance research is parked, and [what was measured](docs/plans/performance.md) is written down. Next comes integration with [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework); neither runs on turul-http yet. The native server and client speak HTTP/1.1: [HTTP/2](docs/adr/ADR-004-http2.md) and proxy support are not built. CI tests Linux, and WebAssembly under Wasmtime and a headless browser. Windows is untested. Open work is in the [project checklist](docs/plans/park-review.md).

## Contributing

Read [CLAUDE.md](CLAUDE.md) and run `scripts/check-changed.sh` before you push. This repository is built and tested against the turul-rt revision in [`ci/turul-rt.rev`](ci/turul-rt.rev); check that one out if turul-rt's `main` does not build with it.

## Brand artwork

[Turul logos and icons](docs/assets/turul/README.md) are © 2026 Toast Technology Pty Ltd.
All rights reserved. The software licences exclude the [brand artwork](docs/assets/turul/ARTWORK-NOTICE.md).

## Licence

[MIT](LICENSE-MIT) OR [Apache-2.0](LICENSE-APACHE)
