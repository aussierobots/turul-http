# ADR traceability

ADR-001's rows began as the transport rows of turul-rt's audit of 2026-12-20; ADR-002's and ADR-003's follow them. They were read against the code on 2026-12-31. ADR-001 and ADR-002 are Accepted and ADR-003 Proposed. Status words: **Verified** (a test fails if the behaviour breaks, on every backend that implements it), **Partial** (some of it is tested, or on one backend), **Unverified** (required, nothing checks it), **Deferred** (nothing is claimed). Backend columns: ✓ the test runs on that backend; `–` not applicable; `no` no test on that backend.

## Ownership and rules (ADR-001)

| Ref | Expected behaviour | Tests | Native | Tokio | Status | Gap |
| --- | --- | --- | --- | --- | --- | --- |
| Driver 1a | No turul public interface exposes a tokio type | none by tool; read by hand | – | – | **Unverified** | No public-API report (`cargo public-api`, rustdoc JSON) is run, though the Confirmation table lists one |
| Driver 1b | No tokio `rt`, `time`, `net`, `process`, `fs`, `io-util` from either library | `scripts/check-tokio.sh` (with self-test), `check-independence.sh` | ✓ | ✓ (only `turul-rt-tokio` enables more) | **Verified** | The empty `default` feature is not in the criterion's text |
| Driver 1c | tokio only through allowlisted crates, `sync` only | `cargo deny`, `check-tokio.sh`, `check-independence.sh` (dependency trees, source scan) | ✓ | ✓ | **Verified** | |
| Unsafe | Safe Rust only; exception by ADR | `check-lints.sh`, `audit-unsafe.sh`, the compiler (`forbid`) | ✓ | ✓ | **Verified** | Dependencies contain unsafe code; they are inventoried, not judged |
| HTTP contract | `Handler`, `HttpClient`, `Body` (http-body 1, demand-driven) | `body.rs`, conformance (`back_pressure_reaches_the_producer`, `streaming_echo_larger_than_the_channel`) | ✓ | ✓ | **Verified** | Conformance runs on the hyper adapter only |
| HTTP rule 1 | Parsing, TLS, crypto from maintained crates | dependency list | – | – | **Partial** | TLS: `rustls`, **Verified** (`tests/tls.rs`) |
| HTTP rule 2 | Limits enforced in `turul-http`, the same on every host | `body_and_header_limits`, `head_field_limit_is_enforced_at_the_limit`, `head_size_limit_is_enforced_at_the_limit`; `format.rs` event limit | ✓ | ✓ | **Partial** | One host |
| HTTP rule 3 | The decoder reads the chunks of any response body, POST included; no `EventSource` | `format.rs` (property: any split decodes alike); `stream::a_post_request_is_answered_with_an_event_stream` | ✓ | ✓ | **Verified** | The POST test was missing until this audit (D9) |
| HTTP rule 4 | Bounded send buffer; a slow client is disconnected after a grace | `a_client_that_stops_reading_is_cut_off_and_sees_an_error_not_a_clean_end` | ✓ | ✓ | **Verified** | |
| HTTP rule 5 | Terminology and ownership | documentation; no protocol type in the library sources (`check-independence.sh`) | – | – | **Verified** (mechanical part) | |
| HTTP rule 6 | Host stream-duration cap; end before it | none | – | – | **Deferred** | `HostCapabilities` (turul-rt ADR-004) |
| HTTP rule 7 | CORS and browser credentials | none | – | – | **Deferred** | |
| HTTP rule 8 | axum usable, never required | none | – | – | **Deferred** | |
| HTTP table | Native: hyper 1, HTTP/1.1, TLS; Lambda, Workers, wasi, browser adapters | HTTP/1.1 via conformance | ✓ | ✓ | HTTP/1.1: **Verified**; HTTP/2, Lambda, Workers: **Deferred**; `wasi` and `fetch`: below | ADR-001's table presents rustls and `HostCapabilities` without a staging mark |
| Dependency criteria 1–5 | API report; runtime-free; restricted; feature isolation; behaviour | see Drivers 1a to 1c | | | 2, 3: **Verified**; 1: **Unverified**; 4: **Partial** (some combinations of `turul-http` and `turul-sse`); 5: **Deferred** | |
| Cross: shutdown order | Stop accepting, close request scopes, flush SSE, cancel after grace | `graceful_shutdown_completes_requests_in_flight`, `shutdown_grace_expiry_cancels_what_is_left`, `shutdown_ends_watching_streams`, `shutdown_closes_the_listener`, `stream::shutdown_ends_a_stream_cleanly` | ✓ | ✓ | **Verified** | |
| Cross: memory bounds | Every queue, channel, buffer, map has a limit and a stated overflow | bounded: body and SSE channels, decoder (1 MiB by default), head and body, connections (1,024 by default); soak resident memory flat | ✓ | ✓ | **Partial** | Per-connection scratch buffer; the runtime's task queues are unbounded (only reservations are counted); the pool's keys are removed only at releases |
| Cross: DNS | Never blocks a worker | `a_host_name_resolves_and_connects` (turul-rt, native); `client.rs` `a_host_name_is_resolved` | ✓ | ✓ | **Partial** | That resolution is off the workers, and that lookups are bounded (64 at once by default, each on its own thread), are the runtime's tests, not these |
| Confirmation: cross-host streaming | Chunk splitting, slow consumer, disconnect, mid-stream cancel, event size, duration cap | `format.rs`, `stream.rs`, HTTP conformance | ✓ | ✓ | **Partial** | One adapter; no duration-cap test |
| Confirmation: backend conformance | All backends pass | conformance on both | ✓ | ✓ | **Verified** | |

