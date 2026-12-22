# HTTP performance

Target: at least Turul Tokio's throughput at no more CPU a request, p99 within 5%, with plain hyper as a second comparison and no correctness loss. 1,000 clients, 4 server workers, no socket meter, macOS on an 18-core Apple machine. Rows in `benchmarks/rpc/results/`; medians of six interleaved runs; `benchmarks/rpc/summary.py` gives paired ratios with 95% intervals.

## Server timeouts (`timeouts-*.tsv`, turul-rt `63a2bde`)

CPU a request with both server timeouts on, then off:

| | 75,000 a second | saturated |
| --- | --- | --- |
| tokio | 21.1 → 20.4 µs | 20.9 → 21.0 µs |
| `reference` | 25.8 → 24.1 µs | 23.9 → 21.7 µs |
| `worker-local` | 26.2 → 23.9 µs | 21.9 → 22.3 µs |
| hyper | 19.2 → 19.0 µs | 21.7 → 21.6 µs |

## Per-request costs (`per-request-*.tsv`)

Each column adds to the one before it. turul-rt's change is one lock fewer on a repeated poll of a cancellation future (`a319f66`); the other two are this repository's.

| Saturated: requests a second, CPU, context switches a run | turul-rt `63a2bde` | `a319f66` | + one timer a connection | + request scope made on demand |
| --- | --- | --- | --- | --- |
| tokio | 174k, 20.9 µs, 192k | 174k, 21.0 µs, 182k | 177k, 21.1 µs, 134k | 181k, 21.5 µs, 54k |
| `worker-local` | 164k, 22.2 µs, 218k | 168k, 22.1 µs, 162k | 168k, 22.0 µs, 171k | 173k, 22.4 µs, 72k |

| At 75,000 a second: CPU a request | `63a2bde` | `a319f66` | + timer | + scope |
| --- | --- | --- | --- | --- |
| tokio | 21.1 µs | 20.6 µs | 20.2 µs | 19.6 µs |
| `worker-local` | 25.9 µs | 25.5 µs | 23.9 µs | 23.4 µs |

Plain hyper in the same study: 184k and 20.7 µs saturated with 72k switches, 18.5 µs at 75,000 a second.

## Reactor changes (`reactor-*.tsv`)

turul-rt `a319f66` and this repository's two per-request changes, with two runtime experiments on two native schedulers. `edge` is turul-rt's diagnostic patch to `async-io` (`benchmarks/concurrency/async-io-edge.patch`), which stops re-arming a socket after each event; `reactor-home` queues what the worker driving the reactor wakes on that worker (`TURUL_RT_NATIVE_DRIVER`). Ratios are to tokio in the same study, with 95% intervals.

| | Saturated: throughput | CPU a request | p99 | At 75,000 a second: CPU | p99 |
| --- | --- | --- | --- | --- | --- |
| `worker-local` | 0.958 | 1.029 | 1.20 | 1.164 | 1.06 |
| + edge | 0.998 | 1.010 | 0.65 | 1.159 | 1.37 |
| + reactor-home | 0.970 | 1.020 | 1.48 | 1.125 | 1.05 |
| + both | 0.995 | 1.010 | 1.28 | 1.109 | 1.01 |
| `worker-local-handoff` | 0.966 | 1.018 | 1.19 | 1.094 | 1.18 |
| + edge | 0.997 | 1.011 | 0.66 | 1.086 | 1.08 |
| + reactor-home | 0.965 | 1.020 | 1.51 | 0.979 | 0.98 |
| + both | 0.997 [0.989, 1.004] | 1.012 [1.004, 1.019] | 1.29 [0.91, 1.83] | 0.964 [0.913, 1.019] | 0.95 [0.76, 1.18] |

## Where it stands

`worker-local-handoff` with both experiments matches tokio within the measurement: throughput 0.997×, CPU 1.2% higher saturated and no higher at 75,000 a second. Saturated p99 is not settled: the interval spans 0.91× to 1.83×. It does not yet exceed tokio.

Neither experiment is a default. `edge` changes a dependency, so shipping it means maintaining a fork of `async-io` or a reactor of turul-rt's own. On `worker-local-handoff` with `reactor-home`, with and without `edge`, the HTTP conformance, client and SSE stream tests pass on macOS (one run each).

turul-rt's runtime-only echo measurements (no HTTP) reach tokio with `reactor-home` alone and the stock `async-io`. Over HTTP the same combination is 0.965× tokio's throughput saturated, so here `edge` is still needed. The `edge` patch relies on kqueue behaviour and would not work on Linux as written.
