# Short calls beside computing ones

Tool calls over JSON-RPC are the usual case: most answer at once, a few compute for milliseconds, and some are cancelled. [`rpc-tools`](../../examples/rpc-tools) serves this shape with `turul-rpc`, on its defaults in the program and with limits in its tests.

```bash
TURUL_RT_NATIVE_PROFILE=mixed-compute cargo run -p example-rpc-tools
```

## Scoped execution

A handler runs in its connection's task. Work it needs beside that goes on the request's scope, where it ends with the request: `cx.spawn(work)`, or with a class when it computes:

<!-- snippet: examples/rpc-tools/src/lib.rs#classify -->
```rust
// On the request's scope, so it is cancelled with the request.
let computed = cx
    .task()
    .class(TaskClass::Cpu)
    .spawn(async move { methods.handle_request(request).await });
computed.await?
```

A layer that dispatches by method knows which work computes, so it classifies there and the functions it calls say nothing. `rpc-tools` does this in `dispatch`, parsing a single call once. HTTP itself classifies nothing.

**A JSON-RPC batch is not classified.** `rpc-tools` hands it whole to the dispatcher, so a computing call inside one runs with the rest. A framework that needs more dispatches a batch's members itself. `turul_rpc::batch::parse_json_rpc_batch` gives the members from one parse; the example leaves it, since assembling the batch's reply would then be the application's too.

The class takes effect only where the runtime has workers for it (`compute_workers`, native only). Neither the default nor the `mixed-compute` profile starts any, and without them the task runs with the rest. To give it some:

```bash
TURUL_RT_NATIVE_PROFILE=mixed-compute TURUL_RT_NATIVE_COMPUTE_WORKERS=2 cargo run -p example-rpc-tools
```

 Computation that never yields holds its worker until it returns, so split long work, or keep it off the serving workers.

## Settings

| Setting | Why here |
| --- | --- |
| `Config::request_timeout` | ends a call that never answers; off by default, so set it |
| `Config::limits.max_body_bytes` | call messages are small; 8 MiB by default |
| `Config::max_handlers` | off by default, and best left off where control calls share the listener ([overload](overload.md)) |
| `ClientConfig::max_connections_per_authority` | bounds calls under way: a call holds a connection until its response body is read. Idle and connecting ones count too |
| `SendOptions` | a deadline and a cancellation token for one call ([cancellation](cancellation.md)) |

The profile met every measure against Tokio's default on the simulated MCP load at 30,000 and 40,000 requests a second and **did not qualify** against tuned Tokio ([the three comparisons](../plans/performance.md#the-three-comparisons)). Without compute workers, a burst of computing beyond the processors made its control p99 seconds long, where Tokio with `block_in_place` answered in tens of milliseconds. With computing classed and two compute workers it stayed under a millisecond, completing about half as many computations; that was diagnostic, not a qualification.

The runtime's side: [compute workers](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/mixed-compute.md#compute-workers), [mixed-compute](https://github.com/aussierobots/turul-rt/blob/main/docs/workloads/mixed-compute.md). Measurements, and where native is behind Tokio: [performance](../plans/performance.md).
