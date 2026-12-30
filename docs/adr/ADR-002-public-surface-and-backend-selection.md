# ADR-002: Public surface: preludes, builders, sockets and backend selection

| Field | Value |
| --- | --- |
| Status | Accepted (2026-12-23) |
| Date | 2026-12-22 |
| Deciders | Nick (maintainer of turul-a2a and turul-mcp-framework) |
| Repository | `aussierobots/turul-http`, `docs/adr/ADR-002-public-surface-and-backend-selection.md` |
| Scope | What applications and frameworks import from `turul-http` and `turul-sse`, and how their sockets meet the backend an application chooses |
| Depends on | turul-rt ADR-013 (the `turul-rt` facade over `turul-rt-core`), accepted on 2026-12-25 |
| Amends | ADR-001: D1 (backend features), D6 (the I/O seam) and its I/O option A, D7, D9 and D11 |
| Related | turul-rt ADR-002 (runtime contract, the open `Backend` trait) |

## Context and problem statement

The examples and harnesses first chose a backend with `#[cfg]` and features in each manifest, then through a prelude crate that only they used. Neither is what a downstream developer writes. The maintainer requires that:

- examples use the public API a downstream application uses, with no example-only crate and no `#[cfg]` of their own;
- public preludes name no backend and are the same under every feature set;
- Cargo features only make backends available, and one backend is chosen for each runtime at bootstrap, native by default, with no precedence between features;
- a socket and the runtime that drives it belong together, also between two runtimes of one backend;
- turul-rt and turul-http build things the same way, and more backends and scheduling policies can be added.

turul-rt ADR-013 makes `turul-rt` an application facade (runtime builder, `main` macro, sockets of the running backend) over its contract, renamed `turul-rt-core`. No manifest in turul-rt depends on `turul-http` or `turul-sse`; its CI runs this repository's gates at a pinned commit, which is not a Cargo dependency.

## Decision drivers

1. A consumer writes no `#[cfg]` and names no backend.
2. Backend features add to one another, and a library enables none.
3. No Cargo cycle, within or across repositories.
4. SSE stays usable without HTTP or a runtime.
5. Nothing is added that nothing needs today.
6. Safe Rust, no process-wide runtime state, and no dynamic dispatch added on the I/O path.

## Considered options

### A `turul-http-core` crate

| Option | Verdict |
| --- | --- |
| A. One crate, adapters behind features | **Chosen** |
| B. `turul-http-core` (the contract) under a `turul-http` facade | Not justified now |

- turul-rt has to split its contract from a facade of the same name: the facade depends on the backends, which depend on the contract. `turul-http` has no such loop.
- Without features `turul-http` already is the core: no `hyper`, no tokio, no backend, and it builds for wasm32.
- A `hyper` upgrade does not by itself break a user of the contract, because no `hyper` type is public.
- Before 1.0 the two would share one version.

What would change this: a crate that `turul-http` depends on coming to need the contract, which would be a cycle; or, after 1.0, changes to the `hyper` adapter forcing breaking releases on frameworks that use the contract alone.

### Where the running backend's sockets meet the transport

| Option | Verdict |
| --- | --- |
| A. `Listener` and `Connect` traits in `turul-rt-core`, implemented by the facade's sockets (a backend may implement them) | **Chosen** (turul-rt ADR-013 D5) |
| B. A `turul-http` feature that adapts the facade's socket types | No: a library would depend on the application facade |
| C. Sockets from a `RuntimeHandle` as trait objects | No: dynamic dispatch on every read and write |
| D. A crate holding only the two traits | No: it would keep turul-rt's no-I/O rule at the price of a crate both repositories version |
| E. The facade implements `turul-http`'s traits | No: turul-rt would depend on `turul-http` |
| F. One `Network` trait that binds, connects and names its runtime | No: `runtime()` on the two traits settles ownership, and binding stays the application's |

ADR-001 rejected I/O traits in the contract (its I/O option A): turul-rt kept I/O out, and a stable contract would carry sockets that most hosts lack. What has changed is that applications choose a backend through a facade a library may not depend on, so the two need a trait both can see. A host without sockets implements neither. The cost is that turul-rt's contract gains `futures-io` and two traits to keep stable.

### How `Connector` uses `Connect`

| Option | Verdict |
| --- | --- |
| A. A named adapter, `TcpConnector<C: Connect>` | **Chosen** |
| B. A blanket `impl<C: Connect> Connector for C` | No: a type that connects could not have a connector of its own |
| C. No `Connector`; the client takes a `Connect` | No: `Connector` sees the scheme, which TLS will need (ADR-001 D6) |

### Others

- **A `turul-sse` prelude:** no. It has few names, and `EventStream` is behind `stream`, so a prelude would differ between feature sets.
- **A `turul-http` bootstrap macro:** no. There is one bootstrap, turul-rt's.

## Decision outcome

### D1. Public surface

`turul-http` is the one public HTTP crate. It has no backend feature.

