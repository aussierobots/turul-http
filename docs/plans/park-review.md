# Pre-park review: HTTP and SSE

**Research parked** (maintainer, 2026-12-31, on a review of `510cfc8`). **Performance qualification is unmet and production readiness is outstanding.** Nothing is published, no default changes and no new features, frameworks or benchmark campaigns follow. The next phase is integration with A2A and MCP. turul-rt records the same in its `docs/plans/park-review.md` (`a1f2277`).

Status of each item is PASS, PARTIAL, FAIL, DEFERRED, PENDING or UNVERIFIED, with the evidence and the revision it was taken at. Parking is not complete until the maintainer's independent review. The runtime side, and the causes of runtime costs (reactor, wake-ups), are in turul-rt's `docs/plans/park-review.md`.

## Performance criteria

The maintainer's decision of 2026-12-25, recorded in RT ADR-001 (Confirmation). On 4 server workers with 1,000 connections, on two loads held apart: A2A-shaped (short requests, streams, polls and computing that yields) and MCP-shaped (short requests beside long handlers that do not yield).

**The limits**, against the server compared with:

- the same completed work, no error and nothing left behind;
- CPU a request at most 1.03×;
- p50 and p99 each at most 1.05× for short requests, control, cancellation and streaming.

Each ratio comes from independent paired runs and is judged by its 95% interval: **pass** with the whole interval at or within the limit, **fail** with the whole interval beyond it, **inconclusive** with the limit inside it. An inconclusive ratio is not a pass: it is settled by more runs or left open. No limit is relaxed after its result is seen.

**The general-purpose default**: Turul Native at its default against Tokio at its default, within the limits on a combined load and, as regression checks, on each load alone. Equally tuned stable Tokio is reported beside it.

**A workload profile**: one native setting for one load, fixed across its offered rates, against stable Tokio tuned for that load with the same effort. It must be within the limits and at least 5% better, its whole 95% interval included, on one metric chosen beforehand. `tokio_unstable` settings are reported apart.

Three comparisons are reported, always apart, and none replaces another: native's default against Tokio's default; a named profile, as a framework would select it, against Tokio's default; and a tuned profile against equally tuned stable Tokio, which stays the objective. Research against `tokio_unstable` settings is apart from all three and no part of the criteria. Where computing runs, on the serving workers or on workers of its own, is stated with each result, and a profile beats stable Tokio only against the best stable arrangement measured for its load, the same kind given to both sides. An event a timer schedules is judged from when it was due to when it was read, one that an outside action causes from when it was created.

Both are measured with server threads pinned one to a core and unpinned, and the A2A load includes streams held open for the whole run. Each is judged separately. Neither runtime pins its threads, so only an unpinned pass qualifies a profile to be recommended.

