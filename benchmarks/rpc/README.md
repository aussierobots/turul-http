# JSON-RPC over HTTP and SSE

`turul-http-rpc` serves `turul-rpc` 0.2.5 over `turul-http` and `turul-sse` and loads it, with the server and the load in separate processes. turul-rt measures the same methods, parameters, batch size and stream frames by direct dispatch (`benchmarks/runtime-contract/harness/src/rpc.rs`), with no socket. The two are defined separately, so a change to one side's request body or frames has to be made on both.

An answer counts only if it is, byte for byte, what the dispatcher returns when called directly (a stream: sixteen frames, the last one the result).

| Workload | One operation | Compare with `rpc/` |
| --- | --- | --- |
| `unary` | one client, one request after another | `unary` |
| `concurrent` | a request, ACTIVE clients | `concurrent` |
| `notify` | a notification, answered `202` | `notify` |
| `batch` | one body of ten requests | `batch` (which counts requests) |
| `stream` | a stream of sixteen frames, read to its end | `stream` (which counts frames) |
| `disconnect` | a stream left after its first frame | none |
| `cancel` | a request the client abandons after 5 ms while the handler waits | `cancel` |
| `mixed` | a request that computes briefly, one in twenty a hundred times as long | none: direct dispatch measures an open-loop load |

`disconnect` and `cancel` close a connection per operation and are paced to 400 a second in all, so their rate is the pace and not the capacity. After every load the server must report no handler or stream task still running.

```bash
cargo test -p turul-http-rpc                        # every workload, and that a wrong answer is a failure
benchmarks/rpc/run.sh                               # rpc.tsv, rpc.env: throughput, p50/p95/p99, server CPU and peak memory
benchmarks/rpc/compile_times.sh SCRATCH_DIR         # compile-times.tsv: check and build, clean and after a touch
```

No results are recorded yet.
