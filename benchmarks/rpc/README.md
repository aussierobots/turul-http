# JSON-RPC over HTTP and SSE

`turul-http-rpc` serves `turul-rpc` 0.2.6 over `turul-http` and `turul-sse` and loads it, with the server and the load in separate processes. The same load can also be dispatched with no transport, which prices the transport by difference.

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

`live ADDR SECONDS STREAMS` is not a workload of `load`: it holds STREAMS streams open, each sent a stamped event every 500 ms, and reports how long the events due after the first 2 s and before the end took to arrive (`delivery_*`, timed from the send) and how long after it was due the server's timer woke to send each (`late_*`), and the two added for each event, from due to read (`due_*`); a stream that ends, skips an event or falls silent is a failure. An event due inside that window and still on its way at the end is waited for and counted in `outstanding`; a stream that has not sent everything due 5 s later is counted in `unfinished`, which `ceiling.py` adds to `live_failures`. Before 2026-12-26 such events were left out, and the window went by when an event was sent, so recorded `live_*` figures can understate a server that was behind at the end.

`ceiling.py agent` offers shapes of agent traffic. `a2a-NNk` and `mcp-long-NNk` are a shape at NN thousand requests a second in all (NN from `RATES`); `a2a-live-NNk` is `a2a-NNk` beside 1,000 live streams; `combined-NNk` is both shapes offered to one server together at NN thousand requests a second in all, the traffic that grows with the rate split half to each, their computing calls at half their own rates, with the live streams. Every figure of an `agent` row is of one window, from `WARM` to half a second before `DURATION`, the held streams' included; rows recorded before 2026-12-31 counted theirs from 2 s to the end. `mcp-stream-19k` and `mcp-stream-28k` are the `mcp` shape's `progress` streamed tool call alone, offered 18,600 and 27,800 times a second, with the control requests and cancelling clients beside it. A row's `offered_per_s` is all that is asked of the server: the loads, the cancelling clients (400 a second) and the probe (20 a second); rows recorded before 2026-12-30 count the loads alone. `WORKERS=auto` sets no worker count, for runs with no limit of the harness's own (leave `SERVER_CPUS` and `WORKER_CPUS` unset); the row's `workers` is what the server reports.

turul-rt's `rpc/` figures are a different measurement and are not this harness's direct series: they run bursts of a thousand tasks in one process, and their `mixed` is an open-loop load. Compare HTTP with `transport=direct` here.

## Evidence

[ADR-001 D13](../../docs/adr/ADR-001-http-streaming-contract.md) says what a row must show. The harness's own load driver (`load`, `direct`, `live`) checks every reply it reads, batches among them. `ceiling.py`, whose loads are offered by `oha`, shows it like this:

