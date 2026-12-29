# ADR-001: HTTP and streaming contract: `turul-http`, `turul-sse` and the hyper adapter

| Field | Value |
| --- | --- |
| Status | Accepted (2026-12-25) |
| Date | 2026-12-20 (moved to this repository 2026-12-21) |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-001-http-streaming-contract.md` |
| Scope | `turul-http`, `turul-sse`, and the socket traits they meet a backend through (ADR-002) |
| Source | turul-rt ADR-003 (the contract) and the HTTP parts of turul-rt ADR-001 (ownership and rules), at revision `adb72e0` |
| Related | turul-rt ADR-002 (runtime contract, `TaskScope`, `CancellationToken`), turul-rt ADR-006 (native backend) |

## Ownership and rules

This repository owns the transport foundation: how HTTP messages and streams are exchanged, in `turul-http` and `turul-sse`. `turul-rt` owns how futures run in one process, including the socket types of each backend. Protocol flows belong to the frameworks. HTTP stays independent of any backend: `turul-http` has no backend feature and names no backend crate, and tokio reaches it only through hyper. SSE stays independent of any runtime: without `stream` it names neither `turul-rt` nor tokio. No crate of `turul-rt` depends on a crate here.

`turul-http` defines messages and streams, not sockets. Both frameworks implement one server contract and use one client contract; each host supplies an adapter.

| Host | Server adapter | Client adapter | State |
| --- | --- | --- | --- |
| Native | hyper 1 (HTTP/1.1), TLS through `futures-rustls` | hyper 1 client, connection pool | built |
| Lambda | `turul-lambda-runtime`, a turul-rt crate (buffered and response streaming) | native client | not built |
| Cloudflare Workers | `fetch` event to `Handler` | Workers `fetch` | not built |
| wasi:http | `incoming-handler` export to `Handler` | `outgoing-handler` import | built (ADR-003) |
| Browser, Node | `MessagePort`, service worker or relay bridge to `Handler` | `fetch` via `web-sys` | client built (ADR-003); no server bridge |

Rules, numbered as "HTTP rule n" below:

1. HTTP parsing, TLS and cryptography come from maintained crates (hyper, rustls, a rustls crypto provider). Turul writes adapters, never parsers or crypto.
2. Message limits (header size, body size, SSE event size) are enforced in `turul-http`, the same on every host.
3. `turul-sse` holds the SSE encoder and the io-free decoder (from `turul-a2a-client/src/sse.rs`, which already parses events split across chunks). The decoder is fed the chunks of any HTTP response body, whatever the request method (the published MCP and A2A streaming operations are all POST), and it never uses the browser `EventSource` API, which can only issue GET. It is shared by both frameworks and all hosts; the stream it rides on is host-specific.
4. Each SSE stream has a bounded send buffer. A client that stays behind past a grace period is disconnected, which under MCP 2026-07-28 cancels that request; a `subscriptions/listen` client reconnects, a tasks client polls `tasks/get`, and an A2A client re-subscribes and reads events from the task store.
5. Terminology and ownership. Streamable HTTP is the MCP transport; SSE is the event framing a streamed HTTP response may use. They are not alternatives. Turul MCP implements Streamable HTTP of the 2026-07-28 specification, answering with JSON or SSE; the deprecated HTTP+SSE transport (MCP SEP-2596) is not a migration target. Turul A2A implements its own HTTP+JSON and JSON-RPC bindings, each with SSE streaming. `turul-http` and `turul-sse` hold only what is common: handlers, clients, streaming bodies, SSE encoding and decoding, back-pressure and cancellation. Protocol message flows, headers (such as `Mcp-Method` and `Mcp-Name`), cancellation rules and durable task lifecycles stay in the frameworks.
6. Each host declares its maximum response-stream duration (Lambda response streaming and Workers both cap it); `subscriptions/listen` and A2A streaming send keep-alives and end cleanly before the cap so the client reconnects.
7. Browser clients follow CORS and host-managed credentials; the client contract exposes credentials as a capability, not as raw headers the host may forbid.
8. axum stays usable for A2A routing (`default-features = false`, `Router` as a tower `Service` behind the native adapter) but is never required on wasm hosts.

## Context and problem statement

turul-rt ADR-001 gives the shape of the transport: `Handler`, `HttpClient` and an http-body-1-compatible `Body` in `turul-http`; the SSE encoder and decoder in `turul-sse`; a native adapter on hyper 1 "on `turul-rt` I/O"; limits enforced in `turul-http`; bounded SSE send buffers with a disconnect-after-grace rule; a `RequestContext` whose scope closes when the client disconnects. It leaves open what the I/O seam is, what each type carries, how disconnect, deadline and shutdown reach a handler, and how a backend proves itself on HTTP.

Both frameworks call tokio directly for serving today and expose its types. The transport has to run on the tokio and native backends, and on hosts with no sockets through other adapters: `wasi:http` and the browser's `fetch` (ADR-003), and later Lambda and Workers. Facts that bound the design (from `docs/plans/adr-001-evidence.md` and the crate sources at the locked versions):

- hyper 1 with `http1`, `server` and `client` resolves tokio with the `sync` feature only (checked with `cargo tree -e normal -f '{p} [{f}]' -i tokio` on a scratch crate at hyper 1.13.1); its I/O (`hyper::rt::{Read, Write}`), executor (`hyper::rt::Executor`) and timer (`hyper::rt::{Timer, Sleep}`) are traits that an outside crate implements.
- Three things in the same family do not stay within that rule. hyper's `http2` feature pulls `h2`, which enables tokio's `io-util` and `bytes` features and `tokio-util` (codec, io). `hyper-util`'s `server-graceful`, `client-legacy` and `client-pool` features are written `tokio/sync`, which Cargo also reads as turning on `hyper-util`'s own `tokio` feature, so tokio resolves with `rt`, `time` and `net`. `hyper-util`'s `server-auto` includes `http2`. turul-rt ADR-001's criterion 2 ("`sync` only") and its wrapper list (`hyper`, not `h2`, `hyper-util` or `tokio-util`) therefore hold for hyper's HTTP/1 API and not for these.
- `futures-rustls`, which turul-rt ADR-001 names for TLS, and the native backend's sockets (on its own `mio` reactor by default, on `async-io`'s `Async<T>` under some drivers) both speak `futures_io::{AsyncRead, AsyncWrite}`.

## Decision drivers

1. The same `Handler` runs on every host; a host without sockets has no listener and no change to the handler.
2. No tokio type in a public API outside `turul-rt-tokio`; no tokio runtime reachable from `turul-http` or `turul-sse` (turul-rt ADR-001 criteria 1 to 3).
3. Back-pressure reaches producers; a slow client cannot grow memory without bound.
4. A client that goes away cancels the work done for its request, and only that work.
5. Parsing, TLS and cryptography come from maintained crates; safe Rust only in `turul-http` and `turul-sse` (turul-rt ADR-001).
6. One conformance suite for HTTP, parameterised by backend, so the native backend is judged by the tests the tokio backend passes.
7. Minimum code: nothing is built that no test or consumer needs yet.

## Considered options for the I/O seam

| Option | Verdict |
| --- | --- |
| A. I/O traits in `turul-rt` (`turul_rt::net`) | Rejected here: it contradicted turul-rt ADR-001's "No I/O", and a stable contract would carry sockets that most hosts lack. ADR-002 takes it after all, for the reason given there |
| B. Hyper's own `rt::{Read, Write}` as the seam | Backends would depend on hyper; the native sockets and `futures-rustls` do not speak it |
| C. `tokio::io` traits | A tokio type in a public API (criterion 1) |
| D. `futures_io::{AsyncRead, AsyncWrite}` as the byte stream, with `Listener` and `Connector` traits in `turul-http`, and concrete socket types in each backend crate | **Chosen.** One seam that `futures-rustls`, `async-io` and the tokio socket wrapper (written by hand over `tokio::io::ReadBuf`; `tokio-util`'s `compat` is allowed only as a dev-dependency) all meet; no backend depends on `turul-http`; wasm hosts simply have no `Listener` |

## Decision outcome

### D1. Crates, features and what each depends on

- `turul-http`: no dependency on hyper, a socket or a backend. Modules: `body`, `handler`, `client`, `limits`, `context`, `error`, `io`. Feature `hyper` adds `turul_http::hyper` (the server and client adapters). It has no backend feature (ADR-002). The features `wasi` and `fetch` add the host adapters of ADR-003 and their dependencies on those targets, and `conformance` the suite. Dependencies: `turul-rt-core`, `http`, `http-body`, `bytes`, `futures-io`, `thiserror`; `hyper` (features `http1`, `server`, `client`) only under `hyper`. There is no `hyper-util` and no `h2`. `forbid(unsafe_code)`.
- `turul-sse`: the encoder and the io-free decoder depend on `bytes` and `thiserror` only. The glue that writes events into an HTTP body (`EventStream`) sits behind the feature `stream`, which depends on `turul-http`; the io-free part builds on wasm32. `forbid(unsafe_code)`.
- `turul-rt-tokio` gains a `net` module: `TcpListener` and `TcpStream` that wrap tokio's and implement `futures_io::{AsyncRead, AsyncWrite}`. The tokio types stay private. `turul-rt-native` offers the same names on its own reactors.
- `cargo deny` keeps tokio behind its wrapper list; `hyper` is already allowlisted and nothing is added. `scripts/check-tokio.sh` covers `turul-http` and `turul-sse`, which reach tokio only through hyper and with `sync` only. The `hyper` feature does not build on wasm32, where `Sleep` is not `Send`.

### D1a. HTTP/2 is future work

What HTTP/2 needs and what could provide it is [ADR-004](./ADR-004-http2.md).

The native server and client speak HTTP/1.1, as turul-rt ADR-001 records. HTTP/2 needs `hyper/http2`, hence `h2`, hence tokio's `io-util` and `tokio-util` (see Context), which the tokio rule of turul-rt ADR-001 does not allow outside `turul-rt-tokio`.

The maintainer's decision: the native server and client are HTTP/1.1 until after the park of this work, and criterion 2 ("`sync` only") is not relaxed. HTTP/1.1 carries SSE and everything the two protocols need, and every current deployment has a front end (a load balancer, API Gateway, a CDN) that terminates HTTP/2.

Future work, in order of preference, each a separate slice that amends this ADR when it lands:

1. A tokio-free HTTP/2 path: an HTTP/2 implementation that does not depend on tokio, behind its own feature, driven over the `futures-io` seam of D6. None is chosen or evaluated here; Turul writes no HTTP/2 framing of its own (turul-rt ADR-001, HTTP rule 1).
2. Ruled out by the maintainer on 2026-12-24: HTTP/2 through `hyper/http2` and `h2`, behind a feature of its own, accepting tokio's runtime features in the builds that turn it on; `deny.toml` then allowlists `h2` and `tokio-util` for them. It was to hang on a tokio-only backend feature of `turul-http`, which ADR-002 removed.

### D2. Message types

Requests and responses are `http::Request<Body>` and `http::Response<Body>`; `turul-http` re-exports `http` and `bytes` so that consumers name one version. Method, URI, headers and status are `http`'s types.

### D3. `Body`

`Body` implements `http_body::Body<Data = Bytes>` and is built three ways: empty, full (`Bytes`, `String`, `&'static str`, `Vec<u8>`), and streaming. Streaming is either a bounded channel, `Body::channel(capacity, max_frame_bytes) -> (BodySender, Body)`, or any `http_body::Body` wrapped (`Body::wrap`). Properties:

