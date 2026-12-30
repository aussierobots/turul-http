# ADR-003: Host adapters for the browser and WASI: `fetch` and `wasi:http`

| Field | Value |
| --- | --- |
| Status | Proposed (2026-12-24). Both adapters are built and were run by hand, under `wasmtime` and headless Chrome; `scripts/check-wasm.sh` runs them |
| Date | 2026-12-24 |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-003-browser-and-wasi-host-adapters.md` |
| Scope | The `turul-http` adapters for outgoing requests from a browser, and for serving and calling over `wasi:http` |
| Depends on | turul-rt ADR-014 (the WebAssembly backend), Accepted |
| Implements | The `fetch` and `wasi:http` hosts ADR-001 names |

## Context

The maintainer requires, before parking, a WebAssembly runtime with outgoing HTTP from the browser and HTTP both ways over `wasi:http`. turul-rt provides the runtime; the HTTP adapters are this repository's. A `wasi:http` host and a browser own the sockets and the protocol, so hyper, `Listener` and `Connector` have no part here: the adapters implement `HttpClient` and drive `Handler` directly.

## Decision drivers

1. One `Handler` and one `HttpClient` on every host, with no change to either.
2. Bodies stream in both directions where the host allows it, with back-pressure.
3. Cancelling, a deadline or a departed peer releases the request's tasks, timers and host resources.
4. First-party safe Rust, maintained host bindings, Rust 1.94.
5. No backend crate and no tokio is named (ADR-002).

## What was read in `wstd` 0.6.8

Read from its source before the adapter was built.

- `wstd::http::Body::from_http_body` requires `Send`, and `turul_http::Body` is not `Send` on `wasm32`. Its client and `Responder` therefore cannot carry our bodies without copying them whole.
- `AsyncInputStream`, `AsyncOutputStream` and `AsyncPollable` are public and wrap `wasip2` streams and pollables on its reactor.
- `block_on` returns only when no pollable is pending, panics when nested, and panics when the root future is pending with nothing ready and no pollable.
- Dropping a wait removes its pollable.
- `wstd` depends on `anyhow`, which `deny.toml` bans.

## Considered options for `wasi:http`

| Option | For | Against |
| --- | --- | --- |
| A. `wasip2` `wasi:http` types, driven by `wstd`'s streams and pollables | streams our bodies frame by frame; one event loop with the backend | we write the body and trailer handling that `wstd::http` has |
| B. `wstd::http`'s client and server | less code | its body needs `Send`: responses would be buffered, so no server-sent events |

## Decision outcome

Proposed:

- **D1. Two features of `turul-http`, each for its target alone:** `fetch` (`wasm32-unknown-unknown`, `web-sys`) and `wasi` (`wasm32-wasip2`, `wasip2` and `wstd`). Neither implies `hyper`. The preludes do not change.
- **D2. Clients.** `FetchClient` and `WasiClient` implement `HttpClient`. Each is made from a `RuntimeHandle`, which times `SendOptions::deadline`; `SendOptions::cancel` races the request. Cancelling aborts the host request: `AbortController` in the browser, dropping the `wasi:http` resources on WASI.
- **D3. Serving on WASI (option A).** A function takes a `Handler`, a `RuntimeHandle`, and the incoming request and response outparam of `wasi:http`. The application owns the export and the one `block_on` around it (RT ADR-014 D6). The future completes only when the response body has been written or abandoned, so a server-sent stream lives for the invocation.
- **D4. Request context.** Each request gets a `TaskScope` from the contract. A write that fails because the client has gone cancels it; so does the deadline, which covers the response head. `remote_addr` is `None`.
- **D5. Failures after the head.** A body that fails leaves the outgoing body unfinished, which a host reports as an incomplete response, as the hyper server does.
- **D6. One `wstd`.** The same version as the backend, checked by a gate here: two versions would be two reactors. The WASI adapter works only under a runtime that drives `wstd`'s reactor, without naming its crate.
- **D7. `anyhow`.** `deny.toml` allows it only as `wstd`'s dependency (`wrappers = ["wstd"]`), which the maintainer approved on 2026-12-24. No first-party code uses it. `wstd` and `wstd-macro` are licensed `Apache-2.0 WITH LLVM-exception` only, which `deny.toml` allows for those two crates alone, as turul-rt's does.

## Consequences

- A handler runs unchanged under hyper and `wasi:http`. In the browser there are clients only.
- A handler that waits on something nothing will wake panics its invocation on WASI; it does not hang.
- A task left holding a timer or a stream keeps the invocation open until it ends or is cancelled.
- Server limits that the hyper server enforces (`Config`) are the host's on WASI, except what the adapter states.
- No performance claim is made for either target.
- A browser neither sends a request's trailers nor shows a response's. `FetchClient` drops a request's trailers without an error.
- On WASI a departed client is found by a failed write, so a silent stream needs a keep-alive (`Body::heartbeat`) to notice it.

## Open

- A body that fails after the head has not been run on the `wasi:http` adapter.
- The `fetch` client has not been run in a worker scope or against a body limit.
- A long streamed body has not been sent or read by `WasiClient`.
- Confirmation asks for the existing client and conformance checks to be reused where a host can express them and the rest to be listed. Neither is done: the host checks are their own.
- **Deferred research: browser-hosted servers** (2026-12-30, not started; nothing is implemented and parking does not wait for it). Whether a server built as a `wasi:http` component can also run inside a browser is assessed once, in [RT ADR-014](https://github.com/aussierobots/turul-rt/blob/main/docs/adr/ADR-014-webassembly-backend.md), "Deferred research: browser-hosted servers". This record decides nothing about it.

## Confirmation

Run on the host, not only compiled. Under `wasmtime`: a request served and one made, a server-sent stream read event by event, the client leaving, a deadline, cancellation releasing the handler's tasks, and an oversized body refused. In a headless browser: a `fetch` with a streamed response, cancellation and a deadline. The existing client and conformance checks are reused where the host can express them, and those it cannot are listed. CI runs both targets.

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-24 | Proposed, before implementation. |
| 2026-12-24 | The `anyhow` exception for `wstd` (D7) approved. |
| 2026-12-24 | WASI adapter built (`turul_http::wasi`). Run from a scratch component under `wasmtime` 52.0.1 on turul-rt's `turul-rt-wasm`: echo, declared and streamed oversize bodies (413), request timeout (503), events arriving 200 ms apart, an endless stream ending after its client left, and calls out with an answer, a stream, a deadline and a refused connection. Not run: trailers, a client leaving while a stream is silent. No check in this repository ran it. |
| 2026-12-24 | `fetch` client built (`turul_http::fetch`). A request body is collected before sending (open question 4); the response is read through a `ReadableStreamDefaultReader` no faster than it is consumed. Run by `wasm-bindgen-test` in headless Chrome 159: an echo with headers, events read as sent with the head ahead of them, a deadline, a dropped body aborting the request (seen by the server) and a refused connection. Not run: a worker scope, `SendOptions::cancel`, a body limit. |
| 2026-12-24 | `scripts/check-wasm.sh` runs both adapters: `examples/wasi-http-server` under `wasmtime serve` and `tests/fetch.rs` in a headless browser, on turul-rt's facade. CI runs it. |
| 2026-12-24 | Trailers and cancellation run by `scripts/check-wasm.sh`: on `wasi:http`, a request's and a response's trailers through the server and through the client, a cancelled call seen by its server to be aborted, a timeout releasing a handler's task and a keep-alive finding a silent stream's reader gone (`tests/probe/wasi.rs`); in headless Chrome, `SendOptions::cancel` aborting a request, and trailers not crossing. |
| 2026-12-25 | Open: a long streamed body through `WasiClient` added to what has not been run. |
| 2026-12-25 | Open: the Confirmation's reuse of the client and conformance checks added as not done. Trailers and a silent stream's departed reader, not run when the WASI adapter was built, are now run by `check-wasm.sh`. |
| 2026-12-29 | `ServeConfig::request_timeout` is off by default, as the native server's is (ADR-001 D5). |
| 2026-12-30 | Browser-hosted servers recorded as deferred research, by reference to RT ADR-014 (maintainer). |
