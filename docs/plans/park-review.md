# Pre-park review: HTTP and SSE

Status of each item is PASS, FAIL, DEFERRED or UNVERIFIED, with the evidence and the revision it was taken at. Parking is not complete until the maintainer's independent review. The runtime side, and the causes of runtime costs (reactor, wake-ups), are in turul-rt's `docs/plans/park-review.md`.

## Items

| Item | Status | Evidence | Revision |
| --- | --- | --- | --- |
| ADR-001 and ADR-002 agree with the runtime ADRs | UNVERIFIED | written against turul-rt ADR-013; not rechecked since it changed | |
| Preludes name no backend | PASS | `check-independence.sh`, `tests/prelude.rs` | `703f5f7` |
| Builders, selection and socket ownership consistent | PASS | `tests/two_runtimes.rs` | `703f5f7` |
| No backend selection in examples or harnesses | PASS | `check-independence.sh` | `703f5f7` |
| Safe Rust | PASS | `check-lints.sh`; the hosted workflow has not run | `703f5f7` |
| Tests derived from the ADRs | UNVERIFIED | ADR-002's confirmation tests exist; no clause-by-clause mapping | |
| HTTP throughput, 1,000 clients and 4 server workers | UNVERIFIED | not measured on the facade | |
| SSE throughput, cost, latency and coalescing | UNVERIFIED | existing figures predate the facade | |
| Short comparative soaks, overload and recovery | UNVERIFIED | not run | |
| 30-minute soaks | DEFERRED | the maintainer limits these first tests to short runs | |
| Packaging of `turul-http` and `turul-sse` | DEFERRED | approved; follows the current push | |
| CI, pins, badges, documents | UNVERIFIED | changes not yet pushed | |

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
