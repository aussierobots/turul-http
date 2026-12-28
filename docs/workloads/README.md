# Workloads

How to serve each kind of load over HTTP and server-sent events. Nothing here needs setting before a program works: start with the defaults, and change one thing when your own load shows a reason to.

This repository owns the transport: connections, requests, bodies, TLS, admission and backpressure. How tasks are scheduled is turul-rt's, and its [workload guides](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/README.md) say what each runtime profile holds; they are linked from here and not repeated.

| Your load | Page | Runtime profile (experimental) | Set on the transport first | Example |
| --- | --- | --- | --- | --- |
| No particular shape | [balanced](balanced.md) | none, or `balanced` | nothing | [`http-hello-server`](../../examples/http-hello-server) |
| Short calls beside ones that compute | [mixed-compute](mixed-compute.md) | `mixed-compute` | `request_timeout`, the computing class and compute workers | [`rpc-tools`](../../examples/rpc-tools) |
| Many connections held open, little computing | [io-responsive](io-responsive.md) | `io-responsive` | `max_connections`, the client's pool | [`rpc-stream`](../../examples/rpc-stream) |

For any load: [streaming](streaming.md), [overload](overload.md) and [cancellation](cancellation.md).

## A request

On the native server, over HTTP/1.1, one request at a time on a connection:

1. The connection is accepted, or closed at once at `max_connections`. Each connection is one task.
2. With TLS, the handshake runs on that task's first read, so a slow peer holds up only itself.
3. The head is read within `header_read_timeout`. A declared body over `max_body_bytes` is answered `413`, and a request over `max_handlers` is answered `503`, neither reaching the handler.
4. The handler runs in the connection's task, with a `Request<Body>` and an `HttpRequestContext`. It reads as much of the body as it asks for; if it leaves some that cannot be drained at once, the connection is closed after the response, as it may be after a `413`.
5. It returns a response head within `request_timeout`, or the client gets `503`. A handler that panics gets `500`.
6. The response body is sent as it is produced. The request lasts until the body ends.
7. The connection then waits for the next request.

A client's `send` takes a pooled connection or makes one, and resolves with the response head; the body is read afterwards. If the server had already closed a pooled connection and the request had not left, it is sent again on another, pooled or new.

## Persistent connections

Both sides keep connections open without being asked. A client reuses one only after its response body has been read to the end; dropping a body early closes the connection. The limits and idle timeouts are in the [README](../../README.md#limits-and-timeouts).

## Zero configuration and overrides

```rust,ignore
let server = Server::builder().listener(listener).handler(serve).build()?; // defaults
let server = Server::builder().listener(listener).handler(serve).config(config).build()?;
```

The transport is configured by `Config`, `ClientConfig` and `StreamConfig`, in code. The runtime is configured apart from it, in code or from the environment, and no handler changes:

```bash
cargo run -p example-rpc-tools                                        # native, no profile
TURUL_RT_NATIVE_PROFILE=mixed-compute cargo run -p example-rpc-tools   # a profile
TURUL_BACKEND=tokio cargo run -p example-rpc-tools --features turul-rt/tokio
```

Profiles are experimental: none has qualified, and none is recommended over the default. The [runtime's settings](https://github.com/aussierobots/turul-rt/blob/main/crates/turul-rt/README.md) list every one.

## TLS

Wrap the listener in `TlsListener` and the connector in `TlsConnector`; the rest of the program is unchanged ([README](../../README.md#where-it-runs), and `rpc-stream` for a run of it). You supply the `rustls` configuration. A client without a TLS connector refuses `https`. Verified client certificates are read with `cx.peer_certificates()`; what they permit is yours to decide. On WebAssembly the host does TLS, and most of this page's server settings do not apply.