- `turul-http-rpc check ADDR PATH BODY` asks once and holds the reply to the one correct answer, by the code that checks the workloads above. No `oha` load is offered to a server it has not passed against.
- `oha` reports the bytes of all the replies it read, which must be the checked length times the number of replies. Where a study records each reply (`fixed`, the short requests of `mixed`, the loads of `agent`), each length is checked too. A reply of the right length with wrong content is found only by the probe's sample.
- `ceiling.py check` is the strict check, apart from the measured runs: each load of a case asked `STRICT` times (200) over eight connections, every request under its own id and every reply read whole, with the cancelling clients and, in the cases that have them, the held streams beside it. The server's counts must equal the clients'.
- A request given up where a load waits for its replies fails the row; only the short requests of `mixed`, cut off at their deadline, may, at most one for each connection.
- A Tokio setting that the runtime's reported settings do not show is refused.
- Tokio is reported as three kinds, never merged (`tokio_kind`): `default`; `settings`, `TURUL_RT_TOKIO_*` alone; and `application`, the server changed to suit Tokio: a second runtime for computing, task classes, or, with `TURUL_RPC_BLOCK_IN_PLACE` in a build with `--features tokio-block-in-place`, non-yielding computation in `turul_rt_tokio::block_in_place`, which is Tokio's alone (RT ADR-013 D11) and which this benchmark imports by exception. Such a server is refused on another backend or beside workers for computation, and its row counts the calls run that way (`done_in_place`): every one that did not yield, or the row fails. Compare it on the computing calls' completion latency, the cancel release times, CPU and equal completed work, as every arm.
- A load driver's time counts only if its operation began while the loads were offered.
- A load driver that fails its own verification fails the row. A cancelling client of the unmeasured first second may leave before its request reaches a handler, while the loads are still opening their connections; those are counted (`cancel_unstarted`), and the handlers that ran and they must add up to the operations. A measured one fails the row.
- `turul-http-rpc probe ADDR SECONDS PATH BODY ...` runs beside an `agent` load, asking 20 times a second in turn and checking each reply as `check` does.
- The server prints what it did when it stops (`done_*`). `verify.py` holds that to what the clients saw in `agent`, `fixed`, `check` and the `oha` cases of `ceiling`. In `mixed` and the load-driver cases of `ceiling`, where the driver checks its own replies, the server must have refused nothing.
- `workload_version` is the version of the load definitions in `ceiling.py`, to be raised whenever a request or a mix changes. `summary.py` never pools two versions, and leaves out a row that is not `validated=yes`, naming why (`invalid=`).
- `build.sh` builds the server with the revisions of this repository and `../turul-rt` in it (`+dirty` if a tree has changes); copies without `.git` pass `TURUL_HTTP_REV` and `TURUL_RT_REV`. A server built any other way reports `unknown`. The same line carries `rt_settings`, what the runtime says it runs with after precedence, so a preset's values are in the row.

A progress frame is a JSON-RPC notification whose `progressToken` is the request's id. Stream figures from before that, whose frames were not notifications, are not comparable with later ones; `run.sh` rows carry no version to say so, only their date and revision.