## Decisions (ADR-001 D1 to D11)

| Ref | Expected behaviour | Tests | Native | Tokio | Status | Gap |
| --- | --- | --- | --- | --- | --- | --- |
| D1 | `turul-http` has no hyper or socket by default; `hyper` adds the adapters; no `hyper-util`, no `h2`; safe Rust | `check-independence.sh` (no hyper without the feature), `check-tokio.sh`, `cargo deny`, wasm32 gates for the io-free parts | ✓ | ✓ | **Verified** | |
| D1a | HTTP/2 is future work | none | – | – | **Deferred** (decided) | |
| D2 | `http` types, re-exported | compile | – | – | **Verified** by build | |
| D3 | `Body`: three constructors; capacity counts frames; back-pressure; `closed()`; `collect(limit)`, `limited`; trailers; `BodyError`; a failure is never read as the end; `coalesce` opt-in | `body.rs` (24); loom `body::model` (3); `back_pressure_reaches_the_producer`; `disconnect_*`; `client.rs` `trailers_cross_a_connection` | ✓ | ✓ | **Verified** |  |
| D4 | `RequestContext`: request id, spawn on the request scope, `cancelled()`, `shutdown()`, deadline, remote address | `a_request_context_spawns_on_its_scope_and_sees_cancellation`, `stream_producer_outlives_the_handler`, `disconnect_cancels_the_request`, `deadline_answers_503`, `shutdown_ends_watching_streams`, `a_handler_cannot_cancel_the_servers_shutdown`, the `peer` route of the conformance handler; ids: `a_server_answers_each_request_with_a_distinct_id`; a context kept past its request: `a_context_kept_past_its_request_is_cancelled`, loom `lazy::model` | ✓ | ✓ (ids: tokio only) | **Verified** | |
| D5 | The request scope is cancelled when the handler future and the body are both dropped, at the deadline, or when the grace expires; the half-close rule; what is not detected; panics; a body already failed is answered `500` | the checks below, `a_body_already_failed_is_answered_500` | ✓ | ✓ | see rows below | |
| D5 before dispatch | No handler starts for a client that sends nothing or part of a head | `disconnect_before_dispatch` (asserts `started == 0`) | ✓ | ✓ | **Verified** | |
| D5 handler panic | `500` while the head is unsent (panic in the call, on first poll, after yielding); what the handler owned is dropped and its request scope cancelled; the server carries on | `handler_panic_answers_500_and_the_server_keeps_serving` | ✓ | ✓ | **Verified** | |
| D5 panic after the head | The head stays 200, the body does not end as a completed one, another client's connection and new connections are unaffected; a panicking producer task fails its body | `panic_after_the_head_is_sent_ends_only_that_connection` | ✓ | ✓ | **Verified** | The body-panic half passes with and without the adapter's own handling, because the task wrapper already contained it: a regression guard. The producer-panic half failed first (the body ended as complete) and now passes, with `a_sender_dropped_by_a_panic_fails_the_body_and_any_other_drop_ends_it` |
| D5 request and close together | Handler may or may not start; if it starts it is dropped | `request_and_close_arrive_together` | ✓ | ✓ | **Verified** | Both outcomes are legal by hyper's code; a test cannot force either (D1) |
| D5 during handler | Handler dropped; neighbours unaffected | `disconnect_during_handler` | ✓ | ✓ | **Verified** | Half of each wave stays connected while the other half leaves |
| D5 during request body | Truncated body never read as complete | `disconnect_during_request_body` | ✓ | ✓ | **Verified** | |
| D5 during response stream | Producer ends, stream stops growing | `disconnect_during_response_stream` | ✓ | ✓ | **Verified** | The producer ends because `send` fails, not because the scope cancels (D3) |
| D5 scope tasks | Tasks on the request scope drop with the client | `disconnect_cancels_the_request` | ✓ | ✓ | **Verified** | Killed by the mutation of D3 |
| D5 outside the scope | Work started with `RuntimeHandle::spawn` is not cancelled | `disconnect_leaves_work_outside_the_request_running` (the work's tick count keeps advancing after the disconnect) | ✓ | ✓ | **Verified** | |
| D5 deadline | `503` and the handler dropped | `deadline_answers_503` | ✓ | ✓ | **Verified** | |
| D5 unread body, handler running | The deadline ends a request whose client left with its body unread, kept or dropped | `unread_body_disconnect_ends_at_the_deadline`; failed with `request_timeout: None` | ✓ | ✓ | **Verified** | |
| D5 unread body, writing stream | A following write finds the client gone | `unread_body_disconnect_ends_a_writing_stream`; failed with the heartbeat removed | ✓ | ✓ | **Verified** | |
| D5 unread body, silent stream | `unread_body_timeout`: a held body ends the connection and frees its places, keep-alives are not progress; a read, waited-for, dropped or absent body is left alone; `None`; the default and zero | `unread.rs` (native and tokio, plain and TLS), each part broken once; loom `unread.rs` for a drop racing the connection | ✓ | ✓ | **Verified** | A chunked body taken short of its end counts as unread |
| D5 pipelined request | Not detected until the handler or deadline ends the request | none | – | – | **Unverified** | |
| D6 | `Listener` (turul-rt's), `Acceptor`, `Connector` over `futures_io`, `TcpConnector`, TLS (`tls::{TlsListener, TlsConnector}`), ALPN refusal | conformance in the clear and over TLS; `two_runtimes.rs`, `tls.rs` (mTLS, wrong name, untrusted, stalled handshake) | ✓ | ✓ | **Verified** |
| D7 | One accept loop; per-request child scope; accept errors retried; `shutdown(grace)`; a cap on connections | `graceful_shutdown_completes_requests_in_flight`, `shutdown_grace_expiry_cancels_what_is_left`, `shutdown_with_no_grace_cancels_at_once`, `an_accept_that_fails_in_passing_is_tried_again`, `shutdown_ends_watching_streams`, `shutdown_closes_the_listener`, `stalls.rs` (write timeout, and shutdown with a TLS handshake under way), `many_concurrent_connections`, `connection_cap_*`, `shutdown_after_a_failed_accept_returns`, loom `drain::model` | ✓ | ✓ | **Verified** | The descriptor-limit errors are not provoked |
| D8 | Limits | `body_and_header_limits`, `head_field_limit_is_enforced_at_the_limit`, `head_size_limit_is_enforced_at_the_limit`; `body.rs`; `format.rs` | ✓ | ✓ | **Verified** | |
| D9 | Client: pool keyed by scheme, host and port; reuse only when open; per-authority limit and idle timeout; retry only an unsent request; deadline and cancel; `HttpError` kinds | conformance `pool_reuses_connections`, `client_deadline_and_cancel`; `client.rs` (retry: `a_request_a_dead_pooled_connection_hands_back_is_sent_once`; several stale: `a_request_passes_over_every_dead_pooled_connection_and_arrives_once`; during a retry: `a_deadline_or_cancel_ends_a_retry_and_nothing_is_replayed`; a send already cancelled or expired: `a_send_already_cancelled_or_expired_sends_nothing`); `a_response_cut_short_fails_the_body_with_its_source`; loom `pool::model` | ✓ | ✓ | **Verified** | |
| D10 | Encoder; decoder (splits, BOM, CR/LF/CRLF, limits); `EventStream` keep-alive, slow-client cut, shutdown end, `closed()` | `format.rs` (property tests), `stream.rs` (on each backend) | ✓ | ✓ | **Verified** | Keep-alive is timed on a real clock; the linear-time check is a wall-clock bound |
| D4 | `spawn_blocking`: a waiting job dropped with its request, a started one runs on | `blocking.rs` (native and tokio) | ✓ | ✓ | **Verified** | |
| D10 | `EventStream::response`; `EventReader`: order, ids and `retry`, a failed body and a decoder limit as errors, a wait given up, backpressure, a dropped reader | `reader.rs` (on the backend `TURUL_BACKEND` names), the examples' tests | ✓ | ✓ | **Verified** | |
| D11 | One conformance table on every backend | `conformance.rs` (every check, every backend, both flavours) | ✓ | ✓ | **Verified** | |

### D12, execution, providers and frameworks

| Clause | Test | State |
| --- | --- | --- |
| No protocol named | `check-independence.sh` | **Verified** |
| A classed task ends with its request, with and without a computing worker | `disconnect_cancels_the_request` | **Verified** |
| Work outside the scope is not cancelled | `disconnect_leaves_work_outside_the_request_running` | **Verified** |
| A computing or queued task stops only at its next await | none here; the runtime's | **Unverified** |
| Providers behind a handler; a framework on the contract | none here. turul-a2a has run its server on these crates for measurement (turul-rt's `a2a-integration` record); no migration is verified | **Unverified** |
| By environment | `check-wasm.sh`, ADR-003's rows below | **Partial** |

## Preludes, builders, sockets and selection (ADR-002)

| Ref | Expected behaviour | Tests | Native | Tokio | Status | Gap |
| --- | --- | --- | --- | --- | --- | --- |
| D1 public surface | One public HTTP crate with no backend feature; `turul-sse` separate and runtime-free without `stream` | `check-independence.sh`, wasm32 gates | ✓ | ✓ | **Verified** | |
| D2 prelude names | The listed names, the same under every feature set, none colliding with `turul_rt::prelude` | `tests/prelude.rs` (built with no features and with all) | ✓ | ✓ | **Verified** | The test names each item; nothing fails if an item is added to the prelude and not to the ADR |
| D3 `Listener` | turul-rt's, re-exported, naming its runtime | `two_runtimes.rs` | ✓ | ✓ | **Verified** | |
| D3 `TcpConnector` | Plain TCP over any `Connect`; host and port from the URI, 80 by default, brackets stripped | conformance, `client.rs`, `io::tests` | ✓ | ✓ | **Verified** | |
| D4 builders | Required parts enforced by type; settings default; runtime from the sockets; a disagreement or neither refused | `two_runtimes.rs` (disagreement), `a_client_that_nothing_names_a_runtime_for_is_refused`, every example (inferred) | ✓ | ✓ | **Verified** | The server's "neither says" case shares the rule and has no test of its own |
| D5 applications | Examples and harnesses select and name no backend | `check-independence.sh` | – | – | **Verified** | |
| D5 frameworks | A framework takes a listener and a connector and binds nothing | none here: no framework migration is verified | – | – | **Unverified** | |
| D6 from turul-rt | `Listener` and `Connect` with `runtime()`; the facade's sockets; counts under every feature set | conformance, `two_runtimes.rs`, the RPC harness | ✓ | ✓ | **Verified** | |
| D7 publication | Both crates package, pass their tests unpacked and serve an application; `turul-sse` alone brings no runtime | `check-package.sh` | ✓ | ✓ | **Verified** | |
| D3 stopped runtime | A client of a server whose runtime has gone gets an error, not a wait | `a_client_of_a_server_whose_runtime_has_gone_is_told` | ✓ | ✓ | **Verified** | A server holding sockets of another stopped runtime cannot be built |
| D8 direction | The dependency edges as drawn; turul-rt never depends on these crates | `check-independence.sh` (this side) | – | – | **Partial** | turul-rt's side is its own gate |

## Host adapters (ADR-003)

`scripts/check-wasm.sh` runs these: `examples/wasi-http-server` and `tests/probe/wasi.rs` under `wasmtime serve`, and `tests/fetch.rs` in a headless browser.

| Ref | Expected behaviour | Checked by | Status |
| --- | --- | --- | --- |
| D1 features | `fetch` and `wasi`, naming no backend | `check-independence.sh` | **Verified** |
| D2, `fetch` | Response read as it arrives; deadline; a dropped body aborts; refused connection | `tests/fetch.rs`, with cancel and trailers not crossing | **Partial**: a body limit and a worker scope not run |
| D2, D3, `wasi` | Serve and call, a streamed response, call deadline | `check-wasm.sh`, with trailers both ways and `SendOptions::cancel` | **Partial**: a long streamed body sent or read by `WasiClient` not run |
| D4, D5 | Request limits, timeout, a departed client | `check-wasm.sh`: 413, 503, a timeout releasing a task, an endless and a silent stream ending | **Partial**: a failure after the head not run |
| D6, D7 | One `wstd`; `anyhow` only under it | `ci-gates.sh` (one wstd), `cargo deny` | **Verified** |
| Confirmation | Client and conformance checks reused on a host, or listed as impossible there | none | **Not done** |

## ADR-005, admission limits (Proposed)

Each on native and Tokio through the public API, `tests/limits.rs` unless named.

| Clause | Contract | Test | State |
| --- | --- | --- | --- |
| D1 | `max_connections` | `connection_cap_*` | **Verified** |
| D2 | `max_handlers`: `503` without the handler; place back at the head, a panic, a disconnect, the deadline | `handlers_are_limited_and_their_places_come_back`, `a_handlers_place_comes_back_after_a_panic_and_a_disconnect` | **Verified** |
| D3 | `reserve_stream`; unreserved `503`; whole bodies take none; place back when the client leaves, a body fails, a handler panics, the request is over | `streaming_responses_are_limited_and_their_places_come_back`, `a_streams_place_comes_back_however_the_stream_ends`, loom `places::model` | **Partial**: release at shutdown not asserted |
| D4, D7 | Handshake under `header_read_timeout`; stalled writes | `tls.rs`, `stalls.rs` | **Partial**: that the timeout closes a stalled handshake is not asserted |
| D5 | Per authority and in all; fails at once; an idle connection makes way; an expired one frees its place | `a_client_holds_no_more_connections_than_its_limit_for_an_authority`, `a_client_closes_an_idle_connection_to_make_way`, `an_expired_connection_leaves_its_place_free`, loom `places::model` | **Verified** |
| D6 | `connect_timeout`; a cancelled or expired connect frees its place | `a_connect_that_never_completes_gives_its_place_back` | **Verified** |
| Validation | A zero timeout is refused | `a_timeout_of_no_time_is_refused` | **Verified** |

## Unverified or deferred

Unverified: public-API independence by tool; the undetected-disconnect cases; a framework taking its sockets from an application (ADR-002).
Deferred: HTTP/2, CORS, host stream-duration caps, the Lambda and Workers hosts.
