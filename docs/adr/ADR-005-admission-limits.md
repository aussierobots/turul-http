# ADR-005: Admission limits for the native server and client

| Field | Value |
| --- | --- |
| Status | Proposed (2026-12-26). D2 to D7 and D9 are built, with the maintainer's approval, and so is the fix for a silent TLS peer |
| Date | 2026-12-26 |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-005-admission-limits.md` |
| Scope | What the hyper server and client admit: connections, active handlers, streaming responses, TLS handshakes and outbound connections; and how long a server's write may stall |
| Amends, if accepted | ADR-001 D4 (`reserve_stream`), D6 (`Acceptor::accept`), D7 (server), D8 (limits) and D9 (client) |

## Context

The maintainer asks for configurable admission limits, set through the existing `Config`, `ClientConfig` and builders. `turul-http` owns HTTP, TLS, pool and body limits; turul-rt owns tasks, scopes, blocking work and DNS lookups; A2A and MCP quotas stay in the frameworks. No limit is held twice.

### What the code did when this was proposed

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
| The server had no write timeout: a peer that stopped reading held its connection until it gave up or shutdown ended, so 1,024 such peers filled the server | Reproduced on native, then fixed by D7 (`tests/stalls.rs`) |
| A peer that connected to a TLS server and sent nothing made `shutdown` take its whole grace, since closing flushes first and the flush waits on the handshake. It was a defect against ADR-001 D7 | Reproduced on native (3.001 s of 3 s), then fixed: at shutdown a connection still in its handshake is dropped (`tests/stalls.rs`) |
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

turul-rt's task limit counts only work that reserves a place first: `spawn` stays uncounted and cannot fail, so none of these changes. Were a spawn ever refused, two things would break. The connection's failure watcher would be lost, and with it the cleanup. And any task holding a `BodySender`, a handler's producers included, would drop it, which **ends the body as a finished one**: a truncated request or response would look complete. A runtime limit that can refuse a spawn therefore needs this ADR revisited.

## Decision drivers

1. A limit refuses before work is done, or says what was done.
2. Cancelling and asking for status must still be possible when a limit is full.
3. No default changes but D7's: a new admission limit is off until it is set.
4. Nothing is added that a limit already held elsewhere gives.

## Decision outcome

Proposed. Every new admission limit is an `Option`, `None` by default, and `Some(0)` admits none.

| | Setting | Default | At the limit |
| --- | --- | --- | --- |
| D1 Server connections | `Config::max_connections`, as it is | 1,024 | Accepted and closed at once |
| D2 Active handlers | `Config::max_handlers`, new, optional | `None` | Refused with `503` before the handler |
| D3 Streaming responses | `Config::max_streams`, new | `None` | Refused with `503` |
| D4 TLS handshakes | none of their own; `header_read_timeout` | 30 s | The connection is closed |
| D5 Outbound connections | `ClientConfig::max_connections_per_authority` and `max_connections`, new | `None` | The send fails at once; at the total, after closing an idle connection if there is one |
| D6 Connecting | `ClientConfig::connect_timeout`, new | `None` | The send fails |
| D7 Stalled writes | `Config::write_timeout` | 30 s, provisional; `None` disables | The connection is closed |
| D9 Unread request bodies | `Config::unread_body_timeout`, new | 30 s, provisional; `None` disables | The connection is closed |

### D1. Server connections

Unchanged. Connections in a TLS handshake count. When each place is released is in the table below; a handler's (D2) is under D2.

### D2. Active handlers

Optional and off. A handler holds a place from dispatch until it returns its response head; a streaming body holds none. Over the limit the server answers `503` without calling the handler, so nothing has happened. A client cannot tell that from the `503` alone: the request deadline and D3 answer it too, after the handler has run, so it is not safe to retry on the status. The place is released when the handler returns or panics, or its request ends first: a disconnect, a deadline or shutdown.

It does something `max_connections` does not only where many connections are idle between requests and few handlers should run together. Its cost is that it refuses by arrival order. A JSON-RPC method is in the body, which HTTP does not read, so **a full limit refuses cancel and status requests too**, and a framework's quota, which runs inside the handler, cannot undo that. A blocking send that waits for its task holds a place while the cancel that would end it is refused, until `request_timeout` where one is set, which by default none is. An application that sets this limit and needs control serves it on a second listener with its own `Server`.

### D3. Streaming responses

A streaming response is one whose body has no exact size when the head is ready. A request holds at most one place, from the moment it is granted until its response body is dropped.

- A handler asks **before it acts**: `RequestContext::reserve_stream()` returns an error when the limit is full, and the handler answers as its protocol says, having done nothing. With no limit set, or on a host that keeps none, it succeeds.
- The server holds the place, not the context: it is released when the request ends, however many clones of the context live on. A second call takes no second place. A call after the request is over fails and takes nothing.
- A handler that returns a streaming body without asking is given a place then. If none is left, the server answers `503` without `Retry-After` and drops the body, so its producer sees the consumer gone, and the request's scope is cancelled. **What the handler already did stays done**: the client sees `503` for a request that may have created a task, and a client that retries it may create another. Asking first is the only way to avoid that.
- A place reserved for a response that is not streaming is released when the handler returns.

The limit leaves short requests alone. It is how a server keeps streams from taking every connection. The headroom it leaves for everything else is `max_connections` less `max_streams`; there is no second setting for it, so that it is stated in one place.

A place is only as free as its connection. A close is seen while hyper is reading or writing; it is missed where ADR-001 D5 says (a pipelined request already buffered, a request body the handler has not read) and, with `unread_body_timeout` off, where the handler dropped a large unread body (D9). A peer that vanishes is found only when a write fails, which `Body::heartbeat` brings about on a quiet stream. **A live peer that has stopped reading is bounded only by `write_timeout`** (D7): hyper stops polling the body, so neither heartbeat nor `Body::until` runs. Without it the place is held until the producer fails the body, as `EventStream` does when a later send waits past `send_grace`, or until shutdown.

### D4. TLS handshakes

No count limit. Handshakes under way are connections, so `max_connections` bounds them. A second, smaller limit would make new handshakes wait behind stalled ones, and a new connection carrying a cancel would wait with them.

The time limit is `header_read_timeout`, and this ADR makes that a contract: it covers the handshake and the first head together. It is one setting with two other effects: it also closes an idle keep-alive connection, so shortening it to bound handshakes shortens that, and `None` leaves a handshake unbounded. `Acceptor::accept` **must not wait on the peer**; its documentation says so.

### D5. Outbound connections

The limit counts connecting, in use and idle connections of one scheme, host and port. An idle connection is reused before a new one is counted. A send that would need one more fails at once with `HttpError::Saturated`. It does not queue: with long streams holding every place a queued send would wait for ever.

The place belongs to the connection as the client holds it, and is released when the client gives it up, not when its socket has closed. So an expired or dead connection that `checkout` discards, a request retried because a dead connection handed it back unsent, and a send that follows a cancelled one all find the place free. A socket may outlive its place by as long as its task takes to end.

`max_connections` bounds the same connections across every authority. The authority's own limit is checked first, so a send it refuses closes nothing. At the total, the longest-idle connection, whichever authority it is for, is removed and its place passes to the send without the total being let go of in between; the send fails only when none is idle. A connection on its way back to the pool still counts as in use. Without that, idle connections to one authority would refuse sends to another.

### D6. Connecting

`connect_timeout` bounds connecting, TLS included, apart from the request's `deadline`. It stops a connect that no one bounded from holding its place for ever. Its failing is `HttpError::Connect` with kind `TimedOut`.

### D7. Stalled writes

With `write_timeout` set, a connection that has bytes waiting and whose raw socket accepts none of them for that long is dropped, not shut down gracefully, since that would flush first. Its places are released. A stream with nothing to send is not stalled. It bounds a peer that has stopped reading, which neither `max_connections` nor `max_streams` can.

The server sees what the socket accepts, not what the peer reads, so a reader slow enough that the socket accepts nothing for that long is closed too. This sets a lowest rate a peer must keep up on a large response, well above nothing: a kernel reports a full socket writable only after a good part of its buffer has drained. On macOS with a 1 s limit a steady reader of about 200 KB/s was dropped. At 30 s that is of the order of tens of kilobytes a second, not measured, which the provisional default has to be weighed against.

Progress is measured **beneath TLS**. TLS buffers what it is given, so above it a slow reader looks stalled, and a flush waiting on a handshake looks like a stalled write; the handshake stays with `header_read_timeout` (D4). `TlsListener` therefore reports its socket's progress to the server. For another `Acceptor` that does its own TLS, only a completed write or flush counts, so its slow readers need a longer limit.

It covers the server's writes only: a client's request is bounded by its `deadline` up to the response head.

Built as described, with no task of its own: the connection's task looks after each poll of the connection, on the timer the connection already has.

**Shutdown.** A connection whose `TlsListener` handshake is not done when shutdown begins is dropped: it has asked for nothing. Another `Acceptor` that handshakes in its own stream is not seen to be handshaking, and can still hold shutdown until the grace ends.

### D8. Frame and event limits

`Limits` is enforced by whatever makes the body. `max_frame_bytes` applies where it is passed to `Body::channel`, and to what the `fetch` and `wasi:http` adapters read; `max_sse_event_bytes` applies through an event stream's `StreamConfig.limits`. **The hyper server and client apply neither**: setting them in `Config.limits` or `ClientConfig.limits` changes nothing there, and their documentation is to say so.

### D9. Unread request bodies

A request whose body nobody takes, under a streaming response that writes nothing, holds its connection, its stream place and its scope after its client has gone: hyper is not reading, so the close is not seen, and `write_timeout` needs bytes waiting. `unread_body_timeout` ends it. ADR-001 D5 says when the clock runs and what happens to a dropped body. It bounds only that: a stream whose request body is finished, or is being waited for, may be silent for as long as it likes. It does not tell a departed client from a present one, so a present client whose body its handler leaves unread for that long is cut too.

## When a place is released

| | Connection (D1, D4) | Stream (D3) | Outbound connection (D5, D6) |
| --- | --- | --- | --- |
| Completion | The connection closes | The response body ends or is dropped | The client discards it: not reusable, over the idle limit, expired, found dead or evicted at the total. While idle it counts |
| Write stalled past `write_timeout` | Dropped | With the connection | — |
| Request body unread past `unread_body_timeout` | Dropped | With the connection | — |
| Handler or producer panic | A handler's is answered `500` and the connection stays. A panic in the connection's task ends it | Released | A connect that panics releases it with its future |
| The peer disconnects | When hyper reads the close or a write fails | With the connection | At the next checkout or eviction |
| Cancellation or deadline | Ends the request, not the connection. A handshake ends at failure, timeout or close | Released if the request ends before the head | The connect or request is dropped, and the place with it |
| Shutdown | Closes when idle or answered; at latest when the grace ends | As the connection; a stream that watches `shutdown` ends at once | No shutdown: dropping the client releases idle places, and ones in use when they end |

## Cancel and status requests when a limit is full

| Full | Do they get through? |
| --- | --- |
| `max_streams` | Yes, when answered with a body of known size. A cancel answered as a stream is refused like any other, after it has taken effect unless the handler asked first, and a status request that resubscribes is a stream. Frameworks must answer control with a whole body |
| `max_connections_per_authority` or `max_connections`, client | Through a second `Client` kept for control, which has its own pool and counts |
| `max_connections`, server | On a connection already open and between requests, yes; by default such a connection lasts 30 s idle. **A new connection is closed**, and HTTP cannot tell at accept what it will ask |
| `max_handlers` | **No**, on the same `Server`: see D2 |
| `write_timeout`, `unread_body_timeout` | They refuse nothing |

That a new connection is closed at `max_connections` is true today. With `max_streams` well under `max_connections`, streams alone cannot fill the server, but idle and slow connections still can: it is headroom, not a guarantee. An application that needs a guarantee serves control on a second listener with its own `Server` and limits, which takes no change here.

## Considered and not chosen

- **A predicate on the request head** to choose what is a stream or a control request: an MCP client asks for `text/event-stream` on calls that may answer with JSON, and a JSON-RPC method is in the body.
- **Refusing streams only after the handler**: simpler, and every refusal would follow the handler's side effects.
- **Queueing sends at the client's limit**, bounded by the deadline: unbounded without one, and a cancel queues behind the streams it should end.
- **A handshake count limit**: D4.
- **A per-request flag to pass the client's limit**: a second `Client` does the same with no new API.
- **A second setting for stream headroom**: it is `max_connections` less `max_streams`.
- **Splitting frames in the hyper adapters to enforce `max_frame_bytes`**: the handler's frames are its own, and no need for it has been shown.
- **Moving the failure watcher into the connection's task**, so that a task limit could not refuse it: the limit turul-rt describes does not refuse spawns, so there is no reason to.

## Consequences

- With nothing set, behaviour changes in two ways: a connection whose socket takes nothing for 30 s is dropped (D7), and so is one whose request body is left unread for 30 s under a response that is still being sent (D9).
- `Config` and `ClientConfig` gain fields and `HttpError` a variant. A caller that names every field or matches every variant must change.
- The handler count, the stream count and the client's counts are concurrent protocols, modelled with loom on the code itself (`places.rs`), a reservation racing the request's end among them. `turul-rt-core` offers no semaphore, so the counts are this crate's own.
- A zero `request_timeout`, `header_read_timeout`, `write_timeout`, `unread_body_timeout` or `connect_timeout` is refused when the server or client is built: each would refuse everything, and `None` is how a timeout is turned off. A zero count limit admits none.
- These limits admit HTTP work. What a handler may use of a computer, a device or another service is not limited here (ADR-001 D12).
- The `fetch` and `wasi:http` hosts own their connections. These limits are the hyper server's and client's.

## Decided by the maintainer

On 2026-12-26: handler and stream limits stay optional, with no default; a send at the client's limit fails at once; a stream over the limit that reserved no place is answered `503` before its head is sent; an exemption for control requests is the frameworks' affair, not this crate's; and `write_timeout` is 30 s, provisionally.

## Confirmation

Each through the public API on both backends (`tests/limits.rs`, `tests/stalls.rs`):

- D2: the send over the limit answered `503` without the handler running; the place released after a response, a panic, a disconnect and a deadline.
- D3: a reservation refused before any side effect; an unreserved stream refused with `503` and its producer told; the place released after completion, a failed body, a handler panic, a client leaving and shutdown; a context kept past its request holds nothing; a short request served while streams are full.
- D4: a peer that stalls its handshake is closed at `header_read_timeout` and delays no other.
- D5: connecting and in-use connections counted; the send over the limit fails at once; at a limit of one, a send after an expired, closed or cancelled connection succeeds.
- D5 also: at the total, an idle connection to another authority gives up its place.
- D6: a connect that never completes ends and releases its place.
- D9: over plain TCP and TLS, a silent stream over a held, unread body is closed and its places reused; an active reader, a waiting reader, a read body, a dropped body and no body are left alone.
- D7: over plain TCP and TLS, a peer that stops reading is dropped after `write_timeout` and its places released; a reader fast enough that the socket becomes writable within it, a silent stream and a peer still in its handshake are not.

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-26 | Proposed. |
| 2026-12-26 | Following a review: an optional handler limit (D2) in place of none, a client total across authorities (D5), a write-stall timeout (D7) and what `max_frame_bytes` and `max_sse_event_bytes` bound (D8); the stalled write and the silent TLS peer reproduced. |
| 2026-12-26 | D7 built with a provisional 30 s default, and a connection still in its TLS handshake is dropped at shutdown, both approved by the maintainer, who also decided what was open. |
| 2026-12-27 | D2, D3, D5 and D6 built, on the maintainer's instruction to expose configurable limits with validation; a zero timeout is refused at build. |
| 2026-12-27 | Consequences: these limits do not limit computing or provider resources (ADR-001 D12). |
| 2026-12-28 | D9: a limit on an unread request body once the response has begun, approved by the maintainer. |
| 2026-12-29 | The listen backlog and TCP keepalive are the runtime's settings (`Net::listener`, `Net::with_tcp`), approved by the maintainer for the backlog; no setting here duplicates them. The user timeout they put on connections a client opens (30 s, Linux) is apart from D7 `write_timeout`, which is the server's. |
| 2026-12-29 | `request_timeout` is off by default (ADR-001 D5), decided by the maintainer, so nothing by default ends a handler that never answers while its client waits. |
| 2026-12-31 | Status and context brought up to the code: D2 to D7 and D9 built; the table describes the code before them; turul-rt's reservation limit exists. No decision changes. |