Only the final [three comparisons](performance.md#the-three-comparisons), on version 4 of the loads, are judged here. Earlier qualification, echo and agent-shaped results are superseded and kept in [performance](performance.md) as studies.

Saturation throughput is not a criterion: the loopback path limits it on one machine, so maximum server capacity is unverified ([`performance.md`](performance.md), Two machines).

## Items

| Item | Status | Evidence | Revision |
| --- | --- | --- | --- |
| TLS on the native server and client, with client certificates | PASS | `tests/tls.rs`; the conformance and server-sent event suites over TLS on both backends. HTTP/2 is deferred (ADR-004) | `b5f036d` |
| Full gates on Linux | PASS | all 36 gates from clean clones, none skipped, 2,611 tests with none failed or ignored, beside turul-rt `e0eab67`: AMD Ryzen 9 9900X, Ubuntu 26.04.1, x86_64, rustc 1.101.0, wasmtime 52.0.1, Chrome 159 and cargo-deny 0.22.3; as reported by the session on that machine | `9801f94` |
| The ADRs agree with the runtime ADRs | PARTIAL | read clause by clause against turul-rt `06e82e8`; at `e0eab67` only what these records cite was rechecked (the accepted facade ADR, sockets and builders, the lookup bound, reservations), not every later runtime amendment | `e0eab67` |
| Preludes name no backend | PASS | `check-independence.sh`, `tests/prelude.rs` | `01853fa` |
| Builders, selection and socket ownership consistent | PASS | `tests/two_runtimes.rs` | `1a0453f` |
| No backend selection in examples or harnesses | PASS | `check-independence.sh` | `01853fa` |
| Safe Rust | PASS | `check-lints.sh`, locally and in the hosted workflow | `01853fa` |
| Tests derived from the ADRs | PARTIAL | `adr-traceability.md` lists clause by clause what is partial or unverified | `01853fa` |
| Browser and WASI adapters | PASS for what is run | `check-wasm.sh`, 16 checks under `wasmtime` and 7 in headless Chrome, with trailers and cancellation; the abort checks fail when `fetch` does not abort. Not run: a body limit on `fetch`, a worker scope, a body failing after the head, a long streamed body sent or read by `WasiClient` | this change |
| Performance qualification: the three comparisons | FAIL | tuned native fails at least one measure on six of seven loads; native default and profile do not qualify on `a2a-live` or `mcp-stream` ([performance](performance.md#the-three-comparisons)) | turul-rt `78b2e48`, `turul-http` `e80d2bc` |
| Task classification and compute separation | PASS as assessed | no gain within capacity, profiles unchanged; past capacity diagnostic only, equality with a Tokio pool not established ([record](https://github.com/aussierobots/turul-rt/tree/main/benchmarks/runtime-contract/traces/classification)) | turul-rt `96bd2a4`, `turul-http` `f7c6f58` |
| Loom models of the six concurrent protocols | PASS | `check-loom.sh`; each model was seen to fail on a broken protocol: at `1e88f36`, for `places.rs` at `cea981b`, for `unread.rs` in this change | this change |
| Boundaries with frameworks and execution providers in the ADRs | PASS | ADR-001 D12; no API or dependency; providers and frameworks untried | this change |
| Configurable limits, with validation | PASS | `tests/limits.rs` on both backends; `adr-traceability.md`, ADR-005 | `cea981b` |
| SSE throughput, cost, latency and coalescing | PASS | measured with no failed stream; no target was set; below | `d689020` |
| HTTP on 1, 2, 4, 6, 8, 12 physical cores and unrestricted, native and tuned Tokio on equal processors | SCREENED | 226 of 252 rows; the rows that failed at 1 to 4 cores are clients that gave up before their request reached a handler on a saturated server, with no handler held; 12 cores and unrestricted are contended without a second load machine; material differences not yet confirmed (`performance.md`) | turul-http `6f56107`, turul-rt `e644614` |
| 2-minute soaks | PASS | native with its new default, and tokio: no error, no leaked handler, memory 1.06× and 1.05× | this change, turul-rt `f616a98` |
| Overload and recovery | PASS for echo load, one server at a time | O1; under computing load see O2 | `84cb32a` |
| System calls at 1,000 clients | PASS | measured; no target; Y1 | `6227918` |
| Compile times on the facade | PASS | measured; no target; C1 | `cf55d27` |
| Packaging of `turul-http` and `turul-sse` | PASS | `check-package.sh`, turul-rt `06e82e8` | `01853fa` |
| CI and pins | PASS at the revision given | pin turul-rt `b630c40`; every gate in one run from clean clones on macOS, none skipped, at `d1e059e` beside `acac4a6`, which differs from the pin only in documents; all five hosted workflows, on Linux, at `b29f3ba`. The Linux full gates above ran before this pin | `b29f3ba` |
| Shutdown with a TLS peer still in its handshake | PASS | `tests/stalls.rs`, on both backends; failed first with 3.001 s of 3 s on native | `d457714` |
| A peer that stops reading | PASS | `tests/stalls.rs`, plain and TLS on both backends: dropped, its place reused and its request cancelled; a slow reader, a silent stream and a handshake are not. Cost ([performance.md](performance.md), turul-rt `2dc6f69`): no CPU difference shown; on `mcp-long` whole-run notify p99 1.57×, cause not looked into; TLS not measured | `d457714` |
| A client that leaves with its request body unread | PASS | `unread_body_timeout` (30 s, provisional) and reading away a dropped body: `tests/unread.rs` on both backends, plain and TLS, each part broken once and caught | this change |
| TCP user timeout and the server's write timeout | PASS on Linux | 9900X, loopback, plain, both backends: a client's send to a peer that never reads ends after 30 s (`ETIMEDOUT`), and waits with the timeout off; a server at defaults keeps a stalled reader until `write_timeout`, or for ever with it off; with `accept_user_timeout` set it cuts first. TLS, silent peers and the wait for retransmission to give up are not tested. The six cases are not in the suite: they take minutes | `turul-http` `0804ea7`, turul-rt `6c4c596` |
| Adopt turul-rpc 0.2.6 in the RPC examples | PASS | `typed` handlers, `turul_rpc::prelude`, `SessionContext::new`; the batch facade is not used, since it would have the example assemble replies itself; both examples' tests on both backends | this change |
| An `agent` row shows that its work was done (ADR-001 D13): reply checked before it is offered, the length of every reply, a probe under load, server counts reconciled, loads versioned, revisions and settings in the row | PARTIAL | negative tests in `benchmarks/rpc` and `test_verify.py`; rows carry the runtime's own settings (`rt_settings`) | — |
| The benchmark's progress frames are JSON-RPC notifications, as the example's are, from version 2 on | PASS | `progressToken` names the request; changed before any version-2 row was measured | — |
| Strict check of every reply, apart from the measured runs (`ceiling.py check`) | PASS | One run of `a2a-live`, `combined` and `mcp-long` at 50,000/s on both backends: every load asked 200 times, every reply correct, server and client counts equal. On Linux, every reply of every load was read whole before the final comparisons | turul-rt `81947c0`, `78b2e48` |


## The Proposed ADRs

For the maintainer to accept or not. This summarises them; each ADR decides.

| ADR | Settled | Open |
| --- | --- | --- |
| [ADR-003](../adr/ADR-003-browser-and-wasi-host-adapters.md), browser and WASI | both adapters, built and run by `check-wasm.sh` | its "Open" list: failure after the head on WASI, `fetch` in a worker and under a body limit, long bodies through `WasiClient`, reuse of the conformance checks |
| [ADR-004](../adr/ADR-004-http2.md), HTTP/2 | not depending on tokio or tokio-util, and no framing of our own | everything else: no implementation meets its requirements yet; ALPN, the pool, limits and request scope per stream are to be designed |
| [ADR-005](../adr/ADR-005-admission-limits.md), admission limits | D2 to D7 and D9, built with the maintainer's approval | the 30 s values of `write_timeout` and `unread_body_timeout` are provisional |

## Deferred by name

Not worked on while research is parked.

| Item | What is missing |
| --- | --- |
| Performance research | the `a2a-live` 50,000/s tail and cancellation release, held-stream and progress p99, behaviour past capacity, pinned rows of the final comparisons |
| Longer soaks | 30 minutes; the ten-minute overload requirement of turul-rt ADR-001 |
| WebAssembly coverage | a body failing after the head on WASI; a body limit and a worker scope for `fetch`; a long streamed body through `WasiClient`; the client and conformance checks reused on a host; a browser example |
| Framework validation | the A2A and MCP migrations. turul-a2a's own server has been run on these crates for measurement by that repository ([turul-rt's record](https://github.com/aussierobots/turul-rt/tree/main/benchmarks/runtime-contract/traces/a2a-integration)), not verified here; turul-mcp-framework has not. Proxy support and HTTP/2 (ADR-004) have no way through for a client that uses them |
| Multicore | the screen's differences are unconfirmed; 12 cores and unrestricted need a second load machine |
| Streaming producers | the already-ready and externally woken cases are built and not measured |
| Newest-task slot | the private slot was screened only, not confirmed against the shared one |
| Unexplained | three rejected Tokio rows and a run with 25 connection resets on macOS |
| Verification | a public-API report for tokio types, so no tool yet checks that the public API is independent of tokio and the backends; `check-independence.sh` does not resolve the dependency tree with `tls` (looked at by hand on 2027-01-02: tokio with `sync` only, no backend); a pipelined request's client leaving; silent TLS peers under the TCP user timeout; ARM64 |

## Results

The current comparison is in [`performance.md`](performance.md). The rows below were measured against an earlier target (saturation throughput at least Turul Tokio's, CPU at most 1.00×, p99 within 5%) on `reference`, then the default; they are kept as evidence and are not judged against the criteria above. These are short runs on one machine over loopback: they compare servers here and are not deployment capacity.

One row an experiment. Data in `benchmarks/rpc/results/`. Turul Native in these rows means `reference`, the default when they were measured. turul-rt `06e82e8` changed the experimental default to `worker-local-handoff` on `mio-few`, turns of a millisecond and admission from the shared queue; no row here measures it. Medians of five runs unless said; 1,000 clients, 4 server workers, socket meter off.

| | Experiment | Result |
| --- | --- | --- |
| H1 | Saturation, connections open first (`steady.tsv`) | thousand/s and µs CPU: hyper 183 / 21.4, Turul Tokio 178 / 20.4, native 169 / 21.6. Native is 0.95× and 1.06× of Turul Tokio: both targets missed. No failed request |
| H2 | 75,000 a second (`steady-offered.tsv`) | all keep the rate. CPU: hyper 18.6, Turul Tokio 20.9, native 25.8 µs (1.23×). p99: 140, 128, 143 µs (1.12×). No failed request |
| H3 | p99 at saturation | not comparable from 6 s runs: hyper ranged 6.2 to 15.8 ms and Turul Tokio 6.3 to 17.2 ms. The earlier "tokio tail against plain hyper" is withdrawn |
| H4 | Context switches | at saturation Turul Tokio and native make about 260,000 a run, plain hyper 41,000. Consistent; at the offered rate all make 0.76 to 0.89 million. A sample of Turul Tokio puts most mutex waits in per-request cancellation tokens (turul-rt's item) and most of the rest in tokio's timers. Causation of the switches not shown |
| H5 | Peak memory | median 35 MB for native and 54 MB for Turul Tokio, with some runs at 120 to 150 MB resident (hyper at most 47). The extra is memory the server had freed and the macOS allocator kept (M2); live allocations are the same in low and high runs. Why only some runs keep it is unknown |
| H6 | All 1,000 connect at once (`burst.tsv`) | one failure in 15 runs: 15 resets, `reference`. No reset in any run that connected first |
| O1 | Overload: 75,000, 250,000, 75,000 a second, three rounds (`overload.tsv`) | about 105,000 served under overload, p99 6.6 to 6.8 s from queueing. No failure of any class, so nothing was shed (no request reached its 30 s timeout). p99 after against before: within 10% in five of six, native once 157 to 254 µs |
| O2 | Overload by long computing requests, mixed load (`mixed.tsv`, turul-rt `260a6f3`) | every backend fell seconds behind and recovered; 541 cancelling clients failed with reset connections during overload (275 tokio, 264 `mio-few`, 2 `mio`, 7 runs); cause not examined |
| S1 | SSE, 64 streams of 16 events, two runs, socket meter on (`sse.tsv`, at `d689020`) | coalescing on saturated streams: CPU an event 9.8 to 4.5 µs on tokio, writes a stream 17 to 3; gap p99 440 to 1,614 µs. Nothing gained on sparse streams. Stays opt-in |
| R1 | Sharding the cancellation token's parent lock, A/B at turul-rt `69a1adb`, five interleaved rounds (`token-shards.tsv`), for turul-rt | throughput unchanged; context switches 243k to 181k on tokio at saturation, peak memory 34 to 43 MB on native at the offered rate, the rest within spread. Not adopted |
| M1 | Bridge scratch buffer capped at 8 KiB against 64 KiB, A/B, five interleaved rounds (`bridge-buffer.tsv`) | no consistent effect: native peaked at 109 to 135 MB with the small cap. The buffer is not the cause of the peaks (H5); unchanged |
| M2 | What the peak is made of: `vmmap --summary` and `heap` on the server at 1,000 clients, then 6 runs a backend with the allocator returning memory (`MallocSpaceEfficient=1`, server only; `memory-allocator.tsv`), at `710dd7b` | live 27.9 MB in every sample, low or high; dirty up to 88 MB, the difference freed pages in the small zone. Physical footprint peaked above 40 MB in 6 of 12 default runs (to 76 MB) and in none of 12 with the setting (27 to 29 MB), which cost about 20% of throughput, so it is a diagnostic and not adopted. Resident size reads higher than footprint. Not measured on Linux |
| C2 | Native candidates at 1,000 clients, three runs, turul-rt `d2e7305` (`candidates-1000*.tsv`): `reference`, `worker-local`, `-slots`, `-watched`, `-selective`, with Turul Tokio | saturated: Turul Tokio 174k and 20.6 µs; candidates 164k to 168k, 21.4 to 24.1 µs. At 75,000 a second all keep the rate; CPU: Turul Tokio 22.6, candidates 24.3 to 26.7 µs. p99 is bimodal at about 0.15 or 3.5 to 7.5 ms in some runs of four of the six, so three runs do not rank them. No failed request. `borrowed`, `borrowed-slots` and `-handoff` not run |
| C3 | Batch, stream, mixed, cancel and disconnect, 64 clients, three runs, on the current facade, turul-rt `d2e7305` (`facade-64.tsv`) | no failed request. Streams a second: `worker-local` and its variants 29k to 30k, `reference` 23k, Turul Tokio 22k. Batch 77k to 80k and mixed 135k to 144k for all. Release p99 after cancel: median of runs 0.5 to 1.1 ms, single runs to 8 ms; after disconnect 0.9 to 1.2 ms. Cancel and disconnect are the only load in their runs: responsiveness while other load saturates the server is not measured |
| C4 | The other five native candidates, the same way (`candidates-rest-1000*.tsv`): `worker-local-handoff`, `borrowed`, `borrowed-slots`, `owned`, `owned-lending`, with `reference` and Turul Tokio again | saturated: Turul Tokio 178k and 20.4 µs; `reference` 161k and 22.3; `-handoff` 169k and 21.6; `borrowed` and `-slots` 166k and 21.6 to 21.8; `owned-lending` 165k and 23.9; `owned` 120k and 8.9. At 75,000 a second all keep the rate; CPU: Turul Tokio 21.1, `-handoff` 24.8, `borrowed` and `-slots` 25.9, `owned-lending` 24.5, `reference` 26.7, `owned` 11.5 µs. `owned` used about one core at saturation on four workers, which suggests its load stayed on one worker (not verified), so its CPU figures do not compare. p99 bimodal as in C2, `owned` to 51 ms. No failed request |
| B1 | The latest build at turul-rt `d451e1e`: plain hyper, Turul Tokio and `reference` at 1,000 clients, three runs saturated, at 75,000 a second and with all clients connecting at once (`baseline-*.tsv`), and a system call trace | saturated: hyper 184k and 21.3 µs, Turul Tokio 181k and 20.1, `reference` 164k and 24.1 (0.91× Turul Tokio's throughput, 1.20× its CPU). At 75,000 a second all keep the rate; CPU 18.9, 20.9, 26.0 µs (1.24×). Connecting at once: no failed request. Each write costs one `sendto` and one `recvfrom` on both; `reference` also re-arms its poller once. `reference` peaked at 116 MB in the saturated runs (M2). The load client checks every response's status, content type and body, and every stream frame by frame (`benchmarks/rpc/src/lib.rs`, `operate` and `read_events`) |
| Y1 | System calls a socket write, 1,000 clients, `concurrent`, a one-second trace (`syscalls-1000.tsv`) | both: one receive, one send. tokio adds few kernel events (0.03) and lock calls (0.16 mutex, 0.18 ulock); native re-arms its poller once a write (1.0 `kevent`), with 0.15 mutex and 0.24 ulock |
| C1 | Clean build of a consumer, debug / release, seconds (crates), three runs (`compile-times.tsv`) | on tokio 2.0 / 2.6 (37), on native 2.1 / 2.3 (51); before the facade 2.0 / 2.5 (35) and 1.9 / 2.1 (49) |
| K1 | 2-minute soaks, native and tokio (`soak-*.txt`, at `d689020`) | no error, no leaked handler, memory 1.02× and 1.05× |

Later studies, on newer turul-rt revisions and its experimental drivers, are in [`performance.md`](performance.md): the loopback ceiling, fixed rates, mixed load and the native default.

## Limits of this evidence

Loopback, with the load and the server on one machine, so the figures compare servers and are not deployment capacity. The final comparisons are from one Linux x86_64 machine (load on its other die); the studies above are from macOS on Apple silicon. Loads simulate the frameworks' traffic. Benchmarks and concurrency have had no independent reproduction.
