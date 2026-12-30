# WebAssembly: WASI and the browser

| Where | Runtime | Server | Client | `turul-http` feature |
| --- | --- | --- | --- | --- |
| Linux, macOS | Turul Native (default) or Tokio | `hyper::Server` | `hyper::Client` | `hyper` |
| WASI preview 2 (`wasm32-wasip2`) | the host's event loop | `wasi::serve` | `wasi::WasiClient` | `wasi` |
| Browser (`wasm32-unknown-unknown`) | the host's event loop | none | `fetch::FetchClient` | `fetch` |

Handlers, bodies and the `HttpClient` trait are the same everywhere. How a server starts is not: natively you give it a listener, and on WASI the host calls your component once for each request and you pass it to `wasi::serve`. Each adapter exists only on its own target.

To run the WASI example, with [Wasmtime](https://wasmtime.dev):

```bash
rustup target add wasm32-wasip2
cargo build -p example-wasi-http-server --target wasm32-wasip2
wasmtime serve -S cli target/wasm32-wasip2/debug/example_wasi_http_server.wasm
curl -d hello http://127.0.0.1:8080/echo      # from another terminal
```

On WebAssembly the host speaks the protocol, so what it decides is out of our hands:

- There are no sockets, worker threads or schedulers ([what differs](https://github.com/aussierobots/turul-rt/blob/main/crates/turul-rt/README.md#webassembly)).
- In a browser, the host chooses which headers and origins are allowed. A request body is collected before it is sent, and trailers are neither sent nor shown.
- A WASI build depends on `wstd` and `wstd-macro`, offered only under `Apache-2.0 WITH LLVM-exception`, which a licence check needs to allow.

There is no browser example yet, and the `fetch` client has not been run in a worker. [ADR-003](adr/ADR-003-browser-and-wasi-host-adapters.md) has the detail.
