# Pre-park review: HTTP and SSE

Status of each item is PASS, FAIL, DEFERRED or UNVERIFIED, with the evidence and the revision it was taken at. Parking is not complete until the maintainer's independent review. The runtime side, and the causes of runtime costs (reactor, wake-ups), are in turul-rt's `docs/plans/park-review.md`.

## Items

| Item | Status | Evidence | Revision |
| --- | --- | --- | --- |
| ADR-001 and ADR-002 agree with the runtime ADRs | UNVERIFIED | written against turul-rt ADR-013; not rechecked since it changed | |
| Preludes name no backend | PASS | `check-independence.sh`, `tests/prelude.rs` | `ba8aba1` |
| Builders, selection and socket ownership consistent | PASS | `tests/two_runtimes.rs` | `ba8aba1` |
| No backend selection in examples or harnesses | PASS | `check-independence.sh` | `ba8aba1` |
| Safe Rust | PASS | `check-lints.sh`, locally and in the hosted workflow | `ba8aba1` |
| Tests derived from the ADRs | UNVERIFIED | ADR-002's confirmation tests exist; no clause-by-clause mapping | |
| HTTP throughput, 1,000 clients and 4 server workers | FAIL | targets missed, and connection resets; below | `d689020` |
| SSE throughput, cost, latency and coalescing | PASS | measured with no failed stream; no target was set; below | `d689020` |
| 2-minute soaks | PASS | native and tokio: no error, no leaked handler, memory 1.02× and 1.05× | `d689020` |
| Overload and recovery | FAIL | failed requests under overload, and one server's later p99; below | `d689020` |
| 30-minute soaks | DEFERRED | the maintainer limits these first tests to short runs | |
| System calls at 1,000 clients | UNVERIFIED | not measured | |
| Compile times on the facade | UNVERIFIED | not measured | |
| Packaging of `turul-http` and `turul-sse` | DEFERRED | approved; not started | |
| CI and pins | PASS | 21 gates from clean clones; hosted CI, Clippy, Safe Rust and Coverage green; turul-rt `897b9c1` | `ba8aba1` |

## Results of the short runs

Data in `benchmarks/rpc/results/`: `clients-1000.tsv`, `clients-1000-offered.tsv`, `sse.tsv`, `overload.tsv`, `soak-*.txt`.

### HTTP at 1,000 clients

Turul Native's default scheduler (`reference`) against Turul Tokio:

| | Saturation (median of 3) | 75,000 a second (1 run) | Target |
| --- | --- | --- | --- |
| Throughput | 165,000 / 175,000 = 0.95× | both kept the rate | at least 1.00× |
| CPU a request | 22.1 / 20.7 µs = 1.07× | 25.7 / 21.9 µs = 1.17× | at most 1.00× |
| p99 | 13.7 / 16.9 ms = 0.81× | 164 / 196 µs = 0.84× | within 5% |

- The other native candidates are alike: 163,000 to 166,000 a second at 21.9 to 22.3 µs.
- **Failed requests.** Connections were reset in three runs: the plain hyper control (2 requests) and `borrowed-slots` (4) at saturation, and Turul Tokio (156) at the offered rate. Repeats had none. The resets come as 1,000 clients connect behind an accept queue of 128; see `connection-burst-investigation.md`, which leaves the cause partly established. They are not particular to one server.
- **The plain hyper and tokio control** did 184,000 a second at 21.1 µs, p99 6.1 ms and 58,000 context switches, against Turul Tokio's 175,000, 16.9 ms and 259,000. Why the tail and the switches differ on the same runtime is not known.
- Peak memory at saturation: `reference` 131 MB, Turul Tokio 36 MB, the control 25 MB, the other candidates 35 to 64 MB.

### SSE, 64 streams of 16 events

| Saturated producer | CPU an event | Writes a stream | First event p50 | Gap p99 |
| --- | --- | --- | --- | --- |
| tokio | 9.8 µs → 4.5 with coalescing | 17 → 3 | 700 → 284 µs | 440 → 1,614 µs |
| `reference` | 9.8 → 5.1 | 16.1 → 4.5 | 834 → 458 | 391 → 808 |
| `worker-local` | 7.9 → 3.8 | 17 → 3 | 1,948 → 1,032 | 62 → 117 |

On sparse producers (events 2 ms apart) coalescing saves no write and no CPU. `worker-local-watched` delivers them in 49 µs (p50) against 104 for `worker-local`, at 25 µs of CPU an event against 21.

### Overload, 75,000 then 250,000 then 75,000 a second

| Server | Served under overload | Failed under overload | p99 before → after |
| --- | --- | --- | --- |
| Turul Tokio | 105,000 a second | 13 | 261 → 160 µs, and 1 failed request after |
| `reference` | 109,000 | 47 | 195 → 199 µs |
| `worker-local` | 105,000 | 0 | 166 → 218 µs, 31% higher |

Every server kept serving and no handler was left behind.

## Measurements: what is measured and what passes

These first tests are short, about 30 minutes of measuring in all: two runs of 6 seconds for each throughput and SSE case, and 2-minute soaks. They show gross differences and faults, not small margins or slow leaks. Every run validates every status and payload, and fails on a failed operation or a handler still live. Server and load are separate processes with 4 server workers and 8 load workers, both written into each row. Saturation (closed load) and equal offered load are reported apart. A quiet machine, agreed with turul-rt first.

### HTTP at 1,000 clients

- Servers: every retained native candidate, Turul Tokio, and a plain tokio and hyper server with none of this repository's transport.
- Per server: requests a second, CPU a request, peak memory, system calls, context switches, p50, p95, p99 and p99.9.
- Targets for Turul Native against Turul Tokio: throughput at least 1.00×, CPU a request at most 1.00×, p99 within 5%, no failed request and no leaked handler. A missed target is recorded as FAIL with its figure.

### SSE

Events a second, CPU an event, writes a stream, first-event and inter-event latency, with and without `Body::coalesce`, on sparse and saturated producers.

### Soaks and overload

- 2 minutes for each backend under the soak harness's mixed load: no error, no leaked handler, resident memory after the first minute no more than 1.25× at the end.
- Overload: one server takes a baseline rate, then more than it can serve, then the baseline again. It passes if it keeps serving, leaks nothing, and the second baseline's p99 is within 10% of the first.

## Limits of this evidence

One machine (macOS, Apple silicon), loopback, load and server sharing its cores. These compare servers here; they are not deployment capacity.