The `stream` loads of the `agent` study call one of three methods, which send the same bytes: `stream`, whose producer wakes itself before each frame; `stream-ready`, whose frames are all there when asked for; and `stream-woken`, whose frames another task hands over one at a time. The cases named `-ready` and `-woken` differ from their namesake in that alone.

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
benchmarks/rpc/build.sh                       # the binary ceiling.py measures, with its revisions in it
benchmarks/rpc/ceiling.py ceiling|fixed|mixed|agent|check # loopback limit, fixed rates, mixed and agent-shaped load; usage in the file
benchmarks/rpc/linux.sh DIR STAGE              # the fixed-rate and agent studies on Linux with pinned cores, below
```

The measurements need a quiet machine. To measure fixed revisions while either working tree moves, run the scripts from clones of the two repositories side by side, as `scripts/check-pinned.sh` makes them.

`window_cpu_s` is the serving process's CPU time over the measured window, `window_ops` the operations it finished in that window, and `cpu_us_per_op` one divided by the other. `total_cpu_s` is the process's over its whole life, start and idle time included. Over HTTP that process is the server; dispatched directly it is the one process, load and dispatch.

A server started with `serve WORKERS COALESCE` joins a stream's frames into writes (`Body::coalesce`); in `run.sh` that is a server named with `+coalesce`.

"Touched" compile times rebuild only the consumer after its own source changes. They say nothing about rebuilding after a change to a library.

## On Linux, with pinned cores

On macOS a thread cannot be pinned, and on a chip with two kinds of core a run's share of each moves ([`performance.md`](../../docs/plans/performance.md), Core types), so the tuning is redone on Linux from the start. Nothing measured on macOS is carried over: not the load levels, the best settings or the ranking.

**Machine.** Bare metal, not a virtual machine; at least 8 physical cores (4 for the server, the rest for the load); nothing else running. `cpufreq` governor `performance` and, where the machine allows it, turbo off, both set by whoever owns the box (`sudo cpupower frequency-set -g performance`). A raised open-file limit (`ulimit -n 65536`). Rust from rustup (the toolchain file picks the version), `python3` with `sqlite3`, `taskset` and `lscpu` (util-linux), and `oha` (`cargo install oha --locked`).

**Checkouts.** `turul-rt` beside `turul-http`, both from GitHub. The script clones them again into its work directory and builds turul-rt at `ci/turul-rt.rev`.

```bash
git clone git@github.com:aussierobots/turul-http.git && git clone git@github.com:aussierobots/turul-rt.git
cd turul-http
run() { benchmarks/rpc/linux.sh ~/turul-bench "$1"; }
run setup      # builds three servers, chooses core sets, writes results/host.txt
run smoke      # every setting once; stops on any failure
run capacity   # echo as fast as it will go, and mcp-long in steps
export LOW=... HIGH=... MCP_LOW=... MCP_HIGH=...
run aa         # the default native server against itself
run screen
export NATIVE=... TOKIO=...
run compare    # and fixed, mixed
```

**Method, in order.** Each step decides an input of the next.

1. **Loads.** From `capacity`: `LOW` about a third and `HIGH` about two thirds of the smaller echo rate; `MCP_HIGH` the highest `mcp-long` step where both servers keep `rate_ratio` 1 with `cores` below about three quarters of the workers, `MCP_LOW` half of it. Whole thousands. An `mcp-long` request costs far more than an echo, so echo's capacity says nothing about its loads. Check that the load cores were not the limit: run `capacity` again with fewer `LOAD_CPUS` and a `TAG`, and see that the rate does not move.
2. **Noise.** `aa` gives the ratio and interval between a server and itself on the shapes and loads that will be compared. A later difference no larger is not a difference. If the same server's p99 differs by more than a few per cent, fix the machine before going on.
3. **Screen.** Each line of the two lists changes one setting from a runtime's default, or for a few Tokio lines a known combination; `tokio-unstable` is the unstable build with no setting. Read the summary over `native` for native's settings and over `tokio` for Tokio's, p50 as well as p99, CPU a request and context switches. Combine only settings that helped alone, by adding a line to the lists in the script.
4. **Freeze, then compare.** Pick one setting a runtime, stable and `tokio_unstable` Tokio reported apart (`compare` once for each). Only these rows are judged against the criteria in [`park-review.md`](../../docs/plans/park-review.md). `fixed` and `mixed` repeat the fixed-rate and mixed studies with the same pair.

**Cores.** The server has physical cores of one last-level cache and the load has the others: on a two-die AMD part, one die each. `turul-rt`'s runs on the same machine use the same sets (`cpus` in the work directory), and the two do not measure at once.

**Settings of the harness.** `WORKER_CPUS` pins one server worker to each CPU named, where the default holds the server's threads to the set; a result can depend on which, so say it beside the rows. `CONTROL_RATE` is the control requests a second, 100 unless set: the first 2 s are not counted, so a p99 over an 8 s run at 100 rests on about 6 samples, and 500 gives 30.

**Time.** A run is about 20 s: `screen` is about 500 runs, three hours; `compare` 80; `aa` 80.

A case offered more than a server can do shows `rate_ratio` below 1: it is overload, not a comparison at equal work. To see where time goes, attach `perf stat -p PID` or `perf sched record -p PID` to the server during a run; the script does not. A result that goes into git goes in `results/` with `linux` in its name, with `host.txt`; the macOS rows stay for comparison.

The load and the server still share memory and the loopback path of one machine. `ceiling.py` can run the server on a second machine (`REMOTE`, `BIND`; `fixed` only).

## Results

Current figures and what they do not show are in [`docs/plans/performance.md`](../../docs/plans/performance.md); the rows and each run's revisions are in [`results/`](results/). `Body::coalesce` is opt-in; what it costs is in [ADR-001](../../docs/adr/ADR-001-http-streaming-contract.md), D3.

A request whose handler reads its body wakes its own connection task once, because `hyper` feeds the body through a channel that the same task reads; a request with no body, or one left unread, does not (`results/self-wake.tsv`).
