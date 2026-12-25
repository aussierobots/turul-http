# ADR-005: Admission limits for the native server and client

| Field | Value |
| --- | --- |
| Status | Proposed (2026-12-26). Design only: nothing here is built |
| Date | 2026-12-26 |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-005-admission-limits.md` |
| Scope | What the hyper server and client admit: connections, active handlers, streaming responses, TLS handshakes and outbound connections |
| Amends, if accepted | ADR-001 D4 (`reserve_stream`), D6 (`Acceptor::accept`), D7 (server) and D9 (client) |

## Context

The maintainer asks for configurable admission limits, set through the existing `Config`, `ClientConfig` and builders. `turul-http` owns HTTP, TLS, pool and body limits; turul-rt owns tasks, scopes, blocking work and DNS lookups; A2A and MCP quotas stay in the frameworks. No limit is held twice.

### What the code does today

Read at `de80308`.

| Question | Answer |
| --- | --- |
| Server connections | `Config::max_connections`, 1,024. The accept loop accepts and then closes at once any connection over it, so the client sees a close, not a status. A connection counts until its task ends |
| Client connections | `ClientConfig::max_idle_per_authority`, 8, bounds **idle** connections only. **Nothing bounds connections that are connecting or in use**, and nothing bounds authorities |
| Handlers and streams | No limit of their own. An HTTP/1.1 connection has one request in flight (hyper's dispatcher holds one service future), so where `max_connections` is set, both are at most that |
| TLS handshake, server | Not in `accept()`. `TlsListener::accept` returns when the TCP connection is made and the handshake runs at the connection's first read, on its own task. A slow peer delays no other accept (`tests/tls.rs`) |
| TLS handshake timeout, server | None of its own. `header_read_timeout`, 30 s, covers the handshake and the first request head together, and also each wait between requests. With `None`, a handshake can take for ever |
| Connect and handshake, client | Inside `Connector::connect`, bounded only by the request's `deadline` or `cancel`. Neither is set by default, so a connect can wait for ever |
| Another `Acceptor` | Nothing says `accept` must not wait on its peer. One that handshakes inside it would stall every other accept, since the loop is sequential |

### Found while reading, and not fixed here

| Finding | How it was found |
| --- | --- |
| The server has no write timeout. Only a body whose producer fails it drops its connection, so a peer that stops reading any other response holds its connection until it gives up or shutdown ends: 1,024 such peers fill the server | By reading. Not reproduced |
| A peer that connects to a TLS server and sends nothing makes `shutdown` take its whole grace: closing flushes first, and the flush waits on the handshake (`ServerStream::poll_flush`), while the header timer is no longer polled | By reading. Not reproduced |
| `Config.limits.max_frame_bytes` and `max_sse_event_bytes`, and the same two in `ClientConfig`, do nothing in the hyper server and client. A channel body takes its frame limit from `Body::channel`, and an event stream its event limit from its own configuration. ADR-001 D8 does not say so | By search |

### Internal tasks

Every task the crates spawn for themselves. `RequestContext::spawn` is the handler's own, the feature-gated conformance suite is left out, and `turul-sse` spawns none.

| Where | Task |
| --- | --- |
| `hyper/server.rs`, start | The accept loop, on the server's scope |
| `hyper/server.rs`, accept | One per connection, on the server's scope |
| `hyper/server.rs`, after a handler returns a channel body | Drops the connection when the producer fails the body, on the request's scope. Cleanup of an accepted request depends on it |
| `hyper/client.rs` | One per connection, driving it; detached |
| `wasi/server.rs` | Reads the request body, on the request's scope |
| `wasi/client.rs`, two | Writes the request body; reads the response body |
| `fetch/mod.rs` | Reads the response body |

turul-rt states that the task limit it will propose counts only work that reserves a place first: `spawn` stays uncounted and cannot fail, so none of these changes. Were a spawn ever refused, two things would break. The connection's failure watcher would be lost, and with it the cleanup. And any task holding a `BodySender`, a handler's producers included, would drop it, which **ends the body as a finished one**: a truncated request or response would look complete. A runtime limit that can refuse a spawn therefore needs this ADR revisited.

## Decision drivers

1. A limit refuses before work is done, or says what was done.
2. Cancelling and asking for status must still be possible when a limit is full.
3. No default changes. A new limit is off until it is set.
4. Nothing is added that a limit already held elsewhere gives.

## Decision outcome

Proposed. Every new limit is an `Option`, `None` by default, and `Some(0)` admits none.

| | Setting | Default | At the limit |
| --- | --- | --- | --- |
| D1 Server connections | `Config::max_connections`, as it is | 1,024 | Accepted and closed at once |
| D2 Active handlers | none | — | — |
| D3 Streaming responses | `Config::max_streams`, new | `None` | Refused with `503` |
| D4 TLS handshakes | none of their own; `header_read_timeout` | 30 s | The connection is closed |
| D5 Outbound connections | `ClientConfig::max_connections_per_authority`, new | `None` | The send fails at once |
| D6 Connecting | `ClientConfig::connect_timeout`, new | `None` | The send fails |

### D1. Server connections

Unchanged. Connections in a TLS handshake count. When each place is released is in the table below.

### D2. No handler limit

`max_connections` already bounds handlers running at once. A lower figure would do something only where many connections are idle between requests and few handlers should run together, and it would refuse by arrival order: it cannot tell a cancel from a new task, since a JSON-RPC method is in the body and HTTP does not read it. Which work to refuse is the framework's quota.

### D3. Streaming responses

A streaming response is one whose body has no exact size when the head is ready. A request holds at most one place, from the moment it is granted until its response body is dropped.

- A handler asks **before it acts**: `RequestContext::reserve_stream()` returns an error when the limit is full, and the handler answers as its protocol says, having done nothing. With no limit set, or on a host that keeps none, it succeeds.
- The server holds the place, not the context: it is released when the request ends, however many clones of the context live on. A second call takes no second place. A call after the request is over fails and takes nothing.
- A handler that returns a streaming body without asking is given a place then. If none is left, the server answers `503` without `Retry-After` and drops the body, so its producer sees the consumer gone, and the request's scope is cancelled. **What the handler already did stays done**: the client sees `503` for a request that may have created a task, and a client that retries it may create another. Asking first is the only way to avoid that.
- A place reserved for a response that is not streaming is released when the handler returns.

The limit leaves short requests alone. It is how a server keeps streams from taking every connection.

A place is only as free as its connection. A close is seen while hyper is reading or writing; it is missed where ADR-001 D5 says (a pipelined request already buffered, a request body the handler has not read) and where the handler dropped a large unread body. A peer that vanishes is found only when a write fails, which `Body::heartbeat` brings about on a quiet stream. **A live peer that has stopped reading is not bounded**: hyper stops polling the body, so neither heartbeat nor `Body::until` runs. Its place is held until the producer fails the body, as `EventStream` does when a later send waits past `send_grace`, or until shutdown.

### D4. TLS handshakes

No count limit. Handshakes under way are connections, so `max_connections` bounds them. A second, smaller limit would make new handshakes wait behind stalled ones, and a new connection carrying a cancel would wait with them.

The time limit is `header_read_timeout`, and this ADR makes that a contract: it covers the handshake and the first head together. It is one setting with two other effects: it also closes an idle keep-alive connection, so shortening it to bound handshakes shortens that, and `None` leaves a handshake unbounded. `Acceptor::accept` **must not wait on the peer**; its documentation says so.

### D5. Outbound connections

The limit counts connecting, in use and idle connections of one scheme, host and port. An idle connection is reused before a new one is counted. A send that would need one more fails at once with `HttpError::Saturated`. It does not queue: with long streams holding every place a queued send would wait for ever.

The place belongs to the connection as the client holds it, and is released when the client gives it up, not when its socket has closed. So an expired or dead connection that `checkout` discards, a request retried because a dead connection handed it back unsent, and a send that follows a cancelled one all find the place free. A socket may outlive its place by as long as its task takes to end.

There is no limit across authorities: the application chooses which it calls.

### D6. Connecting

`connect_timeout` bounds connecting, TLS included, apart from the request's `deadline`. It stops a connect that no one bounded from holding its place for ever. Its failing is `HttpError::Connect` with kind `TimedOut`.

## When a place is released

| | Connection (D1, D4) | Stream (D3) | Outbound connection (D5, D6) |
| --- | --- | --- | --- |
| Completion | The connection closes | The response body ends or is dropped | The client discards it: not reusable, over the idle limit, expired or found dead. While idle it counts |
| Handler or producer panic | A handler's is answered `500` and the connection stays. A panic in the connection's task ends it | Released | A connect that panics releases it with its future |
| The peer disconnects | When hyper reads the close or a write fails | With the connection | At the next checkout or eviction |
| Cancellation or deadline | Ends the request, not the connection. A handshake ends at failure, timeout or close | Released if the request ends before the head | The connect or request is dropped, and the place with it |
| Shutdown | Closes when idle or answered; at latest when the grace ends | As the connection; a stream that watches `shutdown` ends at once | No shutdown: dropping the client releases idle places, and ones in use when they end |

## Cancel and status requests when a limit is full

| Full | Do they get through? |
| --- | --- |
| `max_streams` | Yes, when answered with a body of known size. A cancel answered as a stream is refused like any other, after it has taken effect unless the handler asked first, and a status request that resubscribes is a stream. Frameworks must answer control with a whole body |
| `max_connections_per_authority`, client | Through a second `Client` kept for control, which has its own pool and count |
| `max_connections`, server | On a connection already open and between requests, yes; by default such a connection lasts 30 s idle. **A new connection is closed**, and HTTP cannot tell at accept what it will ask |

The last is true today. With `max_streams` well under `max_connections`, streams alone cannot fill the server, but idle and slow connections still can: it is headroom, not a guarantee. An application that needs a guarantee serves control on a second listener with its own `Server` and limits, which takes no change here.

## Considered and not chosen

- **A predicate on the request head** to choose what is a stream or a control request: an MCP client asks for `text/event-stream` on calls that may answer with JSON, and a JSON-RPC method is in the body.
- **Refusing streams only after the handler**: simpler, and every refusal would follow the handler's side effects.
- **Queueing sends at the client's limit**, bounded by the deadline: unbounded without one, and a cancel queues behind the streams it should end.
- **A handshake count limit**: D4.
- **A per-request flag to pass the client's limit**: a second `Client` does the same with no new API.
- **Moving the failure watcher into the connection's task**, so that a task limit could not refuse it: the limit turul-rt describes does not refuse spawns, so there is no reason to.

## Consequences

- With nothing set, behaviour is as it is now.
- `Config` and `ClientConfig` gain fields and `HttpError` a variant. A caller that names every field or matches every variant must change.
- The stream count and the client's per-authority count are new concurrent protocols: each needs a loom model on the code itself, a reservation racing the request's end among them. If `turul-rt-core` gains a semaphore with owned permits, which turul-rt is proposing, both use it instead.
- The `fetch` and `wasi:http` hosts own their connections. These limits are the hyper server's and client's.

## Open for the maintainer

1. Is D2 right, or is a handler limit wanted with an exemption the application supplies on the request head?
2. Should a send at the client's limit fail, as here, or wait until its deadline?
3. Should `max_streams` have a default? None is proposed, since no default changes; out of the box, 1,024 streams still fill a server.
4. Is a write-stall timeout wanted: `Config::write_timeout`, `None`, closing a connection whose write makes no progress for that long? Without it neither `max_connections` nor `max_streams` is safe against a peer that stops reading.
5. An unreserved stream over the limit: refuse with `503`, as here, or let it through and count only what asked?

## Confirmation

When built, each through the public API on both backends:

- D3: a reservation refused before any side effect; an unreserved stream refused with `503` and its producer told; the place released after completion, a failed body, a handler panic, a client leaving and shutdown; a context kept past its request holds nothing; a short request served while streams are full.
- D4: a peer that stalls its handshake is closed at `header_read_timeout` and delays no other.
- D5: connecting and in-use connections counted; the send over the limit fails at once; at a limit of one, a send after an expired, closed or cancelled connection succeeds.
- D6: a connect that never completes ends and releases its place.

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-26 | Proposed. |
