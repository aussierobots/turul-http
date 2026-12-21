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

A direct operation yields to the runtime once and then calls the dispatcher, and for a stream serialises each frame. It has no SSE encoding, channel, socket or HTTP.

turul-rt's `rpc/` figures are a different measurement and are not this harness's direct series: they run bursts of a thousand tasks in one process, and their `mixed` is an open-loop load. Compare HTTP with `transport=direct` here.

## Kinds of load

| `load` | Operations start | What the figures mean |
| --- | --- | --- |
| `closed` | when the client's last one is answered | `per_s` is the capacity at that number of clients |
| `paced` | at 400 a second in all (`disconnect`, `cancel`: each closes a connection) | `per_s` is the pace, not a capacity, and the latency of `cancel` is its 20 ms give-up |
| `offered` | on a fixed schedule, the same for every server, whatever it does | latency counts from the scheduled arrival, so waiting behind a slow operation counts; `per_s` below `offered_per_s` means the server did not keep up |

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
benchmarks/rpc/compile_times.sh SCRATCH_DIR   # compile-times.tsv: check and build, clean and after a touch
benchmarks/rpc/profile.sh OUT_DIR             # where the CPU goes: by kind of work, and syscalls per operation
```

The measurements need a quiet machine. To measure fixed revisions while either working tree moves, run the scripts from clones of the two repositories side by side, as `scripts/check-pinned.sh` makes them.

`cpu_s` over HTTP is the server process's over the load, which includes the idle second in which handlers stop. For a direct run it is the whole process's, load and dispatch.

"Touched" compile times rebuild only the consumer after its own source changes. They say nothing about rebuilding after a change to a library.

## Results

[`preliminary/`](preliminary/README.md) holds a first run that is not to be cited.
