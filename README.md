# turul-http

HTTP and server-sent events for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework): a request handler and client contract, a server and client, streaming bodies and SSE, on [turul-rt](https://github.com/aussierobots/turul-rt).

| Crate | Owns | Independence |
| --- | --- | --- |
| [`turul-http`](crates/turul-http) | `Handler`, `HttpClient`, `Body`, the hyper 1 server and client, conformance checks | No backend feature; names no backend |
| [`turul-sse`](crates/turul-sse) | SSE encoder and decoder; `EventStream` behind `stream` | Without `stream`, no runtime |

The governing design is [ADR-001](docs/adr/ADR-001-http-streaming-contract.md), with [ADR-002](docs/adr/ADR-002-public-surface-and-backend-selection.md) for what an application imports and how it meets a backend.

## Using it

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

It runs on Turul Native. Built with `--features turul-rt/tokio` and started with `TURUL_BACKEND=tokio`, the same program runs on tokio.

## Status

Pre-release, in development and research. The ADRs are Proposed; the crates are at 0.0.1 and nothing is published. HTTP/1.1 only; TLS is not built. The crates moved here from turul-rt on 2026-12-21.

## Building

The runtime crates are path dependencies on a sibling checkout: clone turul-rt at `../turul-rt`. `scripts/ci-gates.sh` runs every gate against whatever that checkout holds. Hosted CI checks turul-rt out at the revision in [`ci/turul-rt.rev`](ci/turul-rt.rev), which has to be on its remote, and `scripts/check-pinned.sh` does the same locally from clones.

## Contents

- `examples/`: five HTTP and SSE examples, each an ordinary application of the two libraries and turul-rt.
- `benchmarks/soak`, `benchmarks/concurrency`, `benchmarks/listen-control`: load harnesses and the connection-burst control.
- [`benchmarks/rpc`](benchmarks/rpc/README.md): JSON-RPC over HTTP and SSE, and the same load with no transport.
- `docs/plans/`: [traceability](docs/plans/adr-traceability.md) and the [connection-burst investigation](docs/plans/connection-burst-investigation.md).

## License

MIT OR Apache-2.0
