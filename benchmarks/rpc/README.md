# JSON-RPC over HTTP and SSE

`turul-http-rpc` serves `turul-rpc` 0.2.5 over `turul-http` and `turul-sse` and loads it, with the server and the load in separate processes. The same load can also be dispatched with no transport, which prices the transport by difference.

## Workloads

There is one definition for both transports (`src/lib.rs`): the same bodies, request ids, checks and operations in flight.

| Workload | One operation | Clients | Direct |
| --- | --- | --- | --- |
| `unary` | one `echo` request | 1 | yes |
| `concurrent` | one `echo` request | ACTIVE | yes |
| `notify` | one notification, answered `202` over HTTP | ACTIVE | yes |
| `batch` | one body of ten `echo` requests | ACTIVE | yes |
| `stream` | sixteen frames: fifteen of progress, then the result | ACTIVE | yes |
| `mixed` | a `work` request that computes briefly, one in twenty a hundred times as long | ACTIVE | yes |
| `disconnect` | a stream the client leaves after its first frame | ACTIVE | no |
| `cancel` | a request the client gives up on after 100 ms while its handler waits | ACTIVE | no |
| `ticks` | a stream whose sixteen frames are sent 2 ms apart, each stamped with when | ACTIVE | no |

A direct operation yields to the runtime once and then calls the dispatcher, and for a stream serialises each frame. It has no SSE encoding, channel, socket or HTTP.

turul-rt's `rpc/` figures are a different measurement and are not this harness's direct series: they run bursts of a thousand tasks in one process, and their `mixed` is an open-loop load. Compare HTTP with `transport=direct` here.

## Kinds of load

| `load` | Operations start | What the figures mean |
| --- | --- | --- |
| `closed` | when the client's last one is answered | `per_s` is the capacity at that number of clients |
| `paced` | at 400 a second in all (`disconnect`, `cancel`: each closes a connection) | `per_s` is the pace, not a capacity, and the latency of `cancel` is its 100 ms give-up |
| `offered` | on a fixed schedule, the same for every server, whatever it does (not for a workload that paces itself: `ticks`, `disconnect`, `cancel`) | latency counts from the scheduled arrival, so waiting behind a slow operation counts; `per_s` below `offered_per_s` means the server did not keep up |

## Times

p50 and p99 in µs, `-` where a workload has none.

| Columns | From | To |
| --- | --- | --- |
| `first_*` | sending a streamed request | reading its first event |
| `gap_*` | reading one event | reading the next of the same stream |
| `delivery_*` (`ticks`) | the server sending a frame | the client reading it, on the one machine's monotonic clock |
| `release_*` (`disconnect`, `cancel`) | the client leaving or giving up | the server releasing the work |