| Path | Holds | Feature |
| --- | --- | --- |
| crate root | the contract, `Listener`, `Acceptor`, `ConnectionInfo`, `Connector`, `TcpConnector` | none |
| `prelude` | the names of D2, `TcpConnector` among them and none of `Listener`, `Connector` or `Acceptor` | none |
| `hyper` | the server and client and their builders | `hyper` |
| `tls` | `TlsListener` and `TlsConnector`, on native targets | `tls` |
| `wasi` | the `wasi:http` server and client, on `wasm32-wasip2` (ADR-003) | `wasi` |
| `fetch` | the browser `fetch` client, on `wasm32-unknown-unknown` (ADR-003) | `fetch` |
| `conformance` | the checks a transport must pass | `conformance` |

`turul-sse` stays a crate of its own and is not re-exported: its `stream` feature depends on `turul-http`, so re-exporting it would be a cycle. Without `stream` it depends on `bytes` and `thiserror` alone. With it, on `turul-http` without features and on `turul-rt-core`.

### D2. Preludes

`turul_http::prelude` exports `Body`, `BodyError`, `BodySender`, `Bytes`, `Handler`, `HeaderMap`, `HttpClient`, `HttpError`, `Limits`, `Method`, `Request`, `HttpRequestContext` (the crate's `RequestContext`, renamed here), `RequestId`, `Response`, `SendOptions`, `StatusCode`, `StreamsFull`, `TcpConnector` and `Uri`, the same under every feature set. The `hyper` items are behind a feature, and `Listener` and `Connector` are for adapter authors, so they are imported by path. None collides with a name in `turul_rt::prelude`.

### D3. Sockets

- `Listener` is turul-rt's, re-exported as `turul_http::Listener`. Its `runtime()` names the runtime its sockets belong to.
- `Connector` stays here: it takes a `Uri` and sees the scheme, which the contract cannot without depending on `http`. It has the same `runtime()`.
- `TcpConnector<C>` is plain TCP over any `Connect`: the URI's host, and port 80 when it names none. One function takes them from a URI, for the connector and the client's pool alike. A connector of one's own, a TLS one included, implements `Connector` directly.
- There are no per-backend features, socket modules or connectors here.
- The conformance suite's `SocketTransport` takes any `Connect` and a function that binds a listener.
- Once a runtime has shut down, binding, connecting, accepting, reading and writing on its sockets fail, those already waiting included (turul-rt ADR-013 D5). A server or client sees that as any other failed accept or connection. Nothing more is promised: a socket still held answers for its addresses, and a flush or a close may succeed or fail.

### D4. Builders

Builders follow turul-rt ADR-013 D11: `Type::builder()`, consuming setters named for what they set, and `build()` doing everything that can fail.

```rust
Server::builder().listener(listener).handler(handler).config(config).runtime(&handle).build()
Client::builder().connector(connector).config(config).runtime(&handle).build()
```

`listener`, `handler` and `connector` are required, which the types enforce. `config` defaults to `Config::default()` or `ClientConfig::default()`, the settings values of ADR-001. `runtime` defaults to the runtime the listener or connector belongs to. One that disagrees with it is refused, and so is a build where neither says. Nothing is taken from the current context or a process default.

### D5. Applications and frameworks

An application depends on `turul-rt`, which carries the backend features and whose prelude has `Net`, `TcpListener` and `TcpStream`, on `turul-http` with `hyper`, and on `turul-sse` for SSE. The examples and harnesses are applications and nothing more: no prelude crate of their own, no `#[cfg]`, no backend named. The facade chooses the backend by turul-rt ADR-013 D3. `turul-http` adds no macro and reads no environment variable.

```rust
use turul_http::hyper::{Client, Server};
use turul_http::prelude::*;
use turul_rt::prelude::*;

#[turul_rt::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let listener = TcpListener::bind(([127, 0, 0, 1], 0).into()).await?;
    let server = Server::builder().listener(listener).handler(hello).build()?;
    let client = Client::builder().connector(TcpConnector::new(Net::current()?)).build()?;
    // ...
}
```

A framework library depends on `turul-rt-core` and takes a listener and a connector from the application. It does not bind an address itself.

### D6. What `turul-http` needs from turul-rt

1. In the contract: `Listener` and `Connect`, each with `runtime()`, carrying the `MaybeSend` and `MaybeSync` bounds `Listener` has today.
2. In the facade: implementations of both, `Net::current()` and `TcpListener::bind` for the current task's runtime, `net()` for code holding a runtime, the backend's name, and the scheduler's counts and wake-ups under every feature set, empty where not counted.
3. No dependency of any turul-rt crate on `turul-http`, and a development dependency on the facade allowed to `turul-http`'s tests.

### D7. Publication

Nothing is published: `publish = false` and version 0.0.1 stay, with no release automation. `turul-http` and `turul-sse` are the publishable crates, packaged as turul-rt ADR-013 D12 does it: against turul-rt's packages, tested from the unpacked packages, and used by an application through their public API (`scripts/check-package.sh`).

### D8. Dependency direction and landing order

```text
turul-rt-core    <-  backends  <-  turul-rt (facade)
turul-http                  ->  turul-rt-core
turul-sse, stream           ->  turul-http, turul-rt-core
examples, harnesses, tests  ->  turul-rt
turul-rt crates             never ->  turul-http, turul-sse
```

Each repository pins a commit of the other, so a change across both lands in order: turul-rt pushes the contract and facade; `turul-http` moves to them and pins that commit; turul-rt pins the result.

## Consequences

- No library here names a backend or depends on the facade, and a new backend changes nothing here.
- The examples are what a downstream application writes.
- The I/O seam is split: the listening and byte-stream contracts are turul-rt's, the URI-level `Connector` is ours.
- `Server::bind` and `Client::new` are gone.
- A consumer of a backend crate without the facade has ready-made sockets only if that backend implements the traits.
- The facade's sockets add a static match to each I/O call and run each bind and connect as a task of their runtime. Earlier benchmark figures were measured without either.
- A manifest that wants a backend says so on its `turul-rt` dependency. That makes it available; it does not choose it.
- turul-rt's types are in `turul-http`'s signatures, so a breaking turul-rt release is a breaking `turul-http` release.
- ADR-001 D1a's HTTP/2 option behind a tokio-only feature of `turul-http` is no longer available as written.
- MCP's server preludes export a `RequestContext` of their own, so this prelude exports ours as `HttpRequestContext`.

## Confirmation

- `scripts/check-independence.sh`: `turul-http` and `turul-sse` name no backend and no facade under any of their features, `turul-http` without features names no `hyper`, `turul-sse` without `stream` names no runtime and no `turul-http`, and no example or harness selects or names a backend.
- `crates/turul-http/tests/prelude.rs`, built with no features and with all: every prelude name, beside `turul_rt::prelude`.
- The conformance suite on every backend and runtime flavour, and the SSE stream suite on every backend.
- `scripts/check-package.sh`: the tests of both crates from their packages, an application using preludes, the `main` macro, HTTP and server-sent events on native and on tokio, and `turul-sse` alone with no runtime in its tree.
- `crates/turul-http/tests/two_runtimes.rs`: a server on one backend serving a client on another in one process, and a listener or connector refused on another runtime, of the same backend too.

## Open questions

1. Accept turul-rt ADR-013. A change to what this ADR takes from it is recorded here.

## Revision log

| Date | Change |
| --- | --- |
| 2026-12-22 | Proposed. Reviewed by a separate pass and with the turul-rt session; the maintainer approved implementation with amendments: a named connector adapter, socket and runtime ownership, shared builder conventions, no backend precedence. |
| 2026-12-22 | Reconciled with turul-rt ADR-013 as built: sockets of a stopped runtime fail; publication (D7) with its packaging check; the direction and landing order move to D8. |
| 2026-12-23 | Accepted by the maintainer. |
| 2026-12-23 | Amended, approved by the maintainer: the dependency on the still Proposed turul-rt ADR-013 is recorded; D3's shutdown promise is narrowed to binding, connecting, accepting, reading and writing; D1 no longer lists `Listener` and `Connector` in the prelude. |
| 2026-12-24 | Noted, no decision changed: ADR-003 adds the public modules `wasi` and `fetch` to D1's surface. On wasm32 the facade's only and default backend is `wasm`, with no feature to ask for (turul-rt ADR-014), so what is said here about native and its features is about other targets. |
| 2026-12-24 | Noted, no decision changed: of the facade's sockets, only the tokio backend runs a bind or connect as a task of its runtime; native makes the socket in place. |
| 2026-12-24 | Noted, no decision changed: `turul_rt::prelude` also exports `TcpListener` and `TcpStream` (turul-rt `7a86038`), so D5's example and the examples no longer import them. The server and client are still imported from `turul_http::hyper`, which exists only with that feature. |
| 2026-12-24 | Approved by the maintainer: `ServerBuilder::listener` takes an `Acceptor` (ADR-001 D6). Every `Listener` is one, so calls that pass a listener to the builder are unchanged. `TlsListener` is an `Acceptor` and not a `Listener`, so it does not satisfy a `Listener` bound in code of another's. The blanket `impl<L: Listener> Acceptor for L` differs from `Connector`'s named adapter: a listener with more to tell implements `Acceptor` in place of `Listener` and loses nothing. `Acceptor` shares method names with `Listener` and is not in the prelude. |
| 2026-12-25 | Inventory, no decision changed: D1's table lists `Acceptor`, `ConnectionInfo` and the optional `tls`, `wasi` and `fetch` modules. |
| 2026-12-27 | D1: the prelude also exports `StreamsFull`, what `RequestContext::reserve_stream` returns (ADR-001 D4). The limit settings stay with `hyper::Config` and `hyper::ClientConfig`, imported by path, and `TaskClass` is turul-rt's to export. |
| 2026-12-31 | The header records that turul-rt ADR-013 was accepted on 2026-12-25. No decision changes. |
