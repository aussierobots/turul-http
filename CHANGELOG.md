# Changelog

All notable changes to the `turul-http` workspace are documented here.
This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Format inspired by [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Fixed

- RPC benchmark: the `agent` study's `stream` and `progress` loads posted `echo` to the streaming path and counted its one error event as success. Their figures are withdrawn, and every qualification that rested on the study is provisional.

### Added

- Dependencies updated to their latest compatible versions, and turul-rt moved to `acac4a6`.
- Examples wait and spawn with turul-rt's `sleep` and `spawn`. turul-rt's `reference` scheduler now needs the feature `experimental-reference-scheduler`, which the gates, coverage and benchmark scripts turn on.
- RPC benchmark: held streams count the events of the same window as the rest of an `agent` row (from `WARM` to half a second before `DURATION`), not from 2 s to the end.
- RPC benchmark: `WORKERS=auto` (`serve auto`) sets no worker count, and the row records how many the server runs with.
- From turul-rt: `RuntimeHandle::timeout` sets a timer only when what it bounds has to wait, so an event sent at once costs none.
- `Event::encode` costs one heap block an event, where one with several fields or lines cost six or more.
- The client pool sweeps every authority once in as many releases as it holds connections, not on each release. A dead connection of an authority no longer used may be counted by `idle_connections` until then.
- `Body::heartbeat`, and so every event stream, keeps one timer for the body in place of setting one after each frame. Keep-alives are sent as before.
- From turul-rt: native workers steal half of a queue at a time by default (`TURUL_RT_NATIVE_STEAL=one` restores one task at a time). Measurements recorded before this used the earlier default.
- From turul-rt: a listener queues 1,024 pending connections by default, settable per listener, and TCP connections have keepalive on; those a client opens also have a 30 s user timeout on Linux (`Net::with_tcp`).
- RPC benchmark: the warm-up is 4 s of an 8 s run, past the retries of connections the listen queue dropped, and a row answering more than 1.02 times its offered rate is refused.
- README: a client that trusts the operating system's roots, as configuration of `TlsConnector`.
- RPC benchmark, `workload_version` 4: the `mcp` shapes send no client notifications, which MCP 2026-07-28 does not have over Streamable HTTP; their rate goes to calls, lists and progress streams in proportion. `mcp` and `combined` rows of earlier versions do not compare.
- The tokio gate reads the trees of each supported target, not the host's alone, and holds `js-sys` and `wasm-bindgen-futures` to declaring tokio for Emscripten's unstable `cfg` only. Latest compatible versions of the locked dependencies.
- RPC benchmark: an off-by-default `tokio-block-in-place` feature for an application-optimised Tokio arm, reported apart (`tokio_kind`); `linux.sh` no longer rewrites a manifest to build tuned Tokio.
- RPC benchmark, `workload_version` 3: `ceiling.py check` asks every load many times and reads every reply; a request given up where a load waits for its replies fails the row; cancel times are cut to the loaded window; a setting any server binary never names is refused.
- RPC benchmark: a cancelling client of the unmeasured first second that leaves before its request reaches a handler is counted (`cancel_unstarted`) and no longer fails the run. A measured one still does.
- RPC benchmark: progress frames are JSON-RPC notifications naming the request by `progressToken`, in place of `turul-rpc`'s progress frame.
- RPC benchmark: a load is offered only after its reply passed a strict check, every reply's length and a probe's replies are checked under load, the server's counts are reconciled with the clients', and a row carries `workload_version`, both revisions, the runtime's own settings (`rt_settings`) and `validated`. `ceiling.py check` asks each load once. Streams have `-ready` and `-woken` producer cases, orders are balanced, and rows carry sample counts.

- `Config::unread_body_timeout` (30 s, provisionally; `None` disables): a connection whose request body nobody takes, under a streaming response, is dropped. A body the handler drops is read away while the response streams, so a handler that ignores a body keeps its stream. Code that names every field of `Config` must change.
- `turul-rpc` 0.2.6. `rpc-tools` registers async functions with `typed`, so unknown methods and unfitting parameters are answered by the dispatcher (`-32601`, `-32602`); `rpc-stream` uses `SessionContext::new`. The RPC benchmark's frames are unchanged, and its published figures were measured with 0.2.5.
- `RequestContext::spawn_blocking`: a blocking job on the request's scope. It is dropped with the request while it waits for a thread, and runs on once started.
- `Decoder::last_event_id` changes at the blank line that ends a block, not when the `id` line is read, so a stream cut inside an event no longer reports that event's id.
- `turul-sse` with `stream`: `EventReader`, which reads the events of a response body with `next().await`, and `EventStream::response`, a `200` event-stream response.
- Workload guides in `docs/workloads/`, and two examples with `turul-rpc`: `rpc-tools` (calls, computation, cancellation, limits) and `rpc-stream` (streamed results over SSE, plain and over TLS).
- Limits, all off by default: `Config::max_handlers` and `max_streams`, `ClientConfig::max_connections_per_authority`, `max_connections` and `connect_timeout`; `RequestContext::reserve_stream`; `HttpError::Saturated` and `StreamsFull`. A zero timeout is now refused at build. A `Config` or `ClientConfig` that names every field must change.
- `RequestContext::task()`: a task on the request's scope with a class, as in `cx.task().class(TaskClass::Cpu).spawn(work)`. It is cancelled with the request.
- `Config::write_timeout`: a server drops a connection whose socket takes nothing for this long while bytes wait for it. The default is 30 s, provisionally, and `None` disables it. Code that names every field of `Config` must add it.
- RPC benchmark: streams held open for a whole run (`live`, `POST /rpc/live`), the `a2a-live` and `combined` cases, and the Linux evaluation of a default and workload profiles (`benchmarks/rpc/results/linux-eval-*`).
- Linux benchmark results with pinned cores (`benchmarks/rpc/results/linux-*`). `ceiling.py` takes `WORKER_CPUS`, one worker a core, and `CONTROL_RATE`, names an unexpected status in `errors` and allows 30,000 connections in `TIME_WAIT` on Linux.
- TLS for the native server and client: `turul_http::tls`, behind the `tls` feature, over `futures-rustls`. The application supplies the `rustls` configuration and crypto provider.
- `Connector::supports` says which schemes a connector connects for, `http` alone by default.
- Client certificates: `RequestContext::peer_certificates`, filled by `TlsListener` through the new `Acceptor` and `ConnectionInfo`. `ServerBuilder::listener` takes an `Acceptor`, which every `Listener` is, so passing a listener is unchanged; `TlsListener` is not a `Listener`. A TLS configuration offering an ALPN protocol other than `http/1.1` is refused.
- `conformance::TlsSocketTransport` runs the transport checks over TLS.

### Fixed

- ADR-001 and the guides said less than happens when a client leaves with its request body unread, even one sent in full: a silent stream was not ended by any deadline until `unread_body_timeout`.
- Example tests bound their waits, `rpc-tools` parses a message once, and `rpc-stream` checks what a stream carried and in what order.
- A client that stopped reading held its connection for good.
- A TLS peer that had not finished its handshake made `shutdown` take its whole grace.
- `Body::limited` lets nothing follow its `TooLarge` error; trailers used to.
- A client send that was already cancelled or past its deadline could still reach the server over a pooled connection. It now sends nothing.

### Changed

- `request_timeout` is off by default, in the native and WASI servers: a server that wants a bound on a handler sets one.
- Built against turul-rt `b3f8a44`, whose native profiles are `balanced`, `mixed-compute` and `io-responsive`.
- Built against turul-rt `7a86038`, whose prelude has `TcpListener` and `TcpStream`; the examples no longer import them.
- The examples set no worker count. `http-hello-server` given an address serves there, to be called with `curl`; `http-json-echo` answers 413 only for a body over its limit.
- Built against turul-rt `06e82e8`, whose experimental native default is `worker-local-handoff` on `mio-few`; the `candidates` feature is gone. `TURUL_RT_NATIVE_CANDIDATE=reference` selects the earlier default.
- The server makes a request's scope and shutdown token when a handler first asks for them, and drives hyper's header timeout and the request deadline from one timer a connection. At 1,000 connections this removed most context switches on both backends (`docs/plans/performance.md`).
- A request costs three fewer allocations and about 1 KB less: a collected body is no longer boxed, the server's service future is a named type that hyper keeps in its own slot, and a request whose context has gone ends without taking a lock (`benchmarks/http-cost`).
- The libraries depend on `turul-rt-core`; examples, harnesses and tests are applications of turul-rt's facade and name no backend. A backend is chosen when a runtime starts (`TURUL_BACKEND`, native by default).
- `Listener` is turul-rt's, re-exported.

### Added

- `examples/wasi-http-server`, and `scripts/check-wasm.sh`, which runs it under `wasmtime` and the `fetch` client in a headless browser.
- `turul_http::fetch` (feature `fetch`, `wasm32-unknown-unknown`): `FetchClient` sends requests from a browser page or worker, reading the response as it arrives (ADR-003).

- `turul_http::wasi` (feature `wasi`, WASI preview 2): `serve` drives a `Handler` for one `wasi:http` request and `WasiClient` sends requests through the host, both streaming bodies. It needs a runtime that drives `wstd`'s reactor (ADR-003).

- `turul_http::prelude`, the same under every feature set, and `TcpConnector`, plain TCP over any of turul-rt's `Connect`.
- `scripts/check-changed.sh`, the checks for what a change touches. `scripts/check-pinned.sh` does not gate the same sources, turul-rt commit and compiler twice, and each gate prints its seconds.
- `scripts/check-package.sh`: the two crates packaged, tested and used from their packages against turul-rt's. Their READMEs link by absolute URL.
- Loom models of the server's shutdown wait, the body channel's failure path and the client's pool (`scripts/check-loom.sh`).
- `Server::builder()` and `Client::builder()`: the runtime comes from the listener or connector, and another one is refused.
- A response whose body producer has already failed is answered `500` rather than cut off.
- `Body::coalesce(max_bytes)`, opt-in and used by nothing by default: it joins a stream's frames into one write while yielding brings more, for producers that yield between frames. `turul-http-rpc serve WORKERS COALESCE` measures it.
- Conformance checks that an idle connection is closed after the header-read timeout and a busy one is not, and a test that a keep-alive is counted from the last frame.
- `rust-toolchain.toml` pinning the stable channel, licence links in both crates, and in `benchmarks/rpc` a meter that samples a server's CPU time and operations over one window, with socket reads and writes, task moves, first-frame, inter-frame, delivery and release latencies, and a `ticks` workload of frames 2 ms apart.
- `turul-http`, `turul-sse`, their five examples, the soak, concurrency and listen-control harnesses, the HTTP contract (ADR-001) and the connection-burst investigation, moved from turul-rt at `adb72e0` with no library behaviour changed. The harness packages are renamed `turul-http-soak` and `turul-http-concurrency`. The concurrency `prune` study, which patches runtime sources, and the recorded concurrency results stay with turul-rt.
- `benchmarks/rpc` (`turul-http-rpc`): `turul-rpc` 0.2.5 served over HTTP and SSE on the tokio backend and every native candidate, or dispatched with no transport by the same load. Every operation has its own request ids, every reply and event is checked, a run fails on an error, unknown server state or a handler not released, and loads can be closed or offered at a fixed rate. `profile.sh` attributes a server's CPU to kinds of work. The recorded figures and their data are in `benchmarks/rpc/results/`.
- `scripts/check-independence.sh` and `scripts/check-tokio.sh` fail when a `cargo` command they rely on fails; both passed before. Each has a self-test.
- Hosted CI checks turul-rt out beside this repository at the revision in `ci/turul-rt.rev`; `scripts/check-pinned.sh` does the same locally from clones.

### Removed

- `Server::bind` and `Client::new`, for the builders.
- The `rt-tokio` and `rt-native` features, `TokioConnector`, `NativeConnector` and the per-backend conformance transports, for `SocketTransport`.
