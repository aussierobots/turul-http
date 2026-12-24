# ADR-004: HTTP/2 for the native server and client

| Field | Value |
| --- | --- |
| Status | Proposed (2026-12-24). Nothing is built |
| Date | 2026-12-24 |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-004-http2.md` |
| Scope | HTTP/2 over the sockets of a backend. On a browser and on WASI the host speaks it |
| Depends on | ADR-001 (D1a, D6), ADR-002 |

## Context

The native server and client speak HTTP/1.1, with or without TLS. HTTP/2 is wanted, after this work is parked. The maintainer has ruled out depending on tokio or tokio-util for it, which rules out `hyper`'s `http2` feature, since its `h2` depends on both. Turul writes no HTTP/2 framing of its own (turul-rt ADR-001, HTTP rule 1).

## Requirements

- Multiplexed requests on one connection, with streaming bodies and back-pressure on each stream, and cancellation of one stream without the others.
- Chosen by ALPN over TLS.
- Behind its own feature, `http2`, and configured on the server and client independently of TLS.
- HTTP/2 brings in no tokio or tokio-util dependency, on either backend, and names no backend. This is about what HTTP/2 adds: an application that chooses the tokio backend still runs on tokio.
- The same conformance suite as HTTP/1.1.

## Candidates

From crates.io package metadata on 2026-12-24. No code was read and nothing was built.

| Crate | Why not now |
| --- | --- |
| `h2`, `http2` | depend on tokio and tokio-util |
| `ntex-h2` | built on the `ntex` runtime's I/O and services |
| `shiguredo_http2` | sans-I/O with no dependencies; pre-release (canary) |
| `h2-net`, `h2-proto`, `simoom-h2`, `http-kit-h2`, `npro-h2`, `verilith-h2` | sans-I/O; a few weeks to months old, with little use |
| `libnghttp2`, `libnghttp2-sys` | bindings to the C library `nghttp2`; they need a safe wrapper, which we may not write (`unsafe_code = "forbid"`), and none maintained was found |

## Decision

HTTP/2 is not built until an implementation meets the requirements and is mature enough to trust: released, maintained, used beyond its author, safe to call, and tested against the protocol (`h2spec`). The candidates are looked at again when this work resumes after the park. This ADR is amended with the choice and its design before any code.

## What the design will have to settle

- **The protocol is known after the handshake.** The server chooses HTTP/1.1 or HTTP/2 per connection from what ALPN agreed, which `ConnectionInfo` (ADR-001 D6) can carry. The refusal of `h2` in a TLS configuration then goes, for builds with `http2`.
- **The client's pool** holds a connection for one request at a time; a multiplexed connection is shared by many.
- **Limits** (`Config`, `Limits`) are per connection and per request; concurrent streams need a bound of their own.
- **A request's scope and disconnect** (D5) follow its stream, not its connection.

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-24 | Written, at the maintainer's request that HTTP/2 be deferred to its own Proposed ADR. |
| 2026-12-25 | The no-tokio requirement is stated as being about the dependencies HTTP/2 adds, not the runtime an application chooses. |
