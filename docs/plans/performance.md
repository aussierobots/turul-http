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

## Where it stands

`worker-local` against tokio, both with every change: 0.96× the throughput and 1.04× the CPU saturated, 1.19× the CPU at 75,000 a second. The target is not met. Saturated p99 is lower for `worker-local` than for tokio before these changes (11 ms against 17 ms); tokio's fell to 10 ms with them. At 75,000 a second p99 is 159 µs for `worker-local` and 142 µs for tokio.
