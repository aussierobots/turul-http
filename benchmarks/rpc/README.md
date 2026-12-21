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
| `cancel` | a request the client gives up on after 20 ms while its handler waits | ACTIVE | no |
| `ticks` | a stream whose sixteen frames are sent 2 ms apart, each stamped with when | ACTIVE | no |

A direct operation yields to the runtime once and then calls the dispatcher, and for a stream serialises each frame. It has no SSE encoding, channel, socket or HTTP.

turul-rt's `rpc/` figures are a different measurement and are not this harness's direct series: they run bursts of a thousand tasks in one process, and their `mixed` is an open-loop load. Compare HTTP with `transport=direct` here.

## Kinds of load

| `load` | Operations start | What the figures mean |
| --- | --- | --- |
| `closed` | when the client's last one is answered | `per_s` is the capacity at that number of clients |
| `paced` | at 400 a second in all (`disconnect`, `cancel`: each closes a connection) | `per_s` is the pace, not a capacity, and the latency of `cancel` is its 20 ms give-up |
| `offered` | on a fixed schedule, the same for every server, whatever it does | latency counts from the scheduled arrival, so waiting behind a slow operation counts; `per_s` below `offered_per_s` means the server did not keep up |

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

Measured 2026-12-21 and 22 at turul-http `fc72f34` with turul-rt `5a0bbb6`, both clean clones, on an Apple M5 Max (18 logical CPUs), macOS 27.3, rustc 1.100.1. Data and environment are in [`results/`](results/). Medians of five runs (closed and paced) or three (offered). One machine, loopback, load and server sharing its cores: the figures compare servers and transports here and are not capacity figures for a deployment. All 616 load rows verified, with no failures and no handler left behind. Only the reactor native driver was measured, and `owned` and `owned-lending` are left out because the server places no work.

### What HTTP costs (tokio)

| Workload | HTTP ops/s | Direct ops/s | HTTP server CPU µs/op | Direct CPU µs/op, load included |
| --- | --- | --- | --- | --- |
| `unary` | 33,200 | 289,000 | 21 | 4.9 |
| `concurrent` | 168,000 | 1,220,000 | 23 | 3.5 |
| `notify` | 177,000 | 2,210,000 | 22 | 1.9 |
| `batch` (ten requests) | 82,000 | 111,000 | 51 | 40 |
| `stream` (sixteen frames) | 22,000 | 440,000 | 174 | 8.5 |
| `mixed` | 135,000 | 247,000 | 30 | 18 |

Direct latencies are not compared: they follow the order the scheduler happens to run its tasks in.

### Servers, closed load over HTTP

Thousands of operations a second, and server CPU µs for each.

| Server | `unary` | `concurrent` | `notify` | `batch` | `stream` | `mixed` |
| --- | --- | --- | --- | --- | --- | --- |
| tokio | 33.2 / 21 | 168 / 23 | 177 / 22 | 82 / 51 | 22.0 / 174 | 135 / 30 |
| reference | 31.0 / 27 | 167 / 24 | 176 / 23 | 79 / 55 | 22.5 / 179 | 139 / 29 |
| borrowed | 30.6 / 27 | 154 / 25 | 166 / 23 | 78 / 55 | 28.6 / 146 | 130 / 31 |
| worker-local | 30.8 / 27 | 155 / 25 | 165 / 23 | 79 / 54 | 28.9 / 145 | 130 / 31 |
| borrowed-slots | 30.7 / 27 | 156 / 25 | 164 / 23 | 78 / 54 | 35.1 / 120 | 131 / 31 |
| worker-local-slots | 30.7 / 27 | 157 / 24 | 164 / 23 | 79 / 53 | 35.1 / 120 | 130 / 31 |
| worker-local-handoff | 30.0 / 24 | 155 / 24 | 166 / 23 | 79 / 54 | 28.3 / 146 | 130 / 31 |

- The `-slots` streaming figures come from a scheduling fault, not from a faster handover. This harness's producer yields before each frame; under `-slots` a task that yields takes its worker's empty slot back and runs again before the connection task it has just woken, so more frames are queued by the time that task writes. Later exploratory runs at turul-rt `975d7a4`, not in `results/`, counted 13.4 socket writes a stream against 17 for `worker-local` and tokio. With yielding tasks sent to the queue instead (a throwaway patch of turul-rt), `worker-local-slots` writes and costs what `worker-local` does. turul-rt records this as a known issue. With a producer that does not yield between frames, tokio, `worker-local` and `worker-local-slots` all write twice a stream.
- On the short requests tokio does as much as any server or more, except that `reference` is 3% ahead on `mixed`.

`disconnect` and `cancel` ran at their pace of 391 a second on every server, and every handler and stream task was released. A `disconnect` took a median 2.2 ms (a connection and the first frame); a `cancel` took its 20 ms give-up and about 2 ms more.

