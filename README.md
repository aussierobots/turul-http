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

The runtime crates are path dependencies on a sibling checkout: clone turul-rt at `../turul-rt`. `scripts/ci-gates.sh` runs every gate against whatever that checkout holds. Hosted CI checks turul-rt out at the revision in [`ci/turul-rt.rev`](ci/turul-rt.rev), which has to be on its remote, and `scripts/check-pinned.sh` does the same locally from clones.

## Contents

- `examples/`: five HTTP and SSE examples. They and the harnesses take their backend from [`examples/prelude`](examples/prelude): Turul Native, or tokio with `--features turul-http-example-prelude/tokio`.
- `benchmarks/soak`, `benchmarks/concurrency`, `benchmarks/listen-control`: load harnesses and the connection-burst control.
- [`benchmarks/rpc`](benchmarks/rpc/README.md): JSON-RPC over HTTP and SSE, and the same load with no transport.
- `docs/plans/`: [traceability](docs/plans/adr-traceability.md) and the [connection-burst investigation](docs/plans/connection-burst-investigation.md).

## License

MIT OR Apache-2.0