A timer may fire late (tokio's are kept to the millisecond), so the spacing of `ticks` frames is the server's timer as much as its transport.

## What a run must show

- Every operation has request ids of its own. A reply must be, byte for byte, the one expected for them; the expected replies are checked against the JSON-RPC messages they have to be.
- A stream must be its sixteen events in order and not one byte more.
- After the load, the server must report no request or stream task still running and as many waiting handlers released as entered. For `cancel` and `disconnect` it must have entered one for every operation, and for `notify` have handled every notification sent.

The load driver exits non-zero otherwise, and `run.sh` stops there. A server that cannot say what it did does not pass.

## Running

```bash
cargo test -p turul-http-rpc                  # every workload on both transports, and that wrong answers fail
benchmarks/rpc/run.sh                         # rpc.tsv, rpc.env
benchmarks/rpc/run.sh offered                 # offered.tsv, offered.env
COUNTERS=1 benchmarks/rpc/run.sh              # a scheduler's own counts in each row (writes, polls, queue operations, wake-ups)
benchmarks/rpc/compile_times.sh SCRATCH_DIR   # compile-times.tsv: check and build, clean and after a touch
benchmarks/rpc/profile.sh OUT_DIR             # where the CPU goes: by kind of work, and syscalls per operation
benchmarks/rpc/syscalls.sh OUT.tsv            # the system calls for each socket write, by name
benchmarks/rpc/self-wake.sh NEW_DIR           # whether a connection's task wakes itself, with a probe patched in
```

The measurements need a quiet machine. To measure fixed revisions while either working tree moves, run the scripts from clones of the two repositories side by side, as `scripts/check-pinned.sh` makes them.

`window_cpu_s` is the serving process's CPU time over the measured window, `window_ops` the operations it finished in that window, and `cpu_us_per_op` one divided by the other. `total_cpu_s` is the process's over its whole life, start and idle time included. Over HTTP that process is the server; dispatched directly it is the one process, load and dispatch.

A server started with `serve WORKERS COALESCE` joins a stream's frames into writes (`Body::coalesce`); in `run.sh` that is a server named with `+coalesce`.

"Touched" compile times rebuild only the consumer after its own source changes. They say nothing about rebuilding after a change to a library.

## Results

The tables below were measured with 64 clients before turul-rt's application facade, and are kept for that. Current figures, at 1,000 clients on the facade with a plain hyper control, are in [`docs/plans/park-review.md`](../../docs/plans/park-review.md).

Measured 2026-12-22 at turul-http `d086efe` with turul-rt `c4f60e0`, clean clones, on an Apple M5 Max (18 logical CPUs), macOS 27.3, rustc 1.100.1. Data and environment are in [`results/`](results/). Medians of three runs. One machine, loopback, load and server sharing its cores: these compare servers here and are not capacity figures for a deployment. All rows verified, with no failures and no handler left behind. `owned` and `owned-lending` are left out because the server places no work; `borrowed` and `borrowed-slots` were not run.

**These replace all earlier figures.** Earlier CPU per operation divided CPU sampled over one interval by operations counted over another. The earlier statement that the `-slots` candidates are faster streamers is withdrawn (see below), and so are the earlier first-event and tail comparisons under closed load as statements about latency: at an equal offered load they mostly disappear.

### Saturation: closed load over HTTP

Thousands of operations a second / server CPU µs for each.

| Server | `unary` | `concurrent` | `notify` | `batch` | `stream` | `mixed` |
| --- | --- | --- | --- | --- | --- | --- |
| tokio | 32.8 / 19.7 | 168 / 20.7 | 178 / 19.5 | 81 / 48 | 22.2 / 156 | 139 / 26.2 |
| reference | 30.6 / 24.9 | 172 / 21.1 | 176 / 20.6 | 79 / 49 | 22.5 / 163 | 140 / 26.5 |
| worker-local | 30.5 / 25.0 | 155 / 22.2 | 165 / 20.7 | 79 / 50 | 28.0 / 133 | 133 / 27.4 |
| worker-local-slots | 30.7 / 25.2 | 154 / 22.4 | 163 / 21.0 | 78 / 50 | 33.9 / 110 | 133 / 27.5 |
| worker-local-handoff | 29.7 / 21.8 | 154 / 22.5 | 165 / 20.7 | 79 / 50 | 28.6 / 132 | 131 / 27.7 |
| worker-local-watched | 33.4 / 16.5 | 154 / 22.5 | 165 / 20.9 | 78 / 50 | 28.2 / 134 | 131 / 27.6 |

With no transport, tokio does 286k `unary` at 4.5 µs, 1.20M `concurrent` at 3.2, 2.13M `notify` at 1.7, 109k `batch` at 36, 432k `stream` at 8.0 and 279k `mixed` at 14.2 (CPU includes the load).

`worker-local-watched` is the one change on short requests: with one request in flight it serves about as much as tokio on 16% less CPU, and 9% more than the other first-party candidates on a third less. With 64 it is like the other first-party candidates.

### Equal offered load over HTTP

Latency from the scheduled arrival, p50 / p99 in µs. Every server kept the offered rate.

| Load (per second) | tokio | reference | worker-local | slots | handoff | watched |
| --- | --- | --- | --- | --- | --- | --- |
| `concurrent` 75,000 | 63 / 127 | 78 / 158 | 78 / 154 | 80 / 177 | 83 / 208 | 80 / 167 |
| `concurrent` 115,000 | 386 / 804 | 474 / 963 | 486 / 883 | 495 / 970 | 474 / 938 | 508 / 947 |
| `stream` 11,000 | 102 / 154 | 94 / 150 | 96 / 154 | 90 / 149 | 94 / 141 | 116 / 172 |
| `stream` 16,000 | 105 / 184 | 103 / 191 | 104 / 191 | 101 / 183 | 99 / 179 | 112 / 214 |
| `mixed` 65,000 | 72 / 359 | 73 / 325 | 75 / 330 | 74 / 325 | 75 / 328 | 80 / 349 |
| `mixed` 97,000 | 147 / 458 | 184 / 486 | 190 / 489 | 183 / 474 | 192 / 492 | 200 / 501 |

- tokio's CPU per operation is lower on `concurrent` (21 to 23 µs against 26 to 28) and `mixed` 65,000 (31 against 35 to 38).
- A stream's first event arrives in 53 to 65 µs (p50) on every server. Under closed load the first-party candidates' figures are 1.7 to 2.1 ms against tokio's 0.7: that is queueing at saturation, not a slower path.
- `watched` has the highest `stream` latency at both rates (p50 116 and 112 µs).

### Cancellation

These runs gave up after 20 ms; the patience is 100 ms now, so that a slow connect cannot beat the request. Time from the client leaving to the server releasing the work, p50 / p99 µs, at 393 a second on every server.

| | tokio | reference | worker-local | slots | handoff | watched |
| --- | --- | --- | --- | --- | --- | --- |
| `cancel` | 264 / 591 | 298 / 735 | 309 / 586 | 248 / 712 | 264 / 1046 | 262 / 570 |
| `disconnect` | 303 / 1049 | 325 / 1274 | 405 / 1202 | 386 / 1060 | 400 / 1245 | 410 / 1329 |

### Streams: writes, coalescing and scheduler batching

A stream's producer here yields before each frame (`stream`, saturated) or sends frames 2 ms apart (`ticks`, sparse). Without coalescing every server writes about 17 times a stream of sixteen frames, except `reference` (16.1) and `worker-local-slots` (13.4). The `-slots` saving is a scheduling fault: a task that yields takes its worker's empty slot back and runs again before the connection task it has just woken. turul-rt has changed it since (`eb82a73`); these figures were not measured again. It is not a property of the transport.

Explicit coalescing (`serve 4 16384`, `Body::coalesce`), saturated `stream`, 64 at a time:

| Server | writes/stream | streams/s (thousands) | CPU µs/stream | first event p50 µs | stream p50 / p99 µs | gap p99 µs |
| --- | --- | --- | --- | --- | --- | --- |
| tokio | 17.0 → 3.0 | 22.2 → 46.7 | 156 → 73 | 708 → 288 | 2864/5607 → 1332/2866 | 447 → 1629 |
| worker-local | 17.0 → 3.0 | 28.0 → 51.8 | 133 → 68 | 2089 → 1139 | 2270/2858 → 1232/1430 | 63 → 125 |
| worker-local-slots | 13.4 → 6.5 | 33.9 → 51.7 | 110 → 71 | 1729 → 1172 | 1876/2243 → 1234/1429 | 65 → 59 |

Where coalescing does not help:

- **Sparse streams** (`ticks`): writes stay at 17. CPU a stream is unchanged on tokio (326 → 325 µs) and higher on `worker-local` (322 → 370) and `-slots` (302 → 364); the first event is later there too (509 → 749 and 579 → 680 µs p50).
- **Offered load below saturation**: at `stream` 11,000 and 16,000 it saves 13 to 18% of CPU on tokio and nothing on `worker-local` or `-slots`.
- **Frames ready together** already share one write without it. In exploratory runs, not in `results/`, a producer that did not yield wrote twice a stream on tokio, `worker-local` and `-slots`.

So it pays for a saturated server whose producers yield between frames they could have had ready. It is off by default.

On `ticks`, `watched` also differs without coalescing: frames arrive 2.07 ms apart against 2.42, delivery is 58 µs (p50) against 137, and CPU a stream is 383 µs against 322.

### Scheduler counts

For each operation, from `results/counts.tsv` (`COUNTERS=1`; `reference` has no counters).

| Server, workload | runs of a task | wake requests | wake-ups | woken for nothing |
| --- | --- | --- | --- | --- |
| worker-local, `unary` | 2 | 4 | 3 | 2 |
| -slots, `unary` | 2 | 4 | 3 | 2 |
| handoff, `unary` | 2 | 2 | 2 | 1 |
| watched, `unary` | 2 | 1 | 1 | 0 |
| worker-local, `stream` | 37 | 74 | 0.01 | 0 |
| -slots, `stream` | 32.5 | 65 | 0.01 | 0 |
| watched, `stream` | 37 | 37 | 0.01 | 0 |

No task was stolen in any of these. A saturated stream costs almost no wake-ups on any of them.

### Why short requests make more system calls on native

Each request whose handler reads its body wakes its own connection task once, from inside the task's poll: `hyper` feeds the body through a channel read by the same task. Requests with no body, or one left unread, do not (`results/self-wake.tsv`, made by `self-wake.sh`). The task therefore runs twice a request.

Calls per socket write with one request in flight (`results/syscalls.tsv`):

| Call | tokio | reference, worker-local, handoff | watched |
| --- | --- | --- | --- |
| `recvfrom` that would block | 0 | 4 | 4 |
| `recvfrom` and `sendto` that succeed | 2 | 2 | 2 |
| `kevent` wait / notify / modify | 1.4 / 0 / 0 | 2 / 1 / 1 | 2 / 1 / 1 |
| condition variable wait and signal | 2 | 2 | 0.2 |

Selective wake-up (`watched`) removes the second worker's wake-up and, with it, most of the CPU difference. It does not remove the calls the socket adapter and the reactor make: four reads that would block and two changes to the poller for each request. Those are turul-rt's native socket adapter's to change.

### Where the CPU goes

Time Profiler shares under closed load with 64 clients (1 for `unary`), µs of server CPU for one operation; data in [`results/profile/`](results/profile/).

| Cost | `unary` tokio | `unary` worker-local | `concurrent` tokio | `concurrent` worker-local | `stream` tokio | `stream` worker-local |
| --- | --- | --- | --- | --- | --- | --- |
| Total | 18.8 | 24.3 | 20.6 | 23.6 | 162 | 139 |
| Socket write | 2.2 | 2.1 | 4.5 | 3.9 | 75 | 68 |
| Socket read | 1.9 | 3.2 | 4.2 | 6.2 | 3.8 | 15 |
| Reactor | 3.3 | 5.1 | 0.5 | 2.0 | 3.7 | 3.0 |
| Locks and wake-up | 3.1 | 4.8 | 2.0 | 1.9 | 20 | 11 |
| Scheduler | 1.1 | 1.4 | 1.3 | 0.9 | 16 | 6.5 |
| Allocation | 1.8 | 1.9 | 2.1 | 2.4 | 9.2 | 8.2 |
| JSON | 2.3 | 2.1 | 2.2 | 2.5 | 7.4 | 5.7 |
| HTTP protocol (hyper) | 1.3 | 1.3 | 1.7 | 1.6 | 8.9 | 7.1 |
| Clock reads | 1.0 | 1.5 | 1.0 | 1.1 | 9.9 | 8.3 |
| System calls (number) | 5.6 | 12.0 | 2.5 | 7.6 | 23 | 41 |

A stream's cost is mostly its socket writes. A sample is filed by the call at the top of its stack, or else by the nearest caller in a known layer (`profile.py`).

### Not measured

A producer that sends in bursts with idle gaps; fairness between clients beyond the latency percentiles above; more than one machine.

### Compile times

Seconds for a clean `cargo build`, debug / release, median of three, with the number of crates built.

| Consumer | Seconds | Crates |
| --- | --- | --- |
| `turul-sse` with `stream` | 1.6 / 1.7 | 24 |
| `turul-http` without a backend | 1.6 / 1.6 | 23 |
| `turul-http` on tokio | 2.0 / 2.5 | 35 |
| `turul-http` on native | 1.9 / 2.1 | 49 |
| RPC, HTTP and SSE on tokio | 2.7 / 3.2 | 55 |
| RPC, HTTP and SSE on native | 2.7 / 3.1 | 68 |