### Offered load over HTTP

Latency from the scheduled arrival, p50 / p99 in µs. Every server kept the offered rate to within 0.6%.

| Load (per second) | tokio | reference | worker-local-slots |
| --- | --- | --- | --- |
| `concurrent` 75,000 | 63 / 4,100 | 77 / 4,300 | 78 / 6,500 |
| `concurrent` 115,000 | 480 / 35,000 | 520 / 46,000 | 520 / 56,000 |
| `stream` 11,000 | 99 / 5,500 | 94 / 6,200 | 89 / 2,200 |
| `stream` 16,000 | 100 / 28,000 | 100 / 26,000 | 99 / 4,500 |
| `mixed` 65,000 | 75 / 4,300 | 74 / 5,100 | 75 / 5,100 |
| `mixed` 97,000 | 160 / 30,000 | 190 / 26,000 | 180 / 44,000 |

- At `concurrent` 115,000 the order of the tails held in all three runs: tokio, then `reference`, then `worker-local-slots`.
- At `stream` 16,000 the p99 of every run of both `-slots` candidates was under 6 ms, and of every tokio run over 23 ms. `reference` had two runs like tokio's and one at 0.2 ms.
- The `mixed` 97,000 tails differ by more between runs of one server than between servers. They rank nothing.
- Offered runs are driven by the native build: tokio's timers fire 1 to 2 ms late, which would be counted as latency.

### Where the CPU goes

Time Profiler shares of the server's on-CPU samples under closed load with 64 clients (1 for `unary`), with system calls and CPU counted in a run without the profiler. Measured at turul-http `49fea1c`; data in [`results/profile/`](results/profile/). µs of server CPU for one operation:

| Cost | `unary` tokio | `unary` worker-local | `concurrent` tokio | `concurrent` worker-local | `stream` tokio | `stream` worker-local |
| --- | --- | --- | --- | --- | --- | --- |
| Total | 19.2 | 23.9 | 20.8 | 22.1 | 159 | 137 |
| Socket write | 2.4 | 2.4 | 4.3 | 3.9 | 76 | 71 |
| Socket read | 2.1 | 2.9 | 3.9 | 6.0 | 4.1 | 14.7 |
| Reactor (waiting and registering) | 3.6 | 5.3 | 0.5 | 2.0 | 3.5 | 3.6 |
| Locks and wake-up | 3.4 | 4.3 | 1.9 | 1.8 | 18.9 | 9.2 |
| Scheduler | 0.9 | 1.8 | 1.3 | 0.7 | 15.6 | 5.3 |
| Allocation | 1.5 | 1.8 | 2.4 | 2.0 | 10.1 | 8.1 |
| JSON encoding and decoding | 2.1 | 2.3 | 2.5 | 2.0 | 6.4 | 5.4 |
| SSE framing | 0 | 0 | 0 | 0 | 2.2 | 1.4 |
| HTTP protocol (hyper) | 1.2 | 1.0 | 1.7 | 1.6 | 7.2 | 6.4 |
| Clock reads | 1.3 | 1.3 | 0.9 | 0.9 | 9.0 | 7.7 |
| System calls | 5.5 | 11.9 | 2.6 | 7.5 | 23 | 42 |

- **A stream's cost is its socket writes.** They are about half of the server's CPU for a stream of sixteen frames, and tokio makes 23 system calls a stream, which fits one write for each frame. JSON and SSE encoding together are about 5%. Frames that are ready together already share a write; this harness's producer yields before each one, so they are not ready together.
- The same stream costs 7 to 10 µs when dispatched with no transport, mostly JSON and allocation.
- On short requests the reactor and wake-ups are a third of tokio's `unary` CPU and 40% of `worker-local`'s. The native servers make two to three times tokio's system calls on `unary` and `concurrent`.

A sample is filed by the call at the top of its stack, or else by the nearest caller in a known layer (`profile.py`), so a layer's figure excludes the allocation, copying and system calls made on its behalf.

### Compile times

Seconds for a clean `cargo build`, debug / release, with the number of crates built.

| Consumer | Seconds | Crates |
| --- | --- | --- |
| `turul-sse` with `stream` | 1.6 / 1.7 | 24 |
| `turul-http` without a backend | 1.6 / 1.6 | 23 |
| `turul-http` on tokio | 2.0 / 2.5 | 35 |
| `turul-http` on native | 1.9 / 2.0 | 49 |
| RPC, HTTP and SSE on tokio | 2.7 / 3.0 | 55 |
| RPC, HTTP and SSE on native | 2.7 / 3.0 | 68 |

[`preliminary/`](preliminary/README.md) holds a first run, made before the load driver checked what these did. It is not to be cited.