- Capacity counts frames and a frame is at most `Limits::max_frame_bytes` (64 KiB by default; `send` splits larger `Bytes`), so a channel holds at most `capacity × max_frame_bytes`.
- Demand-driven: a channel body is polled only when the host can accept bytes; `BodySender::send(frame).await` waits while the channel holds `capacity` frames, so back-pressure reaches the producer. Capacity counts frames, and a frame is at most one `Bytes`.
- `BodySender::closed()` completes when the consumer drops the body (the client went away, or the host stopped reading); `send` then fails with `Disconnected`. A producer that watches it stops work at once.
- `Body::collect(limit)` reads a body to the end and fails with `BodyError::TooLarge` as soon as the running total passes `limit`, without buffering the rest. `Body::limited(limit)` applies the same cut to a streamed body, and nothing follows its error.
- Trailers pass through as frames.
- `Body::coalesce(max_bytes)` is opt-in, and nothing in the server, the client or `EventStream` calls it. It passes the first frame on as it arrives, then joins frames while yielding the task brings more, using no timer. Back-pressure, `failure_signal`, the order of data, trailers and end, and what a failure discards are as without it. Frames that are ready together already share a write, so it helps only a producer that yields between frames; whether a host should use it is open.
- The error type is `BodyError` (thiserror): `TooLarge`, `Disconnected`, `ProducerPanicked` (the task producing the body panicked), `Source` (the wrapped body's error, boxed, `Send + Sync`). A producer's failure is never read as the end of the body, however it races a poll.

### D4. `Handler` and `RequestContext`

```rust
pub trait Handler: MaybeSend + MaybeSync + 'static {
    fn handle(&self, req: Request<Body>, cx: RequestContext) -> BoxFuture<'static, Response<Body>>;
}
```

A closure `Fn(Request<Body>, RequestContext) -> impl Future<Output = Response<Body>>` is a handler. `RequestContext` is `#[non_exhaustive]` and carries what an adapter can supply today:

| Field | Meaning |
| --- | --- |
| `request_id` | `RequestId(u64)`, unique within the server (a counter), or taken from the host |
| `spawn`, `cancelled()` | The adapter owns the request's `TaskScope`, and `RequestContext` lends it: `cx.spawn(future)` spawns a task on it, and `cx.cancelled()` completes when the request is cancelled. The context holds no owning scope, so a handler that returns while its tasks (a producer feeding a streaming body) run does not cancel them |
| `spawn_blocking(job)` | Delegates to the same request scope's `spawn_blocking` (turul-rt ADR-002), adding no pool, limit or classification of its own: the runtime's bounds and errors are what the handler sees. A request that ends drops a job still waiting for a thread; a job that has started runs to its end and reports its own result, so one that must stop early watches a token it was given. On WebAssembly it returns `SpawnBlockingError::Unsupported` |
| `shutdown()` | A child of the server's shutdown token, one per request: cancelled when the server begins shutting down (level-triggered: a request that starts after it sees it cancelled). Long-lived streams watch it and end cleanly. Cancelling it ends only what watches it; the server is unaffected (`a_handler_cannot_cancel_the_servers_shutdown`) |
| `deadline` | `Option<Instant>` on the runtime's clock: the server's request timeout applied to the request start, `None` where none is set, which is the default. It bounds the time until the response head is produced; a streaming body is not subject to it |
| `remote_addr` | `Option<SocketAddr>` |
| `peer_certificates()` | `&[Bytes]`: the certificates the client proved it holds, DER, its own first; empty where the connection asked for none or the host does not say. Filled by the connection's `Acceptor` (D6), so no TLS type or backend appears here. `turul-http` authenticates; what an identity may do is the application's (A2A, MCP) |

The principal, tenant and host capabilities that turul-rt ADR-001 lists are not built: turul-rt ADR-004 and turul-rt ADR-005 own them and no consumer exists yet. `#[non_exhaustive]` lets them arrive without a breaking change.

### D5. Disconnect, deadline and what ends a request

The request scope, which the adapter owns, is cancelled when the first of these happens: the handler's future and the response body have both been dropped (the host stopped serving the request, which hyper does when the client's connection closes or the stream is reset); the deadline passes; or the server's grace period for shutdown expires. The adapter holds a guard in the service future and another in the response body, and the scope closes when the last one drops. A handler that returns a streaming body and finishes its own future still keeps the scope open until the body ends or is dropped.

