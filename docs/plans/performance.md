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

## HTTP or runtime (`attribution-*.tsv`, `confirm-*.tsv`, `benchmarks/http-cost`)

The question was whether the native server's remaining deficit is the transport's abstraction or the runtime under it. Both studies: turul-rt `c638fce` (crate sources identical to `698fb7e`), 1,000 connections, 4 server workers, 10 interleaved runs, saturated and at 75,000 a second. The builds came from a scratch clone, so the revision in each `.env` is not one of this repository's: its transport sources are those of `ed80a90`, and "three changes" adds the ones described below. The server used 3.8 to 4.0 of its 4 workers at saturation, but two workers deliver the same throughput (see Scaling), so "saturated" here is the limit of the load as offered, not the server's capacity: compare CPU a request, and read throughput only as how much of that limit a server reaches.

The native servers use `worker-local-handoff` with `reactor-home`. "Edge-read" is turul-rt's diagnostic `async-io-edge-read.patch`. Saturated, against Turul tokio, first study / second study:

| Server | CPU a request | Throughput |
| --- | --- | --- |
| Plain hyper, tokio | 0.982 / 0.985 | 0.996 / 1.006 |
| Plain hyper, native, facade sockets | 1.028 / 1.029 | 0.964 / 0.972 |
| Plain hyper, native, backend sockets | 1.029 / – | 0.966 / – |
| Plain hyper, native, edge-read | – / 0.988 | – / 1.001 |
| Turul native | 1.036 / 1.036 | 0.953 / 0.964 |
| Turul native, edge-read | 1.014 / 1.014 | 0.963 / 0.987 |
| Turul native, edge-read, three changes | – / 1.005 [1.001, 1.010] | – / 0.998 [0.991, 1.005] |

- **Runtime.** With the same hyper server and no Turul HTTP code, native costs 4.8% more CPU than tokio (21.23 to 22.25 µs). That is the deficit, and edge-read removes it.
- **Transport.** Turul costs 1.8% more than plain hyper on tokio (0.39 µs) and 0.6% on native (0.14 µs): about 5,000 instructions a request on both.
- **Socket dispatch.** The facade's sockets and the backend's own cannot be told apart, so a specialised path generated for each socket type buys nothing here.
- **Variability.** Two identical tokio builds differed by 1.3% in throughput, with an interval that excluded 1, so a throughput difference under 1.5% means nothing. Their CPU a request differed by 0.1% saturated and 0.9% at 75,000 a second.

At 75,000 a second Turul native costs 0.999 and 0.981 of tokio's CPU on the stock reactor, and with edge-read and the three changes 0.944 (0.956 against tokio with the same changes). p99 at that rate is not usable from either study: 101 of 190 runs, across every server including plain hyper on tokio, ended between 1 and 14 ms and the rest near 150 µs. The two earlier studies had no such run in 114. The cause was not found. Saturated p99 was lower on every native server than on tokio.

The 9% deficit sometimes quoted is the `reference` scheduler in the first study (0.905, three runs). The first-party schedulers on the stock reactor were at 0.958 to 0.966 in every study since.

### What each part costs (`benchmarks/http-cost`)

One connection over an in-memory pipe on one tokio thread, 2,000,000 requests, 5 runs; instructions repeat within 0.08%. `before*.tsv` is the transport of `ed80a90`, `cost*.tsv` is it now.

| Variant | Instructions | Allocations | Bytes |
| --- | --- | --- | --- |
| hyper, zero-copy adapter | 11,776 | 8 | 8,872 |
| + the transport's adapter | 11,901 | 8 | 8,872 |
| + the connection's timer | 12,994 | 8 | 8,872 |
| Turul server, before | 18,048 | 15 | 10,589 |
| + collect without boxing the body | 17,632 | 14 | 10,517 |
| + end an unasked request without locking | 16,991 | 13 | 10,453 |
| + a named service future | 16,095 | 12 | 9,509 |
| as committed, the request prepared as hyper hands it over | 15,982 | 12 | 9,509 |

The transport's share over plain hyper with the same adapter and timer went from 5,054 instructions to 3,000, and from seven allocations to four.

One boxed service future costs 554 instructions and a second 267. Asking for the shutdown token costs 599 and one allocation; spawning on the request's scope costs 5,586 and eight.

The three changes are in the tree. Over the network, as first written, they take 1.4% (tokio) and 2.9% (native, edge-read) off the instructions a request, nothing on the saturated stock reactor, and at most 1% off CPU. The lock-free end saves its allocation only where the standard library's mutex allocates, as on macOS.

### Size and build time

The hello server and its two requests, clean release builds, three each (`hello-size-and-build.tsv`; the programs were written for this measurement and are not in the tree):

| Program | Stripped | Clean build |
| --- | --- | --- |
| Plain hyper on tokio | 1,185,400 | 2.7 s |
| Turul on native, before / three changes | 1,387,888 / 1,421,496 | 2.8 / 2.7 s |
| Turul on tokio, before / three changes | 1,864,864 / 1,865,088 | 3.3 / 3.2 s |

The named future is the whole of the native growth: 16 KB more code, which page rounding shows as 33 KB of file. It also sits in the slot hyper keeps for each connection, where a pointer to a boxed future sat before.

## Scaling with workers (`scaling*.tsv`, `benchmarks/rpc/scaling.py`)

1,000 connections, 3 runs, medians, turul-rt `eaaf115`. Native is `worker-local-handoff` with `reactor-home` and edge-read. "4 × 1" is four single-worker server processes sharing the connections and the load. CPU a request in µs, tokio / native:

| Server workers | Saturated: CPU | Saturated: throughput | 75,000 a second: CPU |
| --- | --- | --- | --- |
| 1 | 7.1 / 8.2 | 140k / 129k | 10.9 / 10.7 |
| 2 | 10.5 / 11.2 | 186k / 186k | 16.5 / 16.3 |
| 3 | 15.4 / 15.7 | 187k / 181k | 18.9 / 18.3 |
| 4 | 21.5 / 22.2 | 182k / 178k | 19.6 / 19.2 |
| 4 × 1 | 18.6 / 19.0 | 187k / 185k | 20.2 / 16.1 |

- **The number of active workers decides the cost, on both runtimes.** The same request costs two to three times as much CPU on four workers as on one. A native single-worker figure near 9 µs is therefore no advantage over tokio, whose single worker costs 7.1.
- **Instructions a request stay near 104,000 while cycles go from 35,000 to 94,000** (saturated, 1 to 4 workers). Four independent processes pay it too, so it is not a shared scheduler's doing. The cause is not established.
- **Throughput is flat from two workers up**, at about 190,000 a second. In a single-run screen, 4, 8 or 12 load generator threads did not raise it, up to 12 server workers. What limits it is not established; the loopback path is the suspect.
- At 75,000 a second a shared runtime runs most requests on another thread than the one before, tokio and native alike (`scaling-meter.tsv`, `connection_moves`); independent servers move none.

## Where it stands

On the stock reactor Turul native is at 0.95 to 0.96 of Turul tokio's throughput saturated, with 3.6% more CPU a request, and at parity or better in CPU at 75,000 a second. With edge-read and the three changes it is at tokio: throughput 0.998, CPU 1.005 saturated, 0.944 at 75,000 a second. Those saturated figures are under a load that two workers can absorb; the larger lever is how many workers are active. It does not exceed tokio's throughput, and p99 at a fixed rate is not settled.

No reactor experiment is a default: edge-read changes a dependency, so shipping it means maintaining a fork of `async-io` or a reactor of turul-rt's own, which is turul-rt's to decide. The patch relies on kqueue behaviour and is not shown to work on Linux.
