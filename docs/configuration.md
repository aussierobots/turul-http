# Configuration

## Limits and timeouts

Set them in `hyper::Config` and `hyper::ClientConfig`, through the builders' `config`. Nothing needs setting: the defaults are below.

| Server setting | Default | When it is reached |
| --- | --- | --- |
| `max_connections` | 1,024 | a new connection is closed |
| `max_handlers` | none | `503`, without calling the handler. Cancel and status requests are refused too: serve them on a second listener |
| `max_streams` | none | `RequestContext::reserve_stream` refuses; a stream that did not ask is answered `503` after what its handler did |
| `request_timeout` | none | `503`. Set one to bound a handler that never answers: by default it holds its connection until the client leaves |
| `header_read_timeout` | 30 s | the connection is closed; it covers the TLS handshake and each wait between requests |
| `write_timeout` | 30 s, provisional | a client that has stopped reading is dropped |
| `unread_body_timeout` | 30 s, provisional | a connection whose request body nobody takes, under a streaming response, is dropped |

| Client setting | Default | When it is reached |
| --- | --- | --- |
| `max_idle_per_authority` | 8 | the connection is closed, not kept |
| `idle_timeout` | 30 s | the connection is not reused |
| `max_connections_per_authority` | none | the send fails at once with `HttpError::Saturated` |
| `max_connections` | none | the connection idle longest makes way; with none idle, `HttpError::Saturated` |
| `connect_timeout` | none | `HttpError::Connect`, timed out |

The sockets and their settings are the runtime's ([TCP options](https://github.com/aussierobots/turul-rt/blob/main/crates/turul-rt/README.md#tcp-options)). A listener asks for a queue of 1,024 connections waiting to be accepted, or what `Net::listener().backlog(n)` says; the system may cap it (`somaxconn`: 128 by default on macOS). TCP keepalive is on, both ways, and `Net::with_tcp` changes it: hand that `Net` to the client, or bind the server's listener with it. On Linux a connection the client opens also ends when what it sent goes unacknowledged for 30 s, a peer that has stopped reading included; an accepted connection has no such limit, so `write_timeout` is what governs it.

A send also takes its own deadline and cancellation token (`SendOptions`). `None` turns a limit or timeout off; a timeout of zero is refused when the server or client is built.

`Limits`, in both, holds the sizes: a head of 64 KiB and 100 fields, and a request body of 8 MiB. `max_frame_bytes` (64 KiB) applies where it is passed to `Body::channel`, and `max_sse_event_bytes` (64 KiB) to an event stream. A full body channel makes its sender wait, and an event stream cuts off a reader that keeps it waiting past `send_grace` (10 s). TLS is configured by the rustls configuration given to `TlsListener` and `TlsConnector`.

## Work of a request

`cx.spawn(work)` runs work that ends with the request: at a disconnect, a deadline or shutdown. A framework that knows a piece of work computes says so where it dispatches it, `cx.task().class(TaskClass::Cpu).spawn(work)`; a handler that says nothing needs nothing.

For what to change under a particular load, see the [workload guides](workloads/README.md).