When the deadline passes before the response head is produced, the adapter answers `503 Service Unavailable` itself and drops the handler's future. A streaming body has no deadline; the handler ends it, or the client or shutdown does.

Disconnect is seen only while hyper is reading or writing the connection. A client that half-closes after sending is treated as gone (hyper's default). Two cases are not detected: a pipelined request already buffered behind the one being handled, and a request whose body hyper has not read to its end because the handler leaves it unread, whether it keeps the body or drops it: part of it has not arrived, or it is more than hyper takes in unasked. A 1 KiB body sent in full is noticed; a 64 KiB one is not. What ends such a request then:

| With the request body left unread, as above | Ends when |
| --- | --- |
| the handler has not returned | `request_timeout`, where one is set; with `None`, the default, only the handler, the client leaving or shutdown |
| the handler has returned and still holds the body | `unread_body_timeout`, or a following write that fails |
| the handler has returned and dropped the body | the server reads it away, and then sees the close as for any request |

**Unread request bodies.** `Config::unread_body_timeout` (30 s, provisional; `None` disables; zero refused) bounds how long a request body may sit with nobody taking it once the response has begun. It is the hyper server's, and it is not a limit on a stream's silence.

- *When the clock runs:* from when the server takes the response head from the handler, under a streaming response (one whose size is not known then, as for `max_streams`) while its body is neither ended nor dropped, the request body has not been read to its end, and no reader is waiting for more of it. A request without a body, or whose body was read, never has a clock.
- *Progress:* each time the reader takes a frame the clock starts again. A reader waiting for the client stops it: the server is then reading the socket, so a client that leaves is seen. That keeps an upload that pauses, under a response that is streaming, for as long as its handler is asking. A wait that was given up counts as waiting only until something arrives for it. Bytes of the response, keep-alives included, are not progress.
- *A slow client:* the clock does not run while the socket takes nothing of what the server has for it. A handler held back from reading by a slow reader of its response, as an echo is, is `write_timeout`'s; with that `None`, nothing bounds it.
- *A dropped body* is read and discarded in the connection's task, up to `max_body_bytes`, so a handler that ignores a body keeps its stream: before the response head, so that a client that leaves part way is still noticed, and after it while a streaming response lives. A request that sent `Expect: 100-continue` is not read before the head, which would call for the body; until then a client that leaves it is seen only when the response is written. If a dropped body fails as it is read, no reader is left to hear of it and the connection is dropped; a body its handler is reading tells its reader, and what follows is the handler's. Past the size limit a dropped body is unread like any other. Under a response of known size, what is left of a dropped body is hyper's, and the response says `Connection: close` where hyper would have.
- *At the limit:* the connection is dropped, not shut down. The client sees the response unfinished, the request's scope is cancelled and the request's places are released.
- *Cost:* nothing for a request without a body. It takes no task: the connection's task looks after each poll, on the connection's timer.

A handler that holds a request body to read it after its response has begun must take from it at least this often, or raise the limit or turn it off.

A handler that reads or collects the body before a long wait, and before returning a stream, has none of these. The conformance table lists the detected cases by name and tests each.

Expected behaviour, each case a named check of the conformance table:

| The client goes away | Expected | Check |
| --- | --- | --- |
| before any byte, or part-way through a head | no handler starts; nothing is left behind; shutdown returns at once | `disconnect_before_dispatch` |
| at the instant a complete request arrives | the handler may or may not start: hyper reads the request and, in the same dispatcher step, looks for the end of the stream, and ends the connection before it polls the handler if the end is already there (`proto/h1/dispatch.rs`, `poll_loop`, with `mid_message_detect_eof` in `conn.rs`, hyper 1.13.1). If it starts it is dropped. This is the half-close rule above | `request_and_close_arrive_together` |
| while the handler runs | the handler's future is dropped; other requests are unaffected; the clients hold their connections until every handler has started, so the disconnect always lands during execution | `disconnect_during_handler` |
| while the handler runs and has spawned tasks on the request scope | those tasks are dropped with it | `disconnect_cancels_the_request` |
| part-way through a request body | the handler ends and never sees the truncated body as a complete one | `disconnect_during_request_body` |
| while a response streams | the producer's `send` fails, so it ends; the stream stops growing at once (that the scope cancels tasks that wait elsewhere is the row above) | `disconnect_during_response_stream` |

The transport cancels the request scope and nothing else. A task that the handler starts with `RuntimeHandle::spawn`, outside the request scope (an accepted durable task, for example), keeps running after the client has gone: ending durable work is a protocol decision (an A2A cancel, an MCP `tasks/cancel`) and never a consequence of a disconnect (`disconnect_leaves_work_outside_the_request_running`). `RequestContext::spawn` is the only way the transport ties a task's life to the client.

A handler that panics is contained. While the response head is unsent, whether the panic is in the call of `Handler::handle` or in a poll of the future it returns, the adapter drops the future, which closes the request scope, and answers `500 Internal Server Error`; the connection and the server carry on (`handler_panic_answers_500_and_the_server_keeps_serving`). A panic once the head is with hyper, in the response body, cannot be answered: the panic is caught at the connection task (turul-rt ADR-002), the connection closes, the client sees a response that does not end, and no other connection is affected (`panic_after_the_head_is_sent_ends_only_that_connection`). A producer task that panics fails its body: its `BodySender` is dropped while the thread unwinds, which does what `fail` does with `BodyError::ProducerPanicked`, so the response ends without its terminating chunk and the client sees an error, never a finished stream (`panic_after_the_head_is_sent_ends_only_that_connection`, `a_sender_dropped_by_a_panic_fails_the_body_and_any_other_drop_ends_it`). A sender dropped any other way, by returning or by cancellation, ends the body as a finished one.

Differences between the native and tokio backends that a caller can see: none in these checks. The designs differ in three places: a host name is resolved on a thread per lookup on native and on tokio's blocking pool on tokio (an IP literal is not resolved on either); a current-thread native runtime runs tasks only while a thread is inside `block_on`; and timer precision comes from `async-io` on native and tokio's timer wheel on tokio, which `timer_accuracy` in the benchmarks measures.

A response whose body has already failed when the server takes it from the handler is answered `500`: nothing of it is on the wire. A failure after that ends the response unfinished, by dropping the connection, even when its head has not yet been written.

### D6. The I/O seam

`Listener` and `Connect` are the runtime contract's (`turul_rt_core::net`), so that a transport meets a backend's sockets without naming it; `turul-http` re-exports `Listener`. `Connector` is this crate's: it sees the URI, and `TcpConnector<C>` is plain TCP over any `Connect`. ADR-002 D3.

```rust
pub trait Listener: MaybeSend + MaybeSync + 'static {
    type Io: AsyncRead + AsyncWrite + Unpin + MaybeSend + 'static;
    fn accept(&self) -> BoxFuture<'_, io::Result<(Self::Io, SocketAddr)>>;
    fn local_addr(&self) -> io::Result<SocketAddr>;
    fn runtime(&self) -> Option<RuntimeHandle> { None }
}
pub trait Connector: MaybeSend + MaybeSync + 'static {
    type Io: AsyncRead + AsyncWrite + Unpin + MaybeSend + 'static;
    fn connect(&self, uri: &Uri) -> BoxFuture<'static, io::Result<Self::Io>>;
    fn runtime(&self) -> Option<RuntimeHandle> { None }
}
```

`futures_io` is the byte-stream contract. `accept(&self)` lets several accept loops share a listener.

TLS is `turul_http::tls`, behind the feature `tls`, over `futures-rustls`: `TlsListener<L>` wraps a `Listener` and `TlsConnector<C>` a `Connect`. It is not built for `wasm32`, where the host does TLS.

- **The application supplies the `rustls` configuration**, and with it the crypto provider, certificates, trust and ALPN. The library enables no provider feature and ships no roots. `aws-lc-rs`, `rustls`'s default, is what we recommend and test with: `rustls` deprecates its `ring` provider for lacking post-quantum key exchange.
- **The handshake is not part of `accept`.** It runs when the connection is first read or written, so a slow peer holds up only itself, and `header_read_timeout` bounds it.
- **A connector says which schemes it connects for** (`Connector::supports`, `http` alone unless it says more), and the client refuses the others. A connector that does not look at the scheme therefore cannot send an `https` request in the clear.
- **A server accepts through `Acceptor`**, which gives each connection with a `ConnectionInfo`: what is known beyond bytes and peer address, shared so that it can be filled after `accept` returns. Every `Listener` is an `Acceptor` with nothing to tell, at no cost; `TlsListener` is an `Acceptor` that records the peer's certificates when the handshake has verified them.
- **Trust boundary.** A handler takes `peer_certificates()` as authentication, so only `turul-http` can fill a `ConnectionInfo`: the setter is not public. Verified means accepted by the `rustls` verifier in the application's `ServerConfig`; a verifier that accepts anything makes them worth nothing, and that choice is the application's. A custom `Acceptor` gives the empty `ConnectionInfo`, or passes on what an acceptor it wraps gave for the same connection; one with its own TLS cannot report certificates until a consumer needs it.
- **A configuration offering any ALPN protocol but `http/1.1` is refused** when the `TlsListener` or `TlsConnector` is made, since a peer that chose it would be answered in HTTP/1.1.
- **The conformance suite runs over TLS** (`conformance::TlsSocketTransport`) as well as in the clear, on both backends, and so do the server-sent event tests.

### D7. The hyper server adapter

`turul_http::hyper::Server::builder()` takes a listener, a handler, a `Config` and a runtime, and `build()` returns a `Server` that serves until `shutdown` (ADR-002 D4).

- HTTP/1.1 through `hyper::server::conn::http1::Builder::serve_connection`, with the hyper `Service` written for `Handler`, hyper's `Timer` implemented by one timer a connection (HTTP/1 takes no executor; the timer is required because the header read timeout is on by default). The header read timeout and the request deadline share it: a later deadline than the one armed leaves the runtime's timer as it is, and it is armed again when it fires early. The I/O is `Listener::Io` behind a small safe bridge from `futures_io` to `hyper::rt::{Read, Write}` that reads through a scratch buffer, so `turul-http` needs no `unsafe`.
- One accept loop. Each connection runs as a task on the server's scope; a request gets a child `TaskScope` when its handler first asks for one, and a child of the shutdown token likewise (D5). An `accept` error of kind `ConnectionAborted`, `ConnectionReset`, `Interrupted`, `WouldBlock` or `TimedOut`, or a file-descriptor limit, is retried after a short delay; any other ends the server with that error. Nothing is logged: no sink exists yet, and `tracing` arrives with the cross-cutting work.
- `Config` carries `Limits` (D8), the request timeout, the HTTP/1 settings the tests need (keep-alive, header read timeout) and `max_connections`, 1,024 by default, `None` for no cap, `Some(0)` to serve none. A connection that arrives at the cap is accepted and closed at once, so its client sees a close, not a `503`; rejected connections are not counted, and a place freed by a closing connection is taken again (`connection_cap_rejects_the_excess_and_recovers`). The default is a chosen figure, not a measured one (each connection holds up to 64 KiB of scratch buffer, at most 64 MiB at the cap, besides hyper's buffers), and the cap is not a descriptor limit: the process's limit must be above it. The edges are checked: a cap of one serves one connection, zero none, `None` all (`connection_cap_boundaries`).
- `Server::failed` and `Server::shutdown` read the accept loop's result once between them, so shutdown after a failed accept returns (`shutdown_after_a_failed_accept_returns`). `Server::shutdown(grace)`: stop accepting; cancel the shutdown token (each connection task selects on it and calls `Connection::graceful_shutdown`, which must run inside that task; a connection accepted as shutdown begins sees the token already cancelled), which lets hyper finish the request in flight and close; wait up to `grace` for the connection tasks to end (the server counts them and an `event-listener` signals the last. Open streams end through `cx.shutdown()` at once, so they do not hold the grace period); then cancel the server scope, which closes every request scope and drops the connections. A request that finishes within the grace period completes normally. The server tracks its own connections because `hyper-util`'s helper is outside the dependency rule (Context).
- `Server::local_addr()` for tests that bind to port 0.

### D8. Limits

`Limits { max_header_bytes, max_headers, max_body_bytes, max_frame_bytes, max_sse_event_bytes }` lives in `turul_http::limits` with defaults (64 KiB, 100, 8 MiB, 64 KiB, 64 KiB). The same `Limits` applies on every host adapter. Each bounds one thing:

| What | Bound | Over it |
| --- | --- | --- |
| Request or response head | `max_header_bytes` and `max_headers`, configured into hyper. The client's read buffer is at least 8 KiB whatever `max_header_bytes` says | The server answers `431`; the client fails the request |
| Request body | `max_body_bytes`: the server wraps every incoming body in `Body::limited`, so a handler that streams it is cut too | `413` before dispatch when `Content-Length` says so, otherwise the body fails with `TooLarge` |
| Response body | None applied automatically: the caller chooses with `Body::collect(limit)` or `Body::limited` | |
| A channel body's data | `max_frame_bytes`, at least 1: `BodySender::send` splits larger data. The channel holds `capacity` frames, at least 1 | |
| Trailers, and frames of `Body::full` or `Body::wrap` | Not split | |
| A server-sent event | `max_sse_event_bytes`: the encoder refuses a larger one, and an event is one frame (D10) | `EncodeError::TooLarge` |

### D9. The hyper client adapter

A `turul_http::hyper::Client`, built by `Client::builder()` from a connector, a `ClientConfig` and a runtime (ADR-002 D4), implements `HttpClient` on `hyper::client::conn::http1`: it connects through `Connector`, runs hyper's connection task on the runtime, and keeps idle connections in a small pool keyed by scheme, host and port. A pooled sender is reused only when `ready()` says the connection is open; the pool has a per-authority limit and an idle timeout, evicted when checked out and, for every authority, when any connection is released, on the runtime's clock; an authority left with nothing at that release is removed (a checkout can leave an empty key until the next release). A response that says `Connection: close` keeps its connection until its body has been read to the end, and is then closed and not pooled. `hyper-util`'s client is outside the dependency rule (Context), so the pool is ours: about a hundred lines, tested against a server that counts accepts. The `Timer` is that of D7.

`HttpClient::send(req, SendOptions) -> Result<Response<Body>, HttpError>`. `SendOptions { deadline: Option<Instant>, cancel: Option<CancellationToken> }`. The deadline covers connecting and the response head; a body deadline is the caller's (`Body::limited` and a timeout). A send that is already cancelled or past its deadline sends nothing. A token cancelled or a deadline passed later drops the request future, which closes that connection: after a drop mid-flight an HTTP/1 connection is in an unknown state. A connection returns to the pool only once the response body has reached its end. `ready()` is a hint, so a reused connection may turn out stale. A request may be retried only when the transport establishes that it was never submitted: hyper hands it back (`try_send_request` and `TrySendError::take_message`). It then goes to another pooled connection, past as many stale ones as the pool holds, or to a fresh one, whose failure is reported. A potentially transmitted request is never automatically replayed. The deadline and token cover the retries. A sender serves one request at a time: no pipelining. `HttpError` (thiserror): `Connect`, `Timeout`, `Cancelled`, `Protocol`, `Body`, `InvalidRequest`. Redirects are not followed: a caller that wants them builds that over the contract. Proxies are not used and no proxy variable is read; proxy support is to be built, as configuration of the client, when a framework migration shows it needs one, and until then a client that relies on a proxy stays on its present library.

### D10. SSE

SSE is the framing of a streamed HTTP response; it is not a transport. The `Decoder` reads the chunks of any response body, for a POST or a GET, and nothing here uses the browser `EventSource` API. Which protocol flows, headers and cancellation rules ride on a stream belongs to the framework (turul-rt ADR-001, Transport rule 5).

`turul-sse` has three parts.

- **Event and encoder.** `Event { id, event, data, retry }`, `Event::encode(&self, limit) -> Result<Bytes, EncodeError>`: fields per the WHATWG specification, `data` split on every line terminator, a comment line for keep-alives, `EncodeError::TooLarge` past `max_sse_event_bytes`, and `id` with NUL, or `id` or `event` with CR or LF, rejected.
- **Decoder.** An io-free `Decoder::push(&mut self, Bytes) -> Result<Vec<Item>, DecodeError>`, where `Item` is `Event(Event)` or `Retry(u64)`, and the decoder keeps `last_event_id` across events as the specification does (a block with only an `id` sets it and dispatches nothing). It accepts chunks split anywhere, including inside a line terminator or a UTF-8 sequence, strips one leading BOM, handles CR, LF and CRLF, ignores comments, ignores an `id` containing NUL, counts `retry` only when it is all ASCII digits, and dispatches nothing for an empty data buffer. A lone CR inside `data` comes back as LF. It is the decoder of turul-a2a-client's `sse.rs`, re-derived against the specification's grammar and its test strings, and tested with a property test that any split of any valid stream decodes to the same events.
- **`EventStream`.** `EventStream::channel(config) -> (EventSender, Body)`. `EventSender::send(Event).await` encodes and writes to a bounded `Body::channel`. The body produces keep-alive comments itself, in its poll, whenever it has been idle for `keep_alive`: no task and no scope is needed, and it stays demand-driven. The stream also ends when `cx.shutdown()` is cancelled. A send that cannot complete within `send_grace` (the buffer stayed full, the client is behind) fails with `SendError::SlowClient`, and the body then yields an error frame, so hyper aborts the connection rather than writing a clean end into a full window (hyper has no write timeout) and the client can tell a cut from a finished stream. `EventSender::closed()` completes when the client goes away.

**Helpers for the two ends of a stream**, behind `stream` as `EventStream` is, so the codec still stands alone.

- **`EventStream::response(config, shutdown) -> (EventSender, Response<Body>)`** is `channel` in a `200` response that names itself `Content-Type: text/event-stream` and `Cache-Control: no-cache`. `channel` is unchanged, for a handler that builds its own response.
- **`EventReader`** reads the events of a response body: `while let Some(event) = events.next().await { let event = event?; }`. It is made from a `Body`, with the decoder's default limit or a `Decoder` given to it.
  - *Backpressure:* it takes a frame from the body only when `next` is called and nothing decoded is waiting.
  - *Cancellation:* dropping a `next` future loses nothing; dropping the reader drops the body, which the server sees as a client leaving.
  - *Ends:* `None` when the body ends; an unfinished event at the end is not delivered. A failed body and a decoder limit are each delivered once, as `ReadError`, and `None` follows: a failure is never read as a clean end.
  - *Resuming:* `Event::id` is the last id seen when the event was dispatched. `last_event_id()` is that of the events delivered so far, and also counts an `id` that came with no data; `retry()` is the latest reconnection time read so far. An event cut off by the end of the stream or a failure, or discarded by a decoder limit, is not counted: the `Decoder` takes an `id` at the blank line that ends its block, and the reader takes none from a chunk it could not decode. Neither method reconnects: that is the framework's.

### D11. HTTP conformance, parameterised by backend

`turul_http::conformance` (feature `conformance`) holds a table of checks like `turul_rt::conformance::CHECKS`, each taking a `Transport` (serve, client, connect), which `SocketTransport` is over any backend's sockets: request and response; echo of a body larger than the channel capacity (back-pressure); streaming in both directions; SSE end to end including keep-alive; client disconnect cancelling the request scope; slow-client disconnect after grace; deadline answered with 503; a task spawned on the request scope surviving the handler's return of a streaming body; disconnect detected while writing a stream and while the handler awaits (and the undetected cases named in D5 shown to end at the deadline); graceful shutdown with requests in flight; body and header limits; many concurrent connections; the pooled client reusing a connection. `turul-http/tests/conformance.rs` runs the table on every backend's sockets, on both scheduler flavours. No check is written twice.

### D12. Execution, providers and frameworks

**Protocol-neutral and provider-independent.** HTTP moves messages and streams. It does not read a JSON-RPC method, classify a request, choose where work runs or name a resource, and it has no interface for an execution provider. A handler is a future: it may await tasks of the request's scope, tasks of a turul-rt class, or anything else that gives it a future. So a GPU, a sandboxed WASM guest or a remote service can sit behind a handler without a change here; adding one is a framework's or a host's. No such provider exists or is planned in this repository, and none has been tried with it. Selecting a resource and the policy for using it are outside HTTP (turul-rt ADR-001, "Execution environments and providers").

**Classification is the framework's.** A framework classifies where it dispatches, with `RequestContext::task` and a turul-rt `TaskClass`. A handler that names no class runs with the rest, so an ordinary application configures none.

**What a request's end reaches.** A disconnect, a deadline or the end of shutdown's grace drops the handler's future and the request scope's tasks (D5), cooperatively: a task stops at its next await, so one that is computing runs on until then, and one queued for a computing worker is dropped when a worker reaches it. Work outside the runtime, such as a kernel on a device or a call another service is carrying out, is not stopped by dropping the future that awaits it. An adapter to it must watch `RequestContext::cancelled` or cancel on drop, and must not report the work as ended when only the wait has.

**By environment.**

| | Native server (either backend) | WASI (`wasi:http`) | Browser (`fetch`) |
| --- | --- | --- | --- |
| Request scope | D5 | cancelled by a failed write or the deadline (ADR-003 D4) | no server |
| A departed client | seen while hyper reads or writes (D5) | found only by a failed write | not applicable |
| Client deadline and cancel | D9 | drops the host's resources (ADR-003 D2) | aborts the host request (ADR-003 D2) |
| Limits (ADR-005) | enforced | the host's, apart from the request deadline | the host's |

**Frameworks.** turul-a2a and turul-mcp-framework are to stand on this contract; neither has been moved to it. A framework implements `Handler`, takes its sockets from the application (ADR-002), classifies at dispatch, asks for a stream's place with `reserve_stream` before acting, answers cancel and status requests with a whole body so a full stream limit does not refuse them, streams with `turul-sse`, and keeps its own quotas and its authorisation, for which it has the client's verified certificates. Durable work it accepts is spawned outside the request scope and ended only by its protocol.

### D13. What a benchmark row must show

A figure from `benchmarks/rpc` is evidence only if its row shows that the work it names was done. A status of 200 does not: a JSON-RPC error is answered with one.

1. **One correct answer for each request a load offers**, checked before it is offered: status, content type, the request's id and the result its method must give; for a notification, `202` and no body; for a stream, exactly sixteen events in order (fifteen progress notifications naming the request's id as their token, then one result with that id), and not a byte more. An error, a missing, repeated, cut-off or extra event, or an answer to another request fails.
2. **Under load**, every reply has the checked status, their lengths total the checked length times their number (each one is checked where the study records it), and in the `agent` study a probe at a low rate beside the load checks the content of its own replies the same way. A load driver that checks its own replies and fails them fails the row.
   Status and length do not show content, so **a strict check, apart from the measured runs**, asks each load many times over concurrent connections, every request under an id of its own, holds every reply to item 1, runs the cancelling clients and held streams beside it, and requires the server's counts to equal the clients'.
   **No request is given up where a load waits for its replies**: one that is fails the row. Only a load cut off at its deadline by design may give up requests, at most one for each of its connections.
3. **The server counts what it did**: results, refusals, notifications, streams, frames, final results and held-stream events. Nothing may be refused. Where every request of a run is one the clients count, the counts must agree with theirs: sixteen frames and one final result for each completed stream, and no fewer and no more completions than they counted or gave up on.
4. **A row names what it measured**: the version of its loads (`workload_version`), the revisions of both repositories built into the server, a digest of the binary, the settings it was given and those the runtime reports, and `validated`. A runtime setting that the server's binary never names is refused.
5. **A time from a load driver counts only if its operation began while the loads were offered**: the `agent` study's cancel times are cut to the window the server's CPU is measured over.
6. **A server changed to suit one backend says so and is reported apart**, and shows that the change applied: with Tokio's `block_in_place` (RT ADR-013 D11), every computing call that does not yield is counted as run that way.
7. **Versions of a load are never pooled.** Version 1 is every `agent` row taken before its loads were corrected. Its `stream` and `progress` loads were answered by one `-32601` error event with status 200, so their figures are not evidence, and its other figures were taken under a lighter load than the one named: every qualification that rests on them is provisional. The rows are kept. Version 2's cancel times ran on for seconds after the loads ended; version 3 cuts them.
8. **Nothing held back before the window is measured in it.** A load's connections open at once and overflow the listen queue, and a dropped first packet is sent again 1 s and then 3 s later, so the warm-up outlasts that (4 s), and a row whose server answered more than 1.02 times what was offered fails. What was offered counts every request the harness makes, its cancelling clients and probe included, not the loads alone.

## As built, and known gaps

Where the code differs from the decisions above, or is not yet covered. Each is a defect to close or a decision to take, not a settled design.

Built shape that differs from the text above:

- `Body::channel(capacity, max_frame_bytes)` takes the frame limit; `Decoder::push` can fail (`Decoder::with_limit` bounds a line and the data of one event; `Decoder::new` bounds both at `Decoder::DEFAULT_LIMIT`, 1 MiB (larger than the encoder's 64 KiB because a client reads events from servers whose limits are not ours; chosen, not measured), and `usize::MAX` leaves a decoder unbounded, for trusted streams. A line is counted with its field name, the data of an event as delivered; exactly the limit is accepted and one more byte is refused, a stream is accepted or refused the same way however it is chunked, and the total over many events is not limited (`the_limit_applies_to_each_line_and_event_however_the_stream_is_chunked`); each byte is scanned once however the chunks fall; the limit bounds what the decoder keeps, so it holds at most four limits (a partial line, the data of the event, its type and the last event id, each bounded) plus the chunk being pushed, which the caller bounds (a pushed chunk is copied once before it is scanned), `a_large_event_fed_one_byte_at_a_time_decodes_in_linear_time`); `EventStream::channel(config, shutdown)` returns `(EventSender, Body)`, takes the shutdown token and ends the body when it is cancelled, dropping events still queued; `EventSender::send(&Event)`.
- Keep-alive is `Body::heartbeat`, a general body combinator, which `EventStream` applies. `Body::until` ends a body when a token is cancelled. `Body::failure_signal` and `BodySender::fail` are the slow-client cut between the crates: `fail` ends the body with an error ahead of queued frames and cancels the signal, and the adapter then drops the connection. Also public: `BodySender::{send_trailers, is_closed}`, `Server::failed`, `Client::idle_connections`, `turul_sse::encode_comment`.
- `turul-rt` gains `ScopeHandle` (D4), `RuntimeHandle::timeout` and `Elapsed`; turul-rt ADR-002 records them.
- `conformance::{Transport, RawIo, SocketTransport, within}` are the fixture; a backend implements `Transport` (serve, client, connect), or gives `SocketTransport` its `Connect` and a way to bind.
- `turul-http` also depends on `async-channel`, `futures-core` and (hyper adapter) `event-listener`; `turul-sse`'s `stream` feature depends on `turul-http` and `turul-rt-core`.
- Request scopes are children of the server scope, not of a per-connection scope; dropping the connection drops its request guards, so behaviour matches.
- A release evicts its own authority's connections that are closed or past their idle timeout. Every authority is swept, and one left empty removed, once in as many releases as the pool held connections at the last sweep, so a release costs the same however many are held, and a dead connection of an authority no longer used goes within that many releases. A checkout never returns one. With no release, idle connections stay until their server closes them.

Known gaps:

- With `unread_body_timeout: None`, a client that leaves with its request body unread, from a response stream that writes nothing, is not found until shutdown (D5).
- The conformance table does not hold the SSE checks (they run in `turul-sse/tests/stream.rs` on both backends), and has no check for: a pipelined request's client leaving, and the server closing an idle pooled connection. Retries of a request that dead pooled connections hand back unsent, one or several, and a deadline or cancellation during a retry, are tested in `turul-http/tests/client.rs`.
- A producer that fails other than by panicking, and wants its client to see an error, must call `fail`; a producer that returns ends the body cleanly.
- Outside a runtime, `EventSender::send` waits with no grace and the heartbeat never fires.
- The accept loop's retry list names raw OS errors 23 and 24, which are Unix numbers. Its delay between retries is not cut short by a shutdown, which therefore waits up to 50 ms for it.
- A request whose handler asks for its scope or its shutdown token makes each as a child of the server's, and `child_token` removes dead children from the parent's list under one mutex, so that cost grows with the requests in flight that asked (about 1.1 to 1.2 microseconds under the mutex at 1,000, measured with `benchmarks/concurrency` when every request made both). A request that asks for neither makes neither.
- A `RuntimeHandle` that outlives its tokio runtime panics when it sleeps, where one that outlives a native runtime still works, because the `async-io` reactor belongs to the process. Spawning through either ends cancelled.
- Each connection holds a scratch buffer of up to 64 KiB for the bridge from `futures_io` to hyper, besides hyper's own buffer, and a read is copied once.
- The hand-written concurrent protocols have loom models on their own code (`drain.rs`, `body.rs`, `pool.rs`, `lazy.rs`, `places.rs`, `unread.rs`; `scripts/check-loom.sh`). Hyper, sockets and the accept loop's race with shutdown are not modelled: the conformance table and the soak cover them.
- Four places select between two futures (`hyper/race.rs`, `RuntimeHandle::timeout`, the client's deadline-or-cancel poll, `Body::until`), and the conformance and SSE tests each have a `raw_write`.

## Open questions for the maintainer

None. HTTP/2 is decided (D1a).

## Consequences

Good:

- A handler is a plain async function of `(Request<Body>, RequestContext)` with no socket, tokio or hyper type; the same handler is served by the Lambda, Workers and wasi:http adapters.
- Disconnect, deadline and shutdown all end in one mechanism: closing the request scope.
- The native backend inherits the transport by implementing two socket types.

Drawbacks and risks:

- `turul-http` re-exports `http` and `bytes`, so a major version of either is a major version of `turul-http`.
- hyper's tokio `sync` dependency stays in every native build (allowlisted, turul-rt ADR-001).
- The tokio backend's `net` module and the native one must behave alike on edge cases (half-close, reset); the conformance table is the test of that.
- The pool and the graceful-shutdown tracker are ours, where `hyper-util` offers both: the price of keeping to turul-rt ADR-001's tokio rule. If HTTP/2 through `hyper/http2` lands (D1a), they can be replaced behind `Server` and `Client` without a contract change.
- HTTP/2 and proxy support are not built (D1a, D9).

## Confirmation

| Decision | Confirmed by |
| --- | --- |
| D3 | Unit tests per `Body` constructor; a producer panic fails the body and a failure racing a poll is never read as the end (`a_sender_dropped_by_a_panic_fails_the_body_and_any_other_drop_ends_it`, `a_failure_racing_a_poll_is_never_read_as_the_end_of_the_body`); back-pressure test (`send` blocks at capacity); `collect` stops at the limit; a body dropped by the consumer completes `closed()` |
| D4, D5 | Conformance: the request scope is cancelled on client disconnect (the checks of D5), on deadline and on shutdown grace; a task spawned in it is dropped each time; work outside the scope is not cancelled; a panic is answered `500` before the head and isolated after it; a handler cancelling its shutdown token stops nothing else |
| D6 | Every backend's sockets pass the same conformance table; `scripts/check-tokio.sh` shows tokio reached only through hyper, `sync` only; `two_runtimes.rs` shows a socket refused on another runtime |
| D1a, D1 | `scripts/check-tokio.sh` and `cargo deny` pass: tokio resolves with `sync` only outside `turul-rt-tokio`; `scripts/check-independence.sh` shows no backend under any feature |
| D7 | Graceful shutdown with a request in flight completes it; grace expiry cancels what is left (`shutdown_grace_expiry_cancels_what_is_left`); the listener is closed when `shutdown` returns (`shutdown_closes_the_listener`); the cap rejects the excess, leaves served connections alone and recovers (`connection_cap_rejects_the_excess_and_recovers`, `connection_cap_boundaries`); shutdown after a failed accept returns (`shutdown_after_a_failed_accept_returns`); a grace of zero (`shutdown_with_no_grace_cancels_at_once`); an accept that fails in passing (`an_accept_that_fails_in_passing_is_tried_again`) |
| D8 | Body: at the limit and one past, declared and streamed (`body_and_header_limits`); head size and field count: at the limit and one past (`head_size_limit_is_enforced_at_the_limit`, `head_field_limit_is_enforced_at_the_limit`); event: at the limit and one past (`format.rs`) |
| D9 | A closing response is read whole before the connection goes (`client_reads_the_whole_body_of_a_closing_response`); an idle connection to an authority not visited again is dropped (`an_idle_connection_to_an_authority_not_visited_again_is_dropped`); the pool reuses a connection (the server counts accepts), drops one the server closed, and honours the per-authority limit and the idle timeout; deadline and cancellation abort a stalled request |
| D10 | Spec fixtures for the encoder and decoder; a property test over chunk splits; one-byte fragments of a half-megabyte event decode in linear time, large events decode the same under any fragmentation, an unfinished line is cut at the limit however it is fragmented, and the default decoder is bounded (`format.rs`); keep-alive on a real timer (`an_idle_stream_sends_keep_alive_comments` on both backends; `Body::heartbeat` unit tests in `body.rs`); slow-client disconnect (`a_client_that_stops_reading_is_cut_off_and_sees_an_error_not_a_clean_end`) |
| D11 | The table runs on every backend and both flavours (`conformance.rs`) |
| D13 | The harness's tests: the `echo` request to `/rpc/stream`, and each malformed stream, fail the check that the loads are put through (`a_load_that_is_answered_with_an_error_fails`, `only_the_whole_stream_in_order_passes`); counts that do not agree fail the row (`test_verify.py`) |
| Dependencies | `cargo deny`, `scripts/check-tokio.sh`, `cargo +1.94 check`, wasm32 checks for the io-free parts of both crates |

Owners (one definition each; no wire or persisted artifact, so no schema digest applies):

| Concept | Owning symbol | Crate |
| --- | --- | --- |
| Message body | `Body`, `BodySender`, `BodyError` | `turul-http` |
| Server contract | `Handler`, `RequestContext`, `RequestId` | `turul-http` |
| Client contract | `HttpClient`, `SendOptions`, `HttpError` | `turul-http` |
| Limits | `Limits` | `turul-http` |
| I/O seam | `Listener`, `Connect` | `turul-rt-core` |
| URI connector | `Connector`, `TcpConnector` | `turul-http` |
| Native serving and client | `hyper::Server`, `hyper::Client` | `turul-http` (feature `hyper`) |
| Connection tracking and pooling | inside `hyper::Server` and `hyper::Client` | `turul-http` (feature `hyper`) |
| SSE format | `Event`, `Decoder` | `turul-sse` |
| SSE streams | `EventStream`, `EventSender` | `turul-sse` |
| Correct reply to a benchmark load | `turul_http_rpc::check` | `turul-http-rpc` |
| Transport conformance | `conformance::CHECKS` | `turul-http` (feature `conformance`) |
| Sockets | `net::TcpListener`, `net::TcpStream` | the `turul-rt` facade and each backend crate |

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-20 | Proposed. Reviewed by a separate Opus pass; request scope ownership, disconnect limits, shutdown signal, slow-client cut, pool rules, body limits, SSE decoder items and dependency checks corrected |
| 2026-12-20 | Opus review of the built code: the as-built shape and the known gaps are recorded; fixed in code: an accept no longer fails on a `set_nodelay` error, `Host` no longer carries credentials, IPv6 literals connect, the decoder dispatches CR-only streams at once and has a memory bound, and `EventStream` ends on shutdown. |
| 2026-12-20 | D1a: the maintainer decided that native is HTTP/1.1 until after the park; HTTP/2 is recorded as future work, as a tokio-free path or under `rt-tokio`, and is no longer an open question. |
| 2026-12-20 | Unsafe policy of turul-rt ADR-001 applied to driver 5. D5 records the expected behaviour for each way a client goes away, the rule that the transport cancels the request scope and nothing else, and the differences a caller can see between the backends; the disconnect checks (six, where there was one) and the Confirmation rows for D4, D5 and D11 follow. |
| 2026-12-20 | A handler panic is answered `500` while the head is unsent and isolated after it (D5); a handler gets a child of the shutdown token (D4); `Config::max_connections`, 1,024 by default (D7); the decoder scans each byte once and `Decoder::new` is bounded (D10). The two known gaps and the open question these close are removed. |
| 2026-12-20 | The decoder's limit is enforced per line and per event as each completes, so a stream is accepted or refused the same way however it is chunked; the cap's and the limit's defaults, rationale and edges are recorded (D7, D10); the producer-panic ending is recorded as a correctness issue to resolve before a framework adopts the transport, and the child token's pruning as an open scalability concern. |
| 2026-12-20 | A producer that panics fails its body (`BodyError::ProducerPanicked`), closing the correctness issue recorded above (D5). |
| 2026-12-20 | Independent review: `Server::failed` and `shutdown` read the accept result once (D7); a closing response is read whole (D9); a producer's failure racing a poll is not read as the end (D3); the pool prunes every authority on release and removes empty ones (D9, known gaps); D3 states the channel signature and `ProducerPanicked`; the decoder's memory bound is stated (D10). |
| 2026-12-21 | Moved from turul-rt at `adb72e0`: its ADR-003, renumbered ADR-001 here with decisions D1 to D11 unchanged, plus the HTTP contract section of its ADR-001 as "Ownership and rules". References to other ADRs now name turul-rt. |
| 2026-12-22 | D3: `Body::coalesce` added as an opt-in experiment. |
| 2026-12-22 | Amended with ADR-002: no backend features (D1); `Listener` and `Connect` in turul-rt's contract, which reverses I/O option A (D6); servers and clients are built by builders (D7, D9); one conformance transport over any sockets (D11). |
| 2026-12-22 | D5: a body that has already failed is answered `500`; a later failure ends the response unfinished. |
| 2026-12-22 | D3: `Body::coalesce` stays opt-in; it lengthens the longest gaps between events (p99 0.4 to 1.6 ms on tokio, doubled on native, saturated streams). |
| 2026-12-22 | The connection count and the pool are modules of their own (`drain.rs`, `pool.rs`); they and the body channel have loom models. |
| 2026-12-23 | D10: an event is one frame, bounded by `max_sse_event_bytes`, so a keep-alive or another sender's event cannot land inside it. |
| 2026-12-23 | D4, D5: the hyper server makes the request scope and shutdown token when first asked for, with the same cancellation behaviour; D7: one runtime timer a connection serves the header timeout and the request deadline. |
| 2026-12-23 | Reconciled with the code after review: D8 states what each limit bounds; D9 the retry and an already cancelled send; D10 the decoder's `Result`; stale gaps and confirmations removed. |
| 2026-12-23 | The open question on TLS (D6) is closed: staged until a consumer needs direct TLS. |
| 2026-12-24 | Proposed. Brought up to the code: ADR-003 built the `wasi:http` server and client and the browser `fetch` client, behind the features `wasi` and `fetch`. |
| 2026-12-24 | The maintainer asked for TLS and HTTP/2. TLS is built (D6, `turul_http::tls`), with `Connector::supports`. For HTTP/2 the maintainer ruled out depending on tokio or tokio-util, which leaves option 1 of D1a, a tokio-free implementation, to be evaluated. |
| 2026-12-24 | Approved by the maintainer: peer certificates reach the handler (D4) through `Acceptor` and `ConnectionInfo` (D6), ALPN protocols other than `http/1.1` are refused, and the conformance and server-sent event suites run over TLS. HTTP/2 moves to [ADR-004](./ADR-004-http2.md). |
| 2026-12-25 | D9: the retry rule restated (retried only when never submitted, past any number of stale connections; a possibly transmitted request is never replayed), with tests for several stale connections and for a deadline or cancellation during a retry. D3: `Body::limited` lets nothing follow its error, trailers among them. |
| 2026-12-25 | Accepted by the maintainer. |
| 2026-12-26 | D7, approved by the maintainer and set out in ADR-005 D7: the server drops a connection whose socket takes nothing for `Config::write_timeout` (30 s, provisional; `None` disables), and at shutdown drops one still in its TLS handshake. |
| 2026-12-26 | D4, approved by the maintainer: `RequestContext::task` spawns on the request's scope with a turul-rt `TaskClass`, cancelled as `spawn`'s tasks are. HTTP does not classify: the frameworks do. |
| 2026-12-27 | D4, D8 and D9, on the maintainer's instruction, as ADR-005 sets out: `RequestContext::reserve_stream`; optional limits on handlers, streaming responses and client connections, and a client connect timeout; `HttpError::Saturated` and `StreamsFull`; a zero timeout is refused at build. |
| 2026-12-27 | D12 added, on the maintainer's instruction: protocol and execution-provider independence, what a request's end does and does not reach in each environment, and what a framework does on this contract. No API, crate or dependency. |
| 2026-12-28 | D4: `RequestContext::spawn_blocking` delegates to the request's scope, approved by the maintainer. D5: what is not detected, and what bounds it, measured on native and tokio; two checks added, and a silent stream with an unread request body, even one sent in full, recorded as a known gap. |
| 2026-12-28 | D10, approved by the maintainer: `EventStream::response` and `EventReader` in `turul-sse`, behind `stream`. Additions; no existing API changes. |
| 2026-12-28 | D5: `Config::unread_body_timeout` bounds a request body left unread once the response has begun, and a dropped body is read away while its response streams; approved by the maintainer. |
| 2026-12-28 | D13 added, on the maintainer's instruction: what a benchmark row must show before it is evidence. Found after the `agent` study's streaming loads proved to have been answered with errors. No change to either library. |
| 2026-12-29 | D13, on the maintainer's instruction: a strict check of every reply apart from the measured runs, no request given up where a load waits for its replies, driver times cut to the loaded window, a Tokio setting the runtime does not report refused, and `workload_version` 3. Found by review: the check asked each load once and under load judged replies by status and length, and cancel times included an idle server. |
| 2026-12-29 | D13, approved by the maintainer: an application-optimised Tokio arm in the benchmark alone, using `turul_rt_tokio::block_in_place`, reported apart from Tokio's defaults and from settings only. |
| 2026-12-29 | D9: proxy support is built when a migration demonstrates the need, decided by the maintainer. D13 item 8: the warm-up outlasts connection retries and an over-answering row fails, after turul-rt traced a stall to the load's start. |
| 2026-12-30 | D13 item 8: the offered rate includes the harness's own requests, which at about 19,000 a second were more than the allowance and failed healthy rows. |
| 2026-12-30 | The pool sweeps every authority once in as many releases as it held connections, in place of on each release, which cost time in proportion to them under one lock. |
| 2026-12-29 | D5: `request_timeout` is off by default, decided by the maintainer. Agent work often runs past 30 s before it has a response to return. A server that wants a bound on a hung handler sets one; with none, the handler holds its connection until the client leaves or the server shuts down. The timeouts on stalled and idle connections are unchanged. |
