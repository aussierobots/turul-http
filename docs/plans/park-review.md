# Pre-park review: HTTP and SSE

Status of each item is PASS, FAIL, DEFERRED or UNVERIFIED, with the evidence and the revision it was taken at. Parking is not complete until the maintainer's independent review. The runtime side, and the causes of runtime costs (reactor, wake-ups), are in turul-rt's `docs/plans/park-review.md`.

## Items

| Item | Status | Evidence | Revision |
| --- | --- | --- | --- |
| ADR-001 and ADR-002 agree with the runtime ADRs | PASS | rechecked against turul-rt ADR-013 as built; ADRs stay Proposed until the independent review | `6706ed0` |
| Preludes name no backend | PASS | `check-independence.sh`, `tests/prelude.rs` | `ba8aba1` |
| Builders, selection and socket ownership consistent | PASS | `tests/two_runtimes.rs` | `ba8aba1` |
| No backend selection in examples or harnesses | PASS | `check-independence.sh` | `ba8aba1` |
| Safe Rust | PASS | `check-lints.sh`, locally and in the hosted workflow | `84cb32a` |
| Tests derived from the ADRs | PASS | clause by clause in `adr-traceability.md`, which lists what is partial or unverified | |
| HTTP throughput, 1,000 clients and 4 server workers | FAIL | throughput and CPU targets missed over five repetitions; H1 to H3 | `84cb32a` |
| Loom models of the three concurrent protocols | PASS | `check-loom.sh`; each model was seen to fail on a broken protocol | `84cb32a` |
| SSE throughput, cost, latency and coalescing | PASS | measured with no failed stream; no target was set; below | `d689020` |
| 2-minute soaks | PASS | native and tokio: no error, no leaked handler, memory 1.02× and 1.05× | `d689020` |
| Overload and recovery | PASS | no failure and no leaked handler in 18 phases; median p99 recovers; O1 | `84cb32a` |
| 30-minute soaks | DEFERRED | the maintainer limits these first tests to short runs | |
| System calls at 1,000 clients | PASS | measured; no target; Y1 | `6227918` |
| Compile times on the facade | PASS | measured; no target; C1 | `cf55d27` |
| Packaging of `turul-http` and `turul-sse` | PASS | `check-package.sh`, turul-rt `6706ed0` | `cf55d27` |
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

## Results

One row an experiment. Data in `benchmarks/rpc/results/`. Turul Native means its default scheduler, `reference`. Medians of five runs unless said; 1,000 clients, 4 server workers, socket meter off.

| | Experiment | Result |
| --- | --- | --- |
| H1 | Saturation, connections open first (`steady.tsv`) | thousand/s and µs CPU: hyper 183 / 21.4, Turul Tokio 178 / 20.4, native 169 / 21.6. Native is 0.95× and 1.06× of Turul Tokio: both targets missed. No failed request |
| H2 | 75,000 a second (`steady-offered.tsv`) | all keep the rate. CPU: hyper 18.6, Turul Tokio 20.9, native 25.8 µs (1.23×). p99: 140, 128, 143 µs (1.12×). No failed request |
| H3 | p99 at saturation | not comparable from 6 s runs: hyper ranged 6.2 to 15.8 ms and Turul Tokio 6.3 to 17.2 ms. The earlier "tokio tail against plain hyper" is withdrawn |
| H4 | Context switches | at saturation Turul Tokio and native make about 260,000 a run, plain hyper 41,000. Consistent; at the offered rate all make 0.76 to 0.89 million. A sample of Turul Tokio puts most mutex waits in per-request cancellation tokens (turul-rt's item) and most of the rest in tokio's timers. Causation of the switches not shown |
| H5 | Peak memory | median 35 MB for native and 54 MB for Turul Tokio, but both reach 120 to 150 MB in some runs (hyper at most 47). The earlier 131 MB for `reference` was one such run. Cause unknown |
| H6 | All 1,000 connect at once (`burst.tsv`) | one failure in 15 runs: 15 resets, `reference`. No reset in any run that connected first |
| O1 | Overload: 75,000, 250,000, 75,000 a second, three rounds (`overload.tsv`) | about 105,000 served under overload, p99 6.6 to 6.8 s from queueing. No failure of any class, so nothing was shed (no request reached its 30 s timeout). p99 after against before: within 10% in five of six, native once 157 to 254 µs |
| S1 | SSE, 64 streams of 16 events, two runs, socket meter on (`sse.tsv`, at `d689020`) | coalescing on saturated streams: CPU an event 9.8 to 4.5 µs on tokio, writes a stream 17 to 3; gap p99 440 to 1,614 µs. Nothing gained on sparse streams. Stays opt-in |
| R1 | Sharding the cancellation token's parent lock, A/B at turul-rt `69a1adb`, five interleaved rounds (`token-shards.tsv`), for turul-rt | throughput unchanged; context switches 243k to 181k on tokio at saturation, peak memory 34 to 43 MB on native at the offered rate, the rest within spread. Not adopted |
| M1 | Bridge scratch buffer capped at 8 KiB against 64 KiB, A/B, five interleaved rounds (`bridge-buffer.tsv`) | no consistent effect: native peaked at 109 to 135 MB with the small cap. The buffer is not the cause of the peaks (H5); unchanged |
| Y1 | System calls a socket write, 1,000 clients, `concurrent`, a one-second trace (`syscalls-1000.tsv`) | both: one receive, one send. tokio adds few kernel events (0.03) and lock calls (0.16 mutex, 0.18 ulock); native re-arms its poller once a write (1.0 `kevent`), with 0.15 mutex and 0.24 ulock |
| C1 | Clean build of a consumer, debug / release, seconds (crates), three runs (`compile-times.tsv`) | on tokio 2.0 / 2.6 (37), on native 2.1 / 2.3 (51); before the facade 2.0 / 2.5 (35) and 1.9 / 2.1 (49) |
| K1 | 2-minute soaks, native and tokio (`soak-*.txt`, at `d689020`) | no error, no leaked handler, memory 1.02× and 1.05× |

## Limits of this evidence

One machine (macOS, Apple silicon), loopback, load and server sharing its cores. These compare servers here; they are not deployment capacity.
