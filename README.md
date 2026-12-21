# turul-http

HTTP and server-sent events for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework): a request handler and client contract, streaming bodies and SSE, on [turul-rt](https://github.com/aussierobots/turul-rt).

| Crate | Owns | Independence |
| --- | --- | --- |
| [`turul-http`](crates/turul-http) | `Handler`, `HttpClient`, `Body`, the hyper 1 adapter, socket adapters, conformance checks | Without a backend feature, no tokio and no backend crate |
| [`turul-sse`](crates/turul-sse) | SSE encoder and decoder; `EventStream` behind `stream` | Without `stream`, no runtime |

The governing design is [ADR-001](docs/adr/ADR-001-http-streaming-contract.md).

## Status

Pre-release, in development and research. ADR-001 is Proposed; the crates are at 0.0.1 and nothing is published. HTTP/1.1 only; TLS is not built. The crates moved here from turul-rt on 2026-12-21.

## Building

The runtime crates are path dependencies on a sibling checkout: clone turul-rt at `../turul-rt`. Hosted CI cannot resolve that path, so the CI workflow does not pass until turul-rt is published or the workflow checks it out. `scripts/ci-gates.sh` runs every gate locally.

## Contents

- `examples/`: five HTTP and SSE examples, on tokio by default and on the native backend with `--no-default-features --features native`.
- `benchmarks/soak`, `benchmarks/concurrency`, `benchmarks/listen-control`: load harnesses and the connection-burst control.
- [`benchmarks/rpc`](benchmarks/rpc/README.md): JSON-RPC over HTTP and SSE, the transport layer's cost beside turul-rt's direct dispatch.
- `docs/plans/`: [traceability](docs/plans/adr-traceability.md) and the [connection-burst investigation](docs/plans/connection-burst-investigation.md).

## License

MIT OR Apache-2.0
