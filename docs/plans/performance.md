# HTTP performance

> **Every `agent` figure here is from version 1 of the loads** (`a2a`, `a2a-live`, `mcp`, `mcp-long` and `combined`, in this document and in the rows it cites). Their `stream` and `progress` loads posted `echo` to the streaming path and were answered with one `-32601` error event and status 200, counted as success. Those figures are **withdrawn**. The other figures from the same runs, CPU among them, were taken under a lighter load than the one named, so **every qualification that rests on them is provisional**, passed or failed. Held events (`live`, `ticks`) and the harness's own workloads streamed for real. The rows are kept. What a row must now show is [ADR-001 D13](../adr/ADR-001-http-streaming-contract.md); [the three comparisons](#the-three-comparisons) are measured again, on version 4.
>
> **The `mcp` shapes of versions 1 to 3 follow MCP 2025-11-25**: they send client notifications, which MCP 2026-07-28 does not have over Streamable HTTP. That covers `mcp`, `mcp-busy`, `mcp-long`, `mcp-heavy` and `combined`. Version 4 sends none; [the three comparisons](#the-three-comparisons) are on it.

## The three comparisons

Native's default against Tokio's default, a named profile against Tokio's default, and a profile against stable Tokio tuned for the load are reported apart ([`park-review.md`](park-review.md)). The runs that answer them are on version 4 of the loads: 2026-12-29, this repository's harness at `b452cee` on turul-rt `4843717`, one binary for every server, Linux 9900X, four workers held to four processors and unpinned, ten paired rounds, every row validated. turul-rt holds the rows and the arms: [against Tokio's defaults](https://github.com/aussierobots/turul-rt/tree/main/benchmarks/runtime-contract/traces/corrected-defaults) and [tuned against tuned](https://github.com/aussierobots/turul-rt/tree/main/benchmarks/runtime-contract/traces/tuned-screen). Each p50, p99 and the CPU a request is judged against the limits; the counts are pass / fail / inconclusive, and an inconclusive measure is not a pass.

| Comparison | MCP (`mcp-long`) | A2A (`a2a-live`, 50,000 and 100,000/s) | Combined |
| --- | --- | --- | --- |
| Native default (`balanced`) against Tokio default | 30,000/s: **met**, 13/0/0 | not met: 7/3/5 and 6/4/5; `control` p99 1.67× and 1.55× | 50,000/s: not met, 19/2/2; call and poll p50 1.34× and 1.36× |
| Profile against Tokio default | `mixed-compute`, 30,000/s: **met**, 13/0/0 | `io-responsive`: not met, 7/7/1 and 7/5/3; `control` p99 1.53× and 1.23× | `mixed-compute`, 50,000/s: not met, 22/0/1: nothing fails, one inconclusive |
| Tuned native against tuned stable Tokio | `mixed-compute`: not met, 30,000/s 5/0/8, 40,000/s 8/1/4 | short turns: not met, 7/5/3 and 5/1/9 | short turns, 50,000/s: not met, 16/1/6; 75,000/s not compared |

- The loads **simulate** A2A and MCP traffic over `turul-rpc`; neither framework has been migrated. The `a2a-live` load is not only I/O: it includes 500 computing calls a second.
- The tuned arms were chosen by a screen at the same revisions, under a rule fixed before it. Short turns are settings, with a shared newest-task slot, not a named profile. Tokio's computing arm puts `block_in_place` around computing calls, which changes application code; native's arms are settings only.
- Where computing and responsive calls share the workers, native's p99 is a fraction of Tokio's defaults. Against `block_in_place` that margin is gone: the computing loads are about level, with some tails ahead and some medians behind. On `a2a-live` native is behind on the request tails at 50,000/s. Held-stream events arrive sooner on native at the median, and CPU a request is level.
- **Not compared:** `mcp-long` 60,000/s and `combined` 100,000/s against the defaults were past capacity for every server; `combined` 75,000/s tuned had one native round with `control` p99 48 ms against about 1.5 ms. turul-rt traced it to the load's start, not to scheduling: about 1,100 connections against a listen queue of 128 on both backends drop first packets, and once a retry outlasted the 2 s warm-up, so the backlog was answered inside the window. The warm-up is 4 s since, and a row answering over 1.02 times its offered rate is refused. The queue is 1,024 by default from turul-rt `27bbb21`, so later rows are not opened under the same conditions as these.
- **Past capacity native degrades worse than Tokio** on the computing loads: `control` p99 45 to 730 ms against 12 to 22 ms.
- No pinned rows were taken, so no profile is judged in both placements.
- The sections below are earlier studies, at earlier revisions and some under earlier rules.

## Linux, pinned cores (`linux-*.tsv`, turul-rt `7a86038`)

AMD Ryzen 9 9900X (two dies of six cores), Linux 7.0, Rust 1.100.1, `oha` 1.17.0, governor `performance`, turbo left on. The server has four physical cores of one die (CPUs 0-3, their sibling threads idle) and the load has the other die (CPUs 6-11 and 18-23). Server threads are held to that set of four CPUs, not one each, except in the `mio` and turn studies. Binaries are built from turul-http `356b3d1`; host in `linux-host.txt`, commands in `linux.env`. 1,000 connections except in the mixed and agent-shaped runs, one machine over loopback. Loads, from `capacity`: `a2a` at 165,000 and 250,000 requests a second, `mcp-long` at 30,000 and 60,000; `a2a` at 165,000 and 250,000 are about a third and a half of the echo rate (two thirds, 330,000, was too noisy); `a2a` at 10,000 to 100,000 and `mcp-long` at 50,000 are further loads. Echo as fast as it goes was 501,000/s on native and 508,000/s on tokio, at 8.0 and 7.9 µs of CPU a request.

No run below had a failed request, and no agent-shaped run, which records them, a stranded or a leaked task. All ratios are the first server over the second, geometric means of paired runs, brackets 95% intervals.

**Which rule.** The criteria changed during these runs (RT ADR-001, Confirmation, 2026-12-24): p50 joined p99, ratios are judged as measured with their intervals, and Tokio's unstable settings left the gate. The noise check, both screens, the ten-run comparison, the `mio` study and the turn study were taken and first judged under the earlier rule (p99 only, unstable Tokio counted). The later screen of settings and everything after it fall under the new one. From 2026-12-25 a ratio passes, fails or is inconclusive by its 95% interval (RT ADR-001); counts of ratios "over" in the sections below are of ratios as measured.

**Control p99 is coarse at 100 a second.** The first 2 s of an 8 s run are not counted, so at 100 control requests a second a run's p99 rests on about 6 samples, and at 500 on about 30. It is offered at 500 a second in the screen of settings, the ten runs after it and the `SUMMON` runs (`CONTROL_RATE`), and at 100 in the mixed and agent-shaped runs.

### Noise (`linux-aa*.tsv`)

The default native server against itself, 10 paired runs. CPU a request agrees within 0.3% in every case. At 165,000/s `a2a` p99 agrees within about 1% (control 5%); at 250,000/s within 16%. At 330,000/s it is off by up to 57%, so that load is not used. On `mcp-long` the short requests' p99 agrees within about 3%, control p99 does not (0.57× at 30,000/s, 1.17× at 60,000/s).

### Screens (`linux-screen.tsv`, `linux-screen2.tsv`)

Single settings and a few known combinations, then the combinations of those that helped, 3 runs each. A setting's score here is the geometric mean, over the four cases, of its ratios to untuned tokio of CPU and of the p99 of each operation, release left out; lower is better. The table is selected rows of the second screen. The rule for freezing one setting a runtime (lowest score) was written before the second screen's rows.

| | score | `a2a` 165k | `a2a` 250k | `mcp-long` 30k | `mcp-long` 60k |
|---|---|---|---|---|---|
| tokio, unstable eager driver hand-off | 0.36 | 1.04 | 0.97 | 0.11 | 0.15 |
| native `worker-local`, `TURN=tasks:200` (frozen) | 0.42 | 1.18 | 1.09 | 0.13 | 0.19 |
| native default | 0.58 | 1.14 | 1.21 | 0.32 | 0.26 |
| native `DRIVER=mio` | 0.86 | 2.46 | 1.88 | 0.33 | 0.36 |
| tokio untuned (frozen stable) | 1.00 | 1 | 1 | 1 | 1 |
| tokio `event_interval` 31, `global_queue_interval` 31 | 1.01 | 1.01 | 1.01 | 1.01 | 1.00 |

In the second screen no stable tokio setting beat untuned tokio over the four cases. `event_interval` 31 with `global_queue_interval` 31 tied it and was ahead at `a2a` 100,000/s (0.81), so the comparison below carries it too.

### The frozen settings, ten paired runs (`linux-compare.tsv`)

Native `worker-local` with `TURN=tasks:200` over stable tokio (`event_interval` 31, `global_queue_interval` 31):

| `a2a` | CPU | send p99 | stream p99 | poll p99 | tool p99 | control p99 | release p99 | stream p50 | poll p50 |
|---|---|---|---|---|---|---|---|---|---|
| 100,000/s | 1.01 | 1.14 | 1.35 | 1.34 | 1.05 | 1.69 | 3.19 | 1.94 | 1.72 |
| 165,000/s | 1.01 | 1.07 | 1.18 | 1.24 | 1.07 | 1.67 | 1.29 | 2.69 | 1.97 |
| 250,000/s | 1.00 | 0.99 | 1.11 | 1.18 | 1.07 | 1.41 | 1.37 | 1.99 | 2.37 |

| `mcp-long` | CPU | call p99 | list p99 | notify p99 | progress p99 | tool p99 | control p99 | release p99 |
|---|---|---|---|---|---|---|---|---|
| 30,000/s | 1.01 | 0.06 | 0.06 | 0.05 | 0.05 | 0.99 | 0.04 [0.03, 0.04] | 0.06 |
| 60,000/s | 1.01 | 0.11 | 0.11 | 0.11 | 0.08 | 0.70 | 0.10 [0.09, 0.11] | 0.10 |

Against untuned tokio the figures are much the same. Against unstable tokio with eager hand-off, `mcp-long` is level or worse (call 1.07 and 1.17, notify 1.27 and 1.32, control 1.19 [1.00, 1.40] and 1.24 [0.99, 1.56]) and `a2a` worse (up to 1.65× on p99, 2.76× on release, 1.7 to 2.6× on stream and poll p50; send p99 at 250,000/s is the exception at 0.97). The native default over stable tokio shows the same pattern.

Median times show the size of it. On `mcp-long` at 30,000/s call p50/p99 is 146/437 µs on the frozen native setting, 411/7,959 µs on untuned tokio and 127/451 µs with eager hand-off. On `a2a` at 100,000/s stream p50 is 83 µs on native and 45 to 48 µs on every tokio.

- **The metric chosen beforehand passes against stable tokio**: control p99 beside non-yielding handlers, 0.04× and 0.10×.
- **Parity does not**: `a2a` p99 is over 1.05× on stream, poll and control at every load; p50, under the new rule, is too on stream and poll at every load and on control at 165,000 and 250,000/s. CPU is within 1.03×.

### `DRIVER=mio` (`linux-mio.tsv`)

10 paired runs, one worker a core, control at 100/s; metric fixed beforehand: `a2a` 100,000/s stream p99 against `event_interval` 7. It passes at 0.87 [0.80, 0.94]. The same case has poll p99 1.17 [1.09, 1.26], control p99 1.64 [1.43, 1.88] and poll p50 1.32. Against the native default it is better at that load (stream p50 0.41, p99 0.73) and on `mcp-long` at 50,000/s (short p99 0.35 to 0.44). At the same load and control rate the driver is 2.7 to 3.1× the default's p99 with server threads held to the set of CPUs (the second screen, 3 runs) and 0.73 to 0.98× with one worker a core (10 runs), so how threads are placed decides it.

### 250 µs turns (`linux-turn250.tsv`)

10 paired runs, one worker a core; rules fixed beforehand. `TURN=adaptive:250` does not pass: on `mcp-long` at 50,000/s call p99 is 0.17× of `event_interval` 7, but at `a2a` 100,000/s control p99 is 1.64× [1.34, 2.00], poll 1.29× and stream 1.15×.

### Screen of the settings set aside (`linux-screen3.tsv`)

The settings macOS set aside, 5 runs each, server threads held to the set of CPUs, control at 500/s, `a2a` at 50,000 and 100,000/s and `mcp-long` at 50,000/s. Rule fixed beforehand: the two native settings with the lowest geometric mean of CPU, p50 and p99 ratios to the native default go on to ten runs. Scores: tokio with eager hand-off 0.70, `CANDIDATE=worker-local-slots` 0.86 (release p99 is in this screen's score), `worker-local` with `TURN=elapsed:250` 0.87, the default again 0.96, the default 1, tokio `event_interval` 7 1.17 (2.65 on `mcp-long`), `worker-local-watched` 1.26, `DRIVER=mio` with 250 µs turns 1.41, `DRIVER=mio` 1.46, `DRIVER=reactor` 1.68, `worker-local-selective` 1.75. The default run against itself scoring 0.96 is the size of the noise here.

### Ten paired runs of the two that screened best (`linux-paired3.tsv`)

Over stable tokio (`event_interval` 31, `global_queue_interval` 31).

| `a2a` 50,000/s | CPU | send p50 | send p99 | stream p50 | stream p99 | poll p50 | poll p99 | control p50 | control p99 | release p99 |
|---|---|---|---|---|---|---|---|---|---|---|
| native default | 1.01 | 1.06 | 1.31 | 1.04 | 1.39 | 1.03 | 1.37 | 1.03 | 1.44 | 1.22 [0.84, 1.77] |
| `worker-local-slots` | 1.01 | 1.02 | 1.42 | 0.96 | 1.54 | 1.02 | 1.33 | 1.04 | 1.44 | 1.72 [1.00, 2.95] |
| `worker-local`, 250 µs | 1.02 | 1.02 | 1.69 | 0.96 | 2.08 | 1.02 | 1.68 | 1.04 | 1.98 | 2.25 [1.19, 4.27] |
| tokio, eager hand-off | 1.00 | 0.96 | 0.95 | 0.95 | 0.86 | 0.99 | 0.95 | 1.04 | 0.79 | 1.06 [0.90, 1.26] |

| `a2a` 100,000/s | CPU | send p50 | send p99 | stream p50 | stream p99 | poll p50 | poll p99 | control p50 | control p99 | release p99 |
|---|---|---|---|---|---|---|---|---|---|---|
| native default | 1.01 | 1.06 | 1.06 [0.99, 1.14] | 1.87 | 1.19 | 1.66 | 1.28 | 1.00 | 1.60 | 2.16 [1.32, 3.55] |
| `worker-local-slots` | 1.01 | 1.05 | 1.09 | 2.01 | 1.26 | 1.71 | 1.35 | 1.02 | 1.69 | 1.80 [1.20, 2.71] |
| `worker-local`, 250 µs | 1.02 | 1.05 | 1.31 | 1.43 | 1.40 | 1.45 | 1.43 | 1.02 | 1.94 | 1.64 [1.04, 2.58] |
| tokio, eager hand-off | 1.00 | 0.98 | 0.96 | 0.95 | 0.96 | 1.03 | 1.01 | 1.00 | 0.99 | 1.22 [0.83, 1.80] |

| `mcp-long` 50,000/s | CPU | call p50 | call p99 | list p99 | notify p99 | progress p50 | progress p99 | control p50 | control p99 | release p99 |
|---|---|---|---|---|---|---|---|---|---|---|
| native default | 1.00 | 0.50 | 0.17 | 0.17 | 0.17 | 0.67 | 0.14 | 0.56 | 0.16 | 0.15 |
| `worker-local-slots` | 1.01 | 0.45 | 0.09 | 0.09 | 0.09 | 0.56 | 0.07 | 0.18 | 0.08 | 0.09 |
| `worker-local`, 250 µs | 1.01 | 0.45 | 0.11 | 0.12 | 0.11 | 0.35 | 0.10 | 0.16 | 0.10 | 0.14 |
| tokio, eager hand-off | 1.00 | 0.41 | 0.09 | 0.09 | 0.07 | 0.37 | 0.06 | 0.13 | 0.06 | 0.07 |

No native setting meets parity: every one is over 1.05× on `a2a`, the default by 1.31 to 1.44× on p99 at 50,000/s and 1.87× on stream p50 at 100,000/s. All three are far ahead of stable tokio on `mcp-long`. `worker-local-slots` and `TURN=elapsed:250` improve on the default on `mcp-long` and are level with it or worse on `a2a` p99, though ahead on some p50s, so neither is a better default on this evidence.

### Fixed rates (`linux-fixed.tsv`)

Echo, `worker-local` with `TURN=tasks:200` over stable tokio (`event_interval` 31, `global_queue_interval` 31), 10 paired runs:

| requests/s | CPU | p50 | p99 |
|---|---|---|---|
| 50,000 | 1.02 | 1.04 [1.02, 1.05] | 1.06 [1.03, 1.08] |
| 75,000 | 1.02 | 1.08 [1.07, 1.09] | 1.02 [1.01, 1.04] |
| 100,000 | 1.02 | 1.12 [1.10, 1.13] | 1.07 [1.04, 1.09] |
| 150,000 | 1.02 | 1.20 [1.19, 1.21] | 1.03 [1.00, 1.07] |

CPU is inside 1.03× at every rate. No rate has both p50 and p99 inside 1.05×.

### Mixed load (`linux-mixed.tsv`)

**Superseded in part (2026-12-27).** The harness behind these rows sampled CPU after the burst had ended, so no CPU figure here (`server_cores`, "cores after") is the burst's, and its ticking streams ran as fast as each backend's timer let them, so the backends did not send the same events and their CPU does not compare. Latencies other than the short requests' span the whole run, not the burst. The harness is corrected; the study has not been repeated.

The same pair, short requests at 30,000/s beside handlers of the kind named, 5 runs. Ratios native over tokio.

| long handlers | short p50 | short p99 | control p99 | cores after |
|---|---|---|---|---|
| none | 0.72 | 0.49 | 0.59 | 1.50 |
| 2 ms, not yielding | 0.37 | 0.27 | 0.15 | 1.52 |
| 10 ms, not yielding | 0.60 | 0.07 | 0.07 | 1.52 |
| 40 ms, not yielding | 0.63 | 0.08 | 0.13 | 1.51 |
| 2 ms, yielding | 0.92 | 2.01 [1.24, 3.27] | 1.66 [0.80, 3.46] | 1.51 |
| 10 ms, yielding | 0.93 | 1.48 [0.97, 2.26] | 0.96 [0.62, 1.49] | 1.51 |
| 40 ms, yielding | 0.93 | 1.31 [0.96, 1.80] | 1.43 [1.03, 1.96] | 1.50 |

Native keeps short requests moving beside handlers that do not yield. Cores are read after the long handlers have ended: 1.5× tokio's (about 0.89 against 0.59) while completing 1.5 to 1.6× as many of the ticking streams' ticks, so it is not a comparison at equal work. The overload case had both servers' p99 over 3 s and is not compared.

### Agent-shaped loads (`linux-shapes.tsv`)

The same pair, `ceiling.py agent`, 5 runs, control at 100/s, so the control intervals are wide. Short p99 is the range over call, list, notify and progress (`mcp`) or send, stream and poll (`a2a`).

| shape | offered/s | CPU | short p99 | control p99 |
|---|---|---|---|---|
| `a2a` | 32,600 | 1.01 | 2.01 to 2.51 | 1.87 [0.45, 7.75] |
| `mcp` | 14,100 | 1.03 | 0.81 to 1.16 | 1.21 [0.98, 1.50] |
| `mcp-busy` | 14,220 | 1.01 | 1.10 to 1.52 | 2.13 [0.98, 4.63] |
| `mcp-heavy` | 14,400 | 1.00 | 0.21 to 0.22 | 0.65 [0.18, 2.30] |
| `mcp-long` | 14,200 | 0.99 | 0.02 to 0.03 | 0.01 |

### `TURUL_RT_NATIVE_SUMMON=any` (`linux-summon*.tsv`, turul-rt `d53b29c`)

A setting added to turul-rt during these runs, with a native server built at that commit. Placement, loads and control rate as in the screen of settings. A screen of 5 runs, then 10 paired runs of it beside the default, stable tokio (`event_interval` 31, `global_queue_interval` 31) and tokio with eager hand-off.

`SUMMON=any` over the default, 10 runs:

| | CPU | short p50 | short p99 | control p50 | control p99 |
|---|---|---|---|---|---|
| `a2a` 50,000/s | 1.00 | 0.91 to 0.98 | 0.88 to 0.92 | 1.01 | 0.86 [0.78, 0.93] |
| `a2a` 100,000/s | 1.00 | 0.98 to 1.04 | 1.00 to 1.02 | 1.04 [1.03, 1.06] | 0.97 [0.89, 1.06] |
| `mcp-long` 50,000/s | 1.00 | 0.88 to 0.94 | 0.48 to 0.51 | 0.27 [0.23, 0.31] | 0.45 [0.41, 0.50] |

Over stable tokio it still misses parity on `a2a`: at 50,000/s p99 is 1.20 to 1.27× on send, stream and poll and 1.21× on control; at 100,000/s stream p50 is 1.99× and poll p50 1.77×. On `mcp-long` every p50 and p99 is at or under 0.99× stable tokio, control p99 0.07×. It halves the default's short p99 on `mcp-long` at level CPU and on `a2a` at 100,000/s its short and control p99 are not told apart from the default's. Whether it should be the default is turul-rt's decision; turn length 250 µs with it was worse on `a2a` 50,000/s in the screen.

## The native default against tuned tokio (`paired-*.tsv`, turul-rt `06e82e8`)

The current development default, `worker-local-handoff` on `mio-few` with millisecond turns and admission from the shared queue, taken with no setting, against tokio as it comes, tokio with `event_interval` 7 (which turul-rt reports as the best stable setting for p99 in its runtime-only screens; the agent study below froze another, `event_interval` 61 with `global_queue_interval` 31) and tokio with `--cfg tokio_unstable`, eager driver hand-off and no LIFO slot (the unstable tokio validated in the agent study). 4 server workers, 1,000 connections, loads offered by `oha` at 50,000 and 100,000 requests a second (`ceiling.py fixed` and `agent`). The latency of `oha`'s loads counts requests scheduled after the first 2 s, so opening the connections is not in it. In the agent-shaped loads 100 of the connections are the cancelling clients of this repository's harness, which offer about 400 requests a second more and time their own release. A screen of 3 runs, then 10 paired runs of the one case that looked promising. Ratios are native over the other server, geometric means of paired runs; brackets are 95% intervals.

Echo, 3 runs:

| | 50,000/s: CPU | p99 | 100,000/s: CPU | p99 |
|---|---|---|---|---|
| against tokio, `event_interval` 7 | 1.08 [0.84, 1.39] | 1.07 [0.19, 6.00] | 0.96 [0.87, 1.06] | 0.76 [0.70, 0.83] |
| against unstable tokio | 1.24 [1.02, 1.50] | 0.89 [0.54, 1.46] | 0.99 [0.91, 1.08] | 0.76 [0.42, 1.37] |

Median echo p99 is 2 to 3 ms on every server at these rates (single runs 1.2 to 3.7 ms); how much of that is the load generator's was not measured.

Agent-shaped load with a2a's mix (sends, streamed sends, polls, 2 ms tool calls that yield, control requests, cancelling clients), 3 runs:

| native over | CPU | send p99 | stream p99 | poll p99 | tool p99 | control p99 | cancellation release p99 |
|---|---|---|---|---|---|---|---|
| `event_interval` 7, 50,000/s | 0.95 | 0.90 | 0.89 | 0.91 | 0.90 | 0.94 [0.59, 1.51] | 0.75 [0.01, 81] |
| `event_interval` 7, 100,000/s | 0.96 | 1.01 | 0.92 | 1.03 | 0.86 | 1.40 [0.90, 2.16] | 1.50 [0.27, 8.49] |
| unstable tokio, 50,000/s | 1.02 [1.00, 1.05] | 0.87 | 0.85 | 0.85 | 0.93 | 0.75 [0.45, 1.27] | 0.47 [0.04, 6.02] |
| unstable tokio, 100,000/s | 1.04 [1.01, 1.07] | 1.06 [1.02, 1.11] | 1.03 | 1.05 | 1.11 [1.02, 1.20] | 1.17 [0.85, 1.61] | 1.40 [0.29, 6.71] |

The same with `mcp`'s mix and 10 ms handlers that do not yield at 100 a second (`mcp-long`), at 50,000/s, 10 runs (`paired-expand.tsv`):

| native over | CPU | call p99 | list p99 | notify p99 | progress p99 | control p99 | cancellation release p99 | tool p99 |
|---|---|---|---|---|---|---|---|---|
| tokio | 0.96 | 0.45 | 0.46 | 0.48 | 0.42 | 0.52 [0.33, 0.81] | 0.65 [0.28, 1.53] | 0.87 |
| tokio, `event_interval` 7 | 0.96 | 0.44 | 0.46 | 0.46 | 0.39 | 0.73 [0.45, 1.19] | 0.43 [0.20, 0.94] | 0.89 |
| unstable tokio | 1.02 | 1.51 | 1.51 | 1.69 | 1.73 | 1.25 [0.95, 1.65] | 1.38 [0.49, 3.87] | 1.01 |

- **Against stable tokio, native is better beside handlers that do not yield**: short calls, lists, notifications and progress streams have under half the p99, at slightly less CPU.
- **Against unstable tokio it is not**: native's p99 on those is half again to three quarters higher (1.51 to 1.73×), at 1.02× the CPU. Control, release and tool p99 are not told apart: their intervals include 1.
- **`mcp-long` at 100,000/s is overload**, not a comparison at equal work. The servers completed about 62,000 (native), 55,000 (tokio), 56,000 (`event_interval` 7) and 63,000 (unstable) requests a second; the worst-served load of each kept 0.38, 0.35, 0.34 and 0.40 of its rate, and lists and notifications waited 4 to 5 s.
- **Errors.** None below overload except 117 failures in one of the 10 runs of `event_interval` 7 (114 connection errors and 3 resets of cancelling clients). In overload, native had 49 connection errors in one of 3 runs, `event_interval` 7 had 1, unstable tokio 3 and tokio none. Nothing was stranded or leaked.
- **The development criteria are not met** (below, and [`park-review.md`](park-review.md)). Against `event_interval` 7, echo at 50,000/s is over on CPU and p99, and `a2a` at 100,000/s on control and release p99, all within their intervals; the chosen metric (`mcp-long` control p99) does not clear its interval. Against unstable tokio, `a2a` at 100,000/s is over on CPU and send p99 with intervals above 1, and `mcp-long`'s short requests are far over.

The `a2a` rows come from three runs and cannot separate differences of the size the criteria ask about. One machine over loopback. No build ran and the other session was quiet; the desktop was not controlled.

## A wake-up change and 250 µs turns (`summon-*.tsv`, turul-rt `227777f`)

turul-rt asked for two candidates to be tried over HTTP before adopting either: not waking the reactor a second time after a turn that woke several tasks (one commit on `227777f`, local to turul-rt when measured), and `adaptive:250` turns. Echo at 50,000 and 100,000 requests a second, `a2a` at both and `mcp-long` at 50,000, 1,000 connections, 4 workers, 3 paired runs each, no failures in any. Ratios are over the native default at the same revision; brackets are 95% intervals.

| | echo 50k: CPU, p99 | echo 100k: CPU, p99 | `a2a` 100k: CPU, control p99 |
|---|---|---|---|
| wake-up change | 1.13 [0.96, 1.32], 1.32 [0.60, 2.88] | 1.01 [0.98, 1.05], 0.82 [0.55, 1.21] | 1.01 [1.01, 1.02], 0.94 [0.61, 1.46] |
| 250 µs turns | 1.07 [0.95, 1.20], 1.48 [0.72, 3.01] | 1.04 [0.94, 1.15], 0.99 [0.74, 1.32] | 1.01 [1.01, 1.02], 0.80 [0.39, 1.64] |
| both | 1.18 [0.99, 1.42], 1.76 [1.37, 2.27] | 1.05 [1.04, 1.07], 0.96 [0.76, 1.22] | 1.02 [1.01, 1.02], 0.83 [0.33, 2.10] |

No gain over HTTP is established: the CPU saving turul-rt saw in runtime-only echo does not appear, and in `a2a` at 100,000/s all three use slightly more. Both together had a higher p99 in echo at 50,000/s in these three runs, as did tokio with `event_interval` 7 (1.70 [1.39, 2.07]). `a2a` at 50,000/s tells none of them apart from the default (CPU 0.99 to 1.01). `mcp-long`'s p99 intervals span one and a half to five orders of magnitude, control's because one native run had a p99 of 32 ms; its CPU, 0.96 to 0.97, is not told apart from 1.

`adaptive:250` stays an option, not the default: set it with `TURUL_RT_NATIVE_TURN=adaptive:250`, or with `.turn("adaptive:250")` on the runtime builder from turul-rt `df8d632`. Over HTTP, `a2a` at 100,000/s had lower point estimates for control and send p99 (0.80 and 0.79) at 1.01× the CPU, and echo used 1.04 to 1.07× the CPU with p99 1.48 [0.72, 3.01] at 50,000/s; apart from the `a2a` CPU figure, every one of those intervals includes 1.

## Core types (`core-types.txt`, turul-rt `7a86038`)

The machine these studies ran on, an M5 Max, has 6 "Super" cores and 12 "Performance" cores, and macOS gives no way to pin a thread. Share of the server process's CPU time on the Super cores under `a2a`, three runs each, read with `proc_pid_rusage` (a busy loop reads 99%, the same loop at background priority 0%):

| | 50,000/s | 100,000/s | control p50 at 100,000/s |
|---|---|---|---|
| native default | 91 to 98% | 79 to 88% | 229 to 305 µs |
| tokio, `event_interval` 7 | 95 to 97% | 75 to 85% | 80 to 86 µs |
| the load generator, `oha` | 81 to 89% | 49 to 58% | |

- **The mix moves between runs**, by about ten points at 100,000/s, where the server and the load generator compete for the Super cores. It is a source of difference between runs that no study on this page controlled or recorded.
- **It does not explain native's slower median.** At 100,000/s native had at least as large a share of Super time as tokio in each pair of runs. The figures are for a whole process, so where one thread ran is not seen.
- Rows of `fixed` and `agent` now record the share (`server_fast_core_pct`). The tuning is to be redone on Linux with pinned cores ([method](../../benchmarks/rpc/README.md#on-linux-with-pinned-cores)); no figure on this page was taken that way.

## `a2a` over ten paired runs (`a2a-paired.*`, turul-rt `7a86038`)

The `a2a` shape at 50,000 and 100,000 requests a second, 1,000 connections of which 100 cancel, 4 workers, 10 paired runs: the native default, the same with turul-rt's wake-up change (`8eb2a8e` on top), tokio with `event_interval` 7 and unstable tokio as described above. No run had a failed, aborted, stranded or leaked request. Stream p99 is that of a whole streamed request, not of the gaps between events; release p99 is how long a cancelled call's handler takes to be released. Brackets are 95% intervals.

| native over | CPU | send p99 | stream p99 | poll p99 | control p99 | release p99 |
|---|---|---|---|---|---|---|
| `event_interval` 7, 50,000/s | 1.00 [0.99, 1.01] | 0.96 [0.79, 1.16] | 0.93 [0.78, 1.11] | 0.94 [0.79, 1.12] | 0.90 [0.74, 1.11] | 0.98 [0.30, 3.19] |
| `event_interval` 7, 100,000/s | 0.99 [0.98, 1.00] | 1.06 [0.96, 1.18] | 0.98 [0.89, 1.08] | 1.10 [1.01, 1.18] | 1.02 [0.88, 1.19] | 0.67 [0.38, 1.18] |
| unstable tokio, 50,000/s | 1.00 [1.00, 1.01] | 0.97 [0.81, 1.18] | 0.96 [0.79, 1.17] | 0.97 [0.80, 1.16] | 0.95 [0.80, 1.12] | 1.61 [0.65, 3.97] |
| unstable tokio, 100,000/s | 1.01 [0.99, 1.02] | 1.05 [0.94, 1.18] | 1.04 [0.91, 1.19] | 1.05 [0.92, 1.19] | 0.96 [0.81, 1.13] | 0.73 [0.38, 1.42] |

- **CPU is level** with both tokio configurations, and slightly lower than `event_interval` 7 at 100,000/s (0.99 [0.98, 1.00]), within the 1.03× criterion.
- **p99 is mostly not told apart.** At 50,000/s the point estimates against `event_interval` 7 are all at or under 1, with intervals reaching 1.11 to 1.16 (release far wider). Point estimates over the 1.05× criterion: poll p99 1.10× [1.01, 1.18] and send p99 1.06× [0.96, 1.18] against `event_interval` 7 at 100,000/s, the first above 1 though its interval still includes 1.05, and release p99 1.61× [0.65, 3.97] against unstable tokio at 50,000/s.
- **No effect of the wake-up change is established for `a2a`.** Over the default: CPU 0.99 at 100,000/s and 1.00 at 50,000/s, stream p99 1.00 and 0.97, control p99 1.21 [0.98, 1.49] and 0.96, release 1.08 and 1.19, every interval including 1. The commit is local to turul-rt and not on its main branch.
- **Control, stream and poll medians are well behind at 100,000/s, and send slightly**, which p99 does not show; poll against unstable tokio and tool against `event_interval` 7 are not told apart. Median of each run's p50, native against `event_interval` 7 and unstable tokio, with the ratio as above:

| p50 at 100,000/s | send | stream | poll | tool | control |
|---|---|---|---|---|---|
| native, µs | 608 | 520 | 570 | 2661 | 254 |
| `event_interval` 7, µs (native over it) | 557 (1.07 [1.02, 1.11]) | 420 (1.23 [1.06, 1.44]) | 320 (1.61 [1.34, 1.93]) | 2628 (1.01 [1.00, 1.03]) | 81 (3.16 [2.88, 3.46]) |
| unstable tokio, µs (native over it) | 564 (1.06 [1.02, 1.11]) | 356 (1.36 [1.14, 1.63]) | 457 (1.23 [0.99, 1.53]) | 2478 (1.07 [1.06, 1.09]) | 143 (1.83 [1.60, 2.10]) |

  At 50,000/s there is no such gap: control p50 is 0.74 [0.62, 0.88] of `event_interval` 7's and no other median is told apart. The cause at 100,000/s is not known.
- The control p99 of 1.40× that three runs gave at 100,000/s (`06e82e8`) is not seen here.

## Where the server's time goes (`profile-agent.txt`, turul-rt `227777f`)

macOS `sample` of the native server for 8 s under `a2a-50k` and under `mcp-long-50k`, once each, grouped by `benchmarks/rpc/samples.py`. These are wall-clock thread samples, not CPU time. The `a2a` server kept up with its load; the `mcp-long` one had fallen to 0.78 of it, probably because sampling pauses the process, so that column is a backlogged server. The tool calls' computation is most of the samples that are not in a known wait (85% and 76%). Shares of the rest:

| Self time | `a2a-50k` | `mcp-long-50k` |
|---|---|---|
| socket calls | 43% | 30% |
| allocator | 11% | 22% |
| `serde_json` and `BTreeMap` | 11% | 22% |
| clock reads, wake-ups and other system frames | 11% | 5% |
| `hyper` and `http` | 7% | 5% |
| runtime symbols | 6% | 3% |
| `turul-http` and `turul-sse` | 1.5% | 0.8% |

The rest of each column is memory copies and small unlisted groups.

- **No hotspot shows in the transport's own symbols.** Both mixes include streams (3,100 and 3,600 a second offered) and up to 400 cancellations a second; neither path was profiled alone, and self time does not count work inlined into or called from the transport.
- **JSON is most of the allocation under `mcp-long`**: about 800 of its 950 allocator samples are called from `serde` or `serde_json`. That work belongs to the RPC layer and the application.
- **System calls, `a2a-50k`** (System Trace, 2 s each), native against tokio with `event_interval` 7: `sendto` and `recvfrom` are the same (53,000 and 51,000 a second on both), and native makes fewer `kevent` calls, 29,000 a second against 40,000, with more events each (3.9 against 2.8) and the same share returning nothing (20% and 19%), but more than twice as many wake-up, wait and lock calls (about 42,000 against 19,000). So native does not poll more often than tokio here, and makes more system calls in all. One run of each, at 39.9 and 39.6 µs of CPU a request, which does not separate them; the script that read the traces is not in the tree.
- This says where time goes, not why a tail latency is what it is; the control p99 differences above are not explained by it.

## Saturation and per-request costs

The sections from here to the agent-shaped load were measured against an earlier target: at least Turul Tokio's throughput at no more CPU a request, p99 within 5%, with plain hyper as a second comparison and no correctness loss. 1,000 clients, 4 server workers, no socket meter, macOS on an 18-core Apple machine. Rows in `benchmarks/rpc/results/`; medians of six interleaved runs; `benchmarks/rpc/summary.py` gives paired ratios with 95% intervals.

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
- **Throughput is flat from two workers up**, at about 190,000 a second. In a single-run screen, 4, 8 or 12 load generator threads did not raise it, up to 12 server workers. The limit is the loopback path (next section).
- At 75,000 a second a shared runtime runs most requests on another thread than the one before, tokio and native alike (`scaling-meter.tsv`, `connection_moves`); independent servers move none.

### Four one-worker servers against one of four, paired (`shapes.tsv`)

The 75,000 a second column above suggested native gained more than tokio from running as four one-worker processes. This run compares them with four load processes for every shape, 10 paired runs, unpatched `async-io`, and tokio default, tuned and unstable; `mio-few` ran turns of 200 tasks. Rule, written before the run: the lead stands only if native 4 × 1 costs at most 0.95 of the best tokio shape in CPU a request, the 95% interval below 1, at p99 at most 1.05×. **It is closed**, for want of evidence: parity is not shown either.

**It is not a repeat of the earlier figure.** The offered load was driven by the tokio binary, where the study above used the native one for its finer timers. Median p50 is 0.7 to 1.1 ms here against 60 to 70 µs there, probably arrivals released in bursts by a 1 ms timer (not isolated by a run). The earlier native to tokio ratio of 0.80 was therefore not reproduced under a different load and without edge-read, and at 75,000 these intervals do not exclude it.

Median CPU a request, µs, 4 × 1 / 1 × 4:

| Server | 75,000 a second | 100,000 a second |
|---|---|---|
| native, `mio-few` | 10.1 / 17.5 | 10.2 / 17.7 |
| native, `reactor-home` on `async-io` | 9.8 / 19.8 | 10.2 / 17.9 |
| tokio default | 9.9 / 20.4 | 10.6 / 16.5 |
| tokio tuned, stable | 10.9 / 21.7 | 9.3 / 18.8 |
| tokio tuned, unstable | 11.1 / 20.6 | 10.6 / 16.7 |

- **Against the best tokio shape** (4 × 1 at both rates) native 4 × 1 was 1.05 [0.80, 1.38] and 0.97 [0.76, 1.24] at 75,000, and 1.14 [0.92, 1.41] and 1.16 [0.93, 1.46] at 100,000 (`mio-few`, `reactor-home`).
- **p99 decides nothing**: the same ratios were 0.93 to 1.10, with intervals from 0.46 to 2.59. It is the worst of the four loads', not a pooled percentile.
- **Under this load one server of four workers cost 1.6 to 2.1 times the CPU a request of four servers of one** (ratio of medians), on every backend. The study above found no such gap for tokio, and the difference is unexplained.
- **The runs spread widely** (up to 8.9 to 23.5 µs within one series), and server CPU a request moved with the load process's, so the machine accounts for some of it. The order of cells was rotated, not shuffled, so each followed the same neighbour. No failure, and at least 0.998 of the offered rate in every run.

## What caps throughput (`ceiling.tsv`, `ceiling-loopback.tsv`, `benchmarks/rpc/ceiling.py`)

Four server workers, medians of 3 runs, turul-rt `e8610b8` (mio-few). `kernel` is `kernel_task`, in percent of one core; `idle` is the whole machine's.

| Case | tokio req/s | mio-few req/s | kernel | idle |
|---|---|---|---|---|
| 1,000 connections, one load process | 181,800 | 176,500 | 105 | 36% |
| 64 connections | 179,800 | 176,100 | 98–101 | 47% |
| 4,000 connections | 171,800 | 172,700 | 106 | 42% |
| 4 load processes | 185,300 | 181,800 | 107 | 41% |
| load from `oha`, which shares no code | 180,600 | 181,100 | 106 | 45% |
| 3 server and load pairs, rerun alone | 170,800 | 170,800 | 105 | 38% |
| with two processes that only compute | 174,800 | 171,700 | 105 | 27% |
| with two processes that only send loopback datagrams | 78,800 | 78,500 | 107 | 55% |

- **The ceiling is the macOS loopback path, not a server.** Loopback datagrams with no HTTP in them more than halved throughput and left more of the machine idle; the same number of processes that only compute cost 2–5%. Independent servers do not add up. That the path is a single kernel thread is inferred from `kernel_task` holding at one core; per-thread figures need root and were not taken.
- **Saturated requests a second on one machine cannot rank servers**, here or for a socket echo, and no server's capacity was measured. That needs the load on a second machine.
- At a fixed offered rate (`oha`, 1,000 connections; 3 runs, CPU sampled over a window not aligned with the count, superseded at low rates by the section below), server CPU a request in µs, tokio and mio-few: 22.9 and 26.6 at 50,000 a second, 20.2 and 20.1 at 100,000, 21.1 and 20.2 at 150,000; p99 1.4 and 1.4 ms, 2.3 and 2.1, 10.3 and 2.9. At 200,000 offered neither kept up.
- At 1,000 connections saturated, mio-few's p99 was twice tokio's with this repository's load (12.2 and 6.4 ms) and level with `oha` (6.4 and 6.2).
- **Keep-alive off was not measurable here**: both reached about 30,000 connections a second in a first four-second burst, then the machine ran out of local ports (`EADDRNOTAVAIL`). The `pairs` rows of `ceiling.tsv` ran after it and carry its failures; quote `ceiling-loopback.tsv` for pairs.

## Fixed rates (`fixed-rates.tsv`)

10 runs each, 1,000 connections, turul-rt `260a6f3`, CPU time and requests served read from the server over one window, no request cut off at the deadline. mio-few to tokio, paired by run, with 95% intervals:

| Offered | CPU a request | p50 | p99 |
|---|---|---|---|
| 50,000/s | 0.947 [0.883, 1.015] | 0.938 [0.852, 1.032] | 0.887 [0.712, 1.104] |
| 75,000/s | 0.967 [0.902, 1.037] | 1.018 [0.972, 1.065] | 0.908 [0.836, 0.986] |
| 100,000/s | 0.963 [0.941, 0.987] | 0.992 [0.980, 1.004] | 0.902 [0.801, 1.016] |
| 150,000/s | 0.927 [0.908, 0.947] | 1.085 [1.005, 1.171] | 0.904 [0.443, 1.844] |

mio-few uses no more CPU a request than tokio at any of these rates, and less at 100,000 and 150,000; its p50 at 150,000 is 8.5% higher. A 16% native disadvantage seen earlier at 50,000 (26.6 against 22.9 µs) did not reproduce, here or on the previous revision (`fixed-low.tsv`, 0.938): it came from 3 unpaired runs whose CPU and request windows differed. CPU a request also moves with the machine's state (tokio at 50,000: 17 to 28 µs between sessions, cause not established), so only ratios of runs taken side by side mean anything.

## Mixed load (`mixed.tsv`)

**Superseded in part (2026-12-27).** The harness behind these rows sampled CPU after the burst had ended, so no CPU figure here (`server_cores`, "cores after") is the burst's, and its ticking streams ran as fast as each backend's timer let them, so the backends did not send the same events and their CPU does not compare. Latencies other than the short requests' span the whole run, not the burst. The harness is corrected; the study has not been repeated.

One server with 4 workers at once serves: short echo requests offered at 30,000 a second on 256 connections; 200 clients reading streams of 16 events 2 ms apart; 100 clients cancelling requests; 4 connections sending 100 control requests a second; and, from second 2 to 6, long computing requests on connections of their own. 7 runs, medians, p99 in ms of the short requests while the long ones run:

| Long requests | tokio | mio | mio-few | control requests, tokio / mio / mio-few |
|---|---|---|---|---|
| none | 3.1 | 1.2 | 0.9 | 3.4 / 1.0 / 0.8 |
| 2 ms, 500/s | 3.7 | 2.4 | 1.0 | 3.7 / 1.1 / 1.1 |
| 10 ms, 150/s | 6.2 | 2.0 | 1.2 | 5.1 / 1.6 / 1.0 |
| 40 ms, 40/s | 20.5 | 1.1 | 1.1 | 19.1 / 0.8 / 0.9 |
| 10 ms, 600/s (more than 4 workers can do) | 3,700 | 3,800 | 3,900 | 3,000 / 3,100 / 3,100 |

- With long handlers that the workers can absorb, mio-few's short and control p99 is 0.06 to 0.4 of tokio's in every case. It is lower with no long handlers too, so long handlers are not the whole cause, and the cause is not established.
- **No backend protects short requests from CPU overload.** All three fell seconds behind and were back to their usual p99 about 2 s after the long requests stopped. Some cancelling clients had connections reset during overload only: 275 on tokio, 264 on mio-few, 2 on mio, over 7 runs; the cause was not examined. Nothing else failed.
- **Streams are not equal work across backends.** tokio completed about 4,000 to 4,400 streams a second against about 6,300 on mio and mio-few: its events arrive further apart than the 2 ms asked for, probably its 1 ms timer (not checked). So CPU is not compared here.
- One mio-few run at 40 ms had a short p99 of 244 ms. The machine was 30% idle during it against about 75% in the others, so other work is the likely cause; it is in the rows and in the median.
- mio and mio-few p99 is bimodal across runs (about 1 ms or 3 to 7 ms) at 2 and 10 ms; the cause was not found.

### Handlers that compute and yield (`mixed-yield.tsv`)

The same load with long handlers that give the worker back every 100 µs or so, on turul-rt `0f65aa0`, with the 10 ms handler that does not yield as a control. 3 runs, medians, p99 in ms of the short requests while the long ones run. `reference` and `handoff` are on async-io; "turns" is `TURN=adaptive:1000` with `YIELDED=admit-shared`; "tokio 7" is tokio with `event_interval` 7.

| Long requests | tokio | tokio 7 | `reference` | handoff | handoff, turns | handoff on mio-few, turns |
|---|---|---|---|---|---|---|
| 2 ms, 500/s, yielding | 1.1 | 1.0 | 0.9 | 0.9 | 0.9 | 1.0 |
| 10 ms, 150/s, yielding | 1.3 | 1.1 | 1.0 | 1.0 | 1.0 | 1.1 |
| 40 ms, 40/s, yielding | 2.8 | 1.4 | 0.9 | 1.0 | 1.0 | 1.0 |
| 10 ms, 150/s, not yielding | 5.7 | 5.8 | 1.0 | 4.4 | 4.2 | 1.0 |

- **The delay turul-rt saw beside yielding tasks did not appear here**, on the default turn or the longer one: every native server was at 0.9 to 1.1 ms. This load does not repeat turul-rt's: its long requests ask for about 1 to 1.6 of the 4 workers, so workers are often free. It says nothing about yielding work that fills every worker.
- Yielding helps every server that was slow without it. tokio's p99 ranges over 3 runs are wide (0.9 to 3.0 ms at 40 ms), so 3 runs do not rank tokio against tokio 7.
- Without yielding, `handoff` on async-io is at 4.2 to 4.4 ms where `reference` and mio-few are at 1.0.
- The long requests themselves took much the same time everywhere at 2 and 10 ms; at 40 ms their median p99 was 48 ms on tokio and 50 to 56 ms on native.
- No server failed or left a request in any of the 72 runs. As above, tokio completed fewer streams (about 4,000 to 4,400 a second against 6,100 to 6,400), so CPU is not compared.

## Agent-shaped load against tuned tokio (`agent-*.tsv`, `ceiling.py agent`)

The development criteria: offered at fixed rates on 4 workers, against equally tuned tokio, CPU a request at most 1.03×, p99 at most 1.05× for short requests, control, cancellation and streaming, at least 5% better on one metric chosen beforehand (control-request p99 beside long handlers that do not yield) with a 95% interval, the same completed work, no error and nothing left behind, and one frozen configuration for each runtime. **They are not met.**

The load is shaped like an MCP or A2A server's, every request offered at a fixed rate, so completed work is equal where the rate is kept (`a2a` and `mcp-long`; see `mcp-heavy` below). `mcp-long` and `mcp-heavy` add 10 ms handlers that do not yield at 100 and 300 a second, which puts about 1 and 3 of the 4 workers to that computing. 24 configurations (12 a side) were screened once, 10 repeated three times, then frozen ones ran 10 paired times. Stable tokio settings and the unstable ones (`--cfg tokio_unstable`, eager driver hand-off) are reported apart.

Turul native on `worker-local-handoff` with `mio-few` and the default turn, as a ratio to tokio (geometric mean of 10 pairs, 95% interval):

| | tokio default | tokio tuned, stable | tokio tuned, unstable |
|---|---|---|---|
| `a2a`: control p99 | 0.79 [0.58, 1.08] | 1.11 [0.82, 1.51] | 0.80 [0.62, 1.04] |
| `a2a`: CPU | 1.00 | 1.00 | 1.00 |
| `mcp-long`: control p99 | 0.30 [0.22, 0.41] | 0.19 [0.16, 0.23] | **1.77 [1.34, 2.34]** |
| `mcp-long`: short request p99s | 0.19 to 0.20 | 0.19 to 0.20 | 1.52 to 1.59 |
| `mcp-long`: cancellation release p99 | 0.20 [0.09, 0.47] | 0.27 [0.08, 0.88] | 1.31 [0.50, 3.47] |
| `mcp-long`: long call p99 | 1.04 | 1.04 | 1.07 [1.01, 1.13] |
| `mcp-long`: CPU | 1.03 | 1.03 [1.02, 1.04] | 1.01 |
| `mcp-heavy` (first session): control p99 | 0.33 [0.14, 0.79] | 0.33 [0.14, 0.78] | 0.66 [0.21, 2.04] |
| `mcp-heavy` (rerun): control p99 | 0.22 [0.08, 0.59] | 0.21 [0.08, 0.58] | 0.32 [0.12, 0.85] |
| `mcp-heavy` (rerun): CPU | 1.00 | 1.00 | 1.00 |

- **Against stable tokio, default or tuned, native is better beside long handlers**: with about one worker computing, tokio's median control p99 is 6 to 11 ms, up to the handler's own length, and native's about 2 ms.
- **Against tokio's unstable eager hand-off it is not**: worse with one worker computing. With three it was ahead in one session and undecided in the other.
- **`a2a` decides nothing about control or the other short requests**, whose p99s vary between about 0.3 and 2 ms across runs and sessions. Its tool-call p99 favoured native against tokio default (0.82 [0.74, 0.91]) and unstable (0.83 [0.75, 0.93]).
- **`reference`** (`agent-validate.tsv`), the default at the time, was not distinguishable from unstable tokio on `mcp-long` (control 0.79 [0.53, 1.19]) and far ahead of stable (0.13). It is not eligible as a final configuration (turul-rt ADR-009 D10).
- **`mcp-heavy` is not stable between sessions.** At about 3.8 of 4 workers busy, the tokio servers had median control p99 of 3.4 to 4.8 ms in the first validation and 40 to 90 ms in the two with `h-few`, the handler's own median time nearly the same (11.0 to 11.3 ms). The cause is not established; only ratios within a session are quoted. In the rerun native fell below 0.99 of the offered rate in 4 of 10 runs (lowest 0.953), so completed work was not quite equal there.
- **Errors.** One `mcp-heavy` run of native had 29 failed cancellations and 3 connection errors, of kinds not recorded beyond that; its rerun had none. Stable tokio had connection errors in several runs of both loads. Nothing was leaked or stranded anywhere. Repeating `mcp-heavy` 15 times each (`agent-errors.tsv`), native had no failure and tuned stable tokio had 27 in 3 runs, 15 of them connection resets.

One machine over loopback. Absolute capacity is not measured here.

## Computation on separate workers (`agent-isolation.tsv`)

The same agent-shaped loads, with the computing calls run on a second runtime of the same backend (4 or 2 workers of its own) in place of the 4 that serve. Only the benchmark application does this, the same for every server; a dropped call aborts its computation, which takes effect where the computation yields or before it starts. A screen of 3 runs each, no interval. This screen showed no lead of native over tuned stable tokio with computation isolated. For `mcp-long` and the combined load later runs of 8 rounds supersede that (turul-rt `1ea2946`, `benchmarks/runtime-contract/traces/fairness/`): native with computing on its serving workers is ahead of stable tuned tokio with 2 or 4 computing workers of its own. On `a2a-live` a compute pool is tokio's worst arrangement, so a lead over it says nothing: against shared workers with `event_interval` 7, its best there, native is behind.

Median of control-request p99, ms, inline and then with 4 computing workers:

| | native (`worker-local-handoff`, `mio-few`) | tokio tuned, stable | tokio tuned, unstable |
|---|---|---|---|
| `a2a` | 1.84, 1.87 | 2.16, 2.04 | 1.94, 2.02 |
| `mcp-long` | 2.36, 1.31 | 3.42, 1.39 | 1.25, 0.57 |
| `mcp-heavy` | 74, 2.1 | 1277 (overloaded), 2.2 | 4.1, 1.7 |

- **Control and cancellation gain on every server** under the loads with long handlers. Under `mcp-heavy` all three isolated servers kept at least 0.995 of the offered rate with no failure and control p99 near 2 ms.
- **The computing calls can lose.** The 50 µs `call`s share the computing pool with the 10 ms ones. Under `mcp-heavy` with 4 computing workers their p99 was 34 to 37 ms on all three; on unstable tokio it had been 3.3 ms inline, and the long call's p99 rose from 14 to 43 ms.
- **Unstable tokio's lower medians are not settled**: the isolated runs of the three servers overlap, and on `a2a` its median is above native's.
- **The stable tokio inline rows of this session look worse than before** (`a2a` 1.82 cores against 1.68 in validation, tool calls slower), for a reason not established, so its inline to isolated change may be overstated.
- **It costs CPU**, about 0.1 to 0.35 of a core for native and unstable tokio across the three loads.
- **The computing pool must hold the load.** With 2 workers for `mcp-heavy`, which needs about 3, at least one load fell to about a tenth of its rate on every server and calls waited seconds, while control p99 stayed at 1 to 2 ms.
- Not covered: blocking work (no load blocks a thread), memory (not recorded), and cancellation of computation under load.

**For a framework that migrates:** a handler that names no class needs no change. A framework that knows a call computes spawns it with `RequestContext::task` and a turul-rt `TaskClass`, cancelled with the request; computing workers are the native backend's `compute_workers` option, off by default. The second runtime measured above came before that option; what the classes do under load is measured in turul-rt (`benchmarks/runtime-contract/traces/compute-separation`).

## Two machines

Maximum server capacity is **unverified**: nothing on one machine can measure it. `ceiling.py fixed` runs the server on a second machine when `REMOTE` is a command prefix that reaches it and `BIND` is its address there; the load and the rows stay on the first. Build the server binaries on the second machine at the same revisions, then:

```bash
REMOTE="ssh USER@HOST" BIND=ADDRESS RATES="0 50000 150000" RUNS=10 \
  benchmarks/rpc/ceiling.py fixed two.tsv x tokio=/path/there/tokio mio-few=/path/there/native:mio-few
benchmarks/rpc/summary.py --base tokio two.tsv
```

CPU a request and requests a second come from the server's own counts, so they hold across machines. The server listens on the network while a run lasts: use a private one. Not yet run across two machines; only the command path has been exercised, on one.

## Where it stands

On the stock reactor Turul native is at 0.95 to 0.96 of Turul tokio's throughput saturated, with 3.6% more CPU a request, and at parity or better in CPU at 75,000 a second. With edge-read and the three changes it is at tokio: throughput 0.998, CPU 1.005 saturated, 0.944 at 75,000 a second. Those saturated figures are taken at the loopback ceiling, under a load that two workers can absorb: they compare the servers there, not their capacity, and the larger lever is how many workers are active. Whether either backend can serve more than the other is not known, and p99 at a fixed rate is not settled.

turul-rt has since built reactor drivers of its own in safe Rust (`mio`, `mio-per-worker`, `mio-few`). On `mio-few`, CPU a request is at or below tokio's from 50,000 to 150,000 a second (see Fixed rates) and short requests keep a lower p99 beside long ones (see Mixed load). They are experimental settings. Since turul-rt `06e82e8` the development default is `worker-local-handoff` on `mio-few`; `reference` on async-io was the default when these figures were taken. A wake-up fix in turul-rt (`dacaf3b`) came after them and costs CPU at fixed rates in its runtime-only study, so the CPU figures for `mio-few` here are not to be carried forward. edge-read is a patch to a dependency and is not a default either; it must only be built at turul-rt `6ed2e64` or earlier, relies on kqueue behaviour and is not shown to work on Linux.

On Linux with pinned cores, at turul-rt `7a86038`, the criteria are not met either. No native setting taken to ten runs is inside 1.05× of stable tokio on every `a2a` p50 and p99 (nearest: `DRIVER=mio`, one worker a core, at 50,000/s, out only on control p50 at 1.06), and the one compared on echo, `worker-local` with `TURN=tasks:200`, is not at any fixed rate. On `mcp-long` native is far ahead at level CPU, which is the metric chosen beforehand. CPU a request is within 1.03× of stable tokio for those settings on echo and the agent-shaped loads.

The maintainer then split the question (a default, and a profile for each workload), and under those criteria at turul-rt `be68808` the MCP-shaped profile passed, the A2A-shaped profile did not and the native default did not: see Default and profiles below. The MCP pass is superseded by Linux, qualification of each workload, at the end.

## Linux, default and profiles (`linux-eval-*.tsv`, turul-rt `be68808`)

The same machine, 4 server workers on CPUs 0-3, load on the other die, 2026-12-25; turul-http `d0ce1dc`, commands, rules and scripts in `linux.env`. Judged by the criteria in [`park-review.md`](park-review.md). Three loads: **A2A**, the `a2a` shape at 50,000 and 100,000 requests a second over 1,000 connections beside 1,000 streams held open, each sending an event every 500 ms; **MCP**, `mcp-long` at 30,000 and 60,000; **combined**, both shapes offered to one server together at 50,000 and 100,000 requests a second in all: the traffic that grows with the rate is split half to each shape, each shape's computing calls are at half their own rate (250/s that yield, 50/s that do not), one control load at 500/s, and the same held streams. Server threads are measured pinned one to a CPU and unpinned (held to the four as a set). A ratio is over the limit above 1.03× for CPU a request, or 1.05× for the p50 or p99 of a short request, control, streaming, held-stream delivery or cancellation; the computing calls are reported in the rows and not judged. No run had a failed request, a stranded or a leaked task.

A 3-run screen chose one native setting and one stable Tokio a workload; 10 fresh paired runs then judged them. Both workloads took `CANDIDATE=worker-local-slots` with `TURN=adaptive:50`. The rule fixed for Tokio (fewest ratios over the limits against its default, then the lowest score) chose the default, because each tuned stable setting had at least one ratio over in the screen; so the tuned Tokio with the lowest screen score was paired as well (`event_interval` 7 for A2A, `event_interval` and `global_queue_interval` 31 for MCP, both on combined); that was added after the screen.

**Profiles**, ten runs, the setting over Tokio's default. The primary metric was fixed before the rows: stream p99 at 100,000/s for A2A, control p99 at 60,000/s for MCP.

| | Unpinned | Pinned |
| --- | --- | --- |
| A2A: ratios over a limit | 15 | 4 (all at 100,000/s: poll p50 1.08, p99 1.14, control p99 1.18, stream p99 1.18) |
| A2A: stream p99, 100,000/s | 2.35× [1.92, 2.88] | 1.18× [1.09, 1.28] |
| A2A: CPU a request | 1.02× to 1.03× | 1.02× |
| MCP: ratios over a limit | 0 | 0 |
| MCP: control p99, 60,000/s | 0.092× [0.084, 0.100] | 0.069× [0.066, 0.071] |
| MCP: CPU a request | 1.01× | 1.01× |

- **MCP passes, unpinned included.** It also has nothing over a limit against the tuned stable Tokio, whose control p99 at 60,000/s is 0.90× of the default's (1.00× at 30,000/s). The native default passes this load too, with control p99 at 0.16× at 60,000/s and 0.19× at 30,000/s (unpinned).
- The MCP lead is over stable Tokio. In the screen, unpinned, Tokio with `eager_driver_handoff` (`tokio_unstable`, not in the gate) had control p99 at 0.03× to 0.07× of stable Tokio's, and the profile's control p99 was 1.48× and 1.39× of it at the two rates. It was not taken to ten runs.
- **A2A fails.** Unpinned, the chosen setting is worse than the native default on send, poll and stream p99: send 1.52× and 1.88×, stream 2.04× and 2.35× of Tokio's, against the default's 1.13×, 1.06×, 1.21× and 1.23×. Against `event_interval` 7 it has 16 ratios over unpinned and 5 pinned.

**The general-purpose default**, the native default over Tokio's default, ten runs: it fails. On combined, 15 ratios are over unpinned and 14 pinned: p50 of sends 1.23× to 1.48×, polls 1.11× to 1.40×, notifications, streams and progress above 1.05×, and release p50 to 1.21×; at 100,000/s control p50 1.85× to 1.86× and held-stream delivery p99 3.4× to 4.8× (about 100 µs against 23 µs unpinned), with p50 1.08× unpinned; at 50,000/s delivery p99 1.06× pinned and 1.76× unpinned. Its p99s under this load are far lower than Tokio's, whose requests wait behind the non-yielding handlers: at 50,000/s unpinned, control p99 0.08× [0.06, 0.11] of Tokio's (medians of the ten runs 0.48 ms and 8.2 ms). On the loads alone it fails A2A (16 ratios over unpinned, 10 pinned) and passes MCP.

Tuned stable Tokio beside it: on A2A, `event_interval` 7 is inside every limit against Tokio's default pinned, and over on two p99s at 100,000/s unpinned (poll 1.07× [0.87, 1.31], stream 1.08× [0.88, 1.33]: within noise). On combined neither tuned setting is inside the limits, pinned or unpinned (ratios over: `event_interval` 7 2 pinned and 19 unpinned, the 31/31 pair 11 and 14); unpinned at 100,000/s their request p99s are 1.2× to 1.6× of the default's, every interval including 1.

**By interval** ([`park-review.md`](park-review.md)), the same rows, pass, fail and inconclusive, unpinned then pinned: A2A profile 11, 9, 6 and 20, 3, 3; default on combined 24, 8, 10 and 26, 7, 9; default on A2A 7, 7, 12 and 13, 5, 8; MCP, the profile and the default, all 26 pass in both, and the profile also against `e31g31`. No verdict changes.

**Not established.** The counts include ratios whose interval includes 1: with the lower bound above 1 they are 12 unpinned and 4 pinned for the A2A profile, 10 and 10 for the default on combined, 11 and 9 on A2A; the verdicts are the same. Held-stream delivery is timed from when the server sends an event, not when it was due, so a late timer is not in it. The setting was chosen on 3-run screens, one setting a workload for both placements. The primary metrics were named by this session, not by the maintainer. One machine over loopback, the load on its other die; the held streams are this harness's, not either framework's.


## Linux, newer turul-rt settings (`linux-next-*.tsv`, turul-rt `f1447db`)

The same machine, loads and limits as the section above, 2026-12-25; turul-http `bd5f3bc`, turul-rt `f1447dbeb67cf5eab6e04c427f8baf8f37cfda2c` (its crates and manifests as at `11c7e17`). Each new setting is set over the native default. No run had a failed request, a stranded or a leaked task.

**Screen**, 3 runs, pinned and unpinned. A setting went on to ten runs on a load if, unpinned, it had fewer ratios over the limits against Tokio's default than the native default and, on the loads alone, than `worker-local-slots` with `TURN=adaptive:50`; the rule was written before the rows.

| Ratios over a limit, unpinned (lower is better) | MCP | A2A | Combined |
| --- | --- | --- | --- |
| native default | 0 | 16 | 15 |
| `worker-local-slots`, `adaptive:50` | 0 | 12 | |
| `PROFILE=mixed-compute` | 0 | | |
| `SUMMON=any` | | | 9 |
| `TURN=adaptive:250` | | | 11 |
| `FRESH_FIRST=1` | 0 | 17 | 13 |
| `FRESH_FIRST=8` | | 14 | 14 |
| `mio-per-worker`, `owned` | 3 | 19 | 19 |
| `mio-per-worker`, `owned-lending` | 0 | 20 | 20 |

- `mixed-compute` is the native default with `SUMMON=any` under another name, so its MCP cell and `SUMMON=any`'s combined cell are one setting.
- Nothing went further on the loads alone. On MCP nothing could, the native default having no ratio over; on A2A the best new setting was `FRESH_FIRST=8` with 14.
- On MCP at 60,000/s unpinned, `mixed-compute` had control p50 at 3.8× [2.5, 5.8] of `worker-local-slots` with `adaptive:50`, notification and progress p50 at about 2.8×, and no difference shown in control p99.
- The owned-connection settings were far worse on all three loads: A2A stream p99 3× to 12× of Tokio's, combined held-stream delivery p99 47× to 135×, and MCP p99s 3× to 6× of the native default's (`owned-lending` has no MCP ratio over because Tokio's are higher still).
- Tuned Tokio was screened beside them: over a limit against its default on 2 ratios unpinned and 4 pinned for `event_interval` 7 on A2A, and 5 and 1 for the 31/31 pair on MCP, every interval including 1.

**Ten paired runs on combined.** Ratios over a limit against Tokio's default, and in brackets those whose 95% interval is wholly over the limit (the section above counts intervals above 1); then three figures at 100,000/s over the native default, unpinned / pinned, of which only `adaptive:250`'s p50s and `SUMMON=any`'s unpinned control p50 have intervals excluding 1.

| Setting | Over, unpinned | Over, pinned | Control p50 | Send p50 | Held-stream delivery p99 |
| --- | --- | --- | --- | --- | --- |
| native default | 17 (14) | 14 (7) | 1 | 1 | 1 |
| `SUMMON=any` | 15 (8) | 9 (6) | 0.89× / 1.01× | 0.92× / 1.00× | 0.83× / 0.86× |
| `TURN=adaptive:250` | 14 (7) | 7 (3) | 0.62× / 0.64× | 0.82× / 0.85× | 6.2× / 4.3× |
| `FRESH_FIRST=1` | 16 (13) | 13 (8) | 0.94× / 1.02× | 0.97× / 1.03× | 1.43× / 0.94× |
| `FRESH_FIRST=8` | 15 (12) | 11 (5) | 0.97× / 1.09× | 0.98× / 1.01× | 0.50× / 0.43× |

- **None passes on combined**, so the default's verdict is unchanged.
- `TURN=adaptive:250` brings p50 nearest to Tokio's at 100,000/s, not at 50,000/s (send p50 1.48× unpinned, the default 1.45×). It pays for it at 100,000/s unpinned: median held-stream delivery p99 0.72 ms, against 0.10 ms for the default and 0.02 ms for Tokio, and request, control and stream p99s 1.2× to 1.4× of the default's.
- `FRESH_FIRST=8` halves the delivery p99 at 100,000/s (0.05 ms unpinned) but brings no p50 consistently nearer to Tokio's, and raises stream and progress p99 there unpinned to 1.3× of the default's.
- `SUMMON=any` lowers p99s against the native default, by about a third at 50,000/s unpinned and by 14% to 21% at 100,000/s pinned, but not the p50s that fail. No ratio of it against the default is wholly above 1.

## Linux, combined settings (`linux-combo-*.tsv`, turul-rt `891b9e2`)

2026-12-25, turul-http `1c0eff6`, unpinned; commands and rule in `linux-combo.env`. No run had a failed request, a stranded or a leaked task.

**How often a busy worker looks at the reactor**, `combined` at 100,000/s, 6 rounds, medians:

| Server | Control p50, µs | Control p99, µs | Poll p50, µs |
| --- | --- | --- | --- |
| native default | 164 | 1,330 | 286 |
| `TURN=tasks:61` | 158 | 1,410 | 266 |
| `TURN=tasks:7` | 56 | 1,863 | 158 |
| `TURN=adaptive:50` | 61 | 1,733 | 148 |
| Tokio default | 83 | 7,935 | 197 |
| Tokio, `event_interval` 7 | 34 | 8,114 | 156 |

CPU a request was 29.0 to 29.2 µs for native and 28.7 µs for Tokio. Looking more often accounts for most of the native default's control p50 gap, not all of it against `event_interval` 7, and raises control p99.

**Combined settings**, `a2a-live` at 50,000 and 100,000/s, 3 rounds, both drivers × `TURN` (unset, `adaptive:250`, `adaptive:50`) × `FRESH_FIRST` (unset, 1, 8), with `worker-local-slots` and `worker-local` at `adaptive:50` as controls. Ratios over a limit against `event_interval` 7: default Tokio 4, slots 14, `FRESH_FIRST=8` 15, `adaptive:250` with 8 15, `adaptive:50` with 8 16, native default 17, `worker-local` 17, the other five settings on `mio-few` 18, every `DRIVER=mio` setting 18 to 22. **No combination goes forward**: none has fewer than the default and both of its single settings.

## Linux, a driver that shares woken tasks (`linux-share-*.tsv`, turul-rt `e5e66ee`)

2026-12-25, unpinned, turul-rt branch `driver-shares-woken` (`DRIVER=mio-few-share`: the driver keeps the first task a turn wakes and shares the rest). Commands, both ranking rules and the change between them are in `linux-share.env`. No run had a failed request, a stranded or a leaked task.

Ten rounds on `a2a-live` and `combined` at 50,000 and 100,000/s and `mcp-long` at 30,000 and 60,000, ratios to Tokio with `event_interval` 7:

| | native default | slots, `tasks:7` | `mio-few-share` | Tokio default |
| --- | --- | --- | --- | --- |
| Ratios over a limit, all six loads (interval wholly over) | 39 (33) | 16 (11) | 36 (26) | 30 (15) |
| `a2a-live` poll p99, 50k / 100k | 1.32 / 1.36 | 1.97 / 1.92 | 1.21 / 1.24 | 1.02 / 0.99 |
| `a2a-live` control p99, 50k / 100k | 1.43 / 1.72 | 1.39 / 1.57 | 1.28 / 1.73 | 1.06 / 1.22 |
| `a2a-live` poll p50, 100k | 1.77 | 1.05 | 1.54 | 1.09 |
| `combined` control p50, 100k | 4.94 | 1.00 | 4.81 | 2.71 |
| `combined` control p99, 100k | 0.18 | 0.16 | 0.17 | 1.04 |
| `combined` held-stream delivery p99, 100k | 5.99 | 2.42 | 5.91 | 1.01 |
| `mcp-long` control p99, 30k / 60k | 0.19 / 0.15 | 0.04 / 0.09 | 0.19 / 0.14 | 1.00 / 0.96 |

- **None passes.** Computing calls are not counted, as above; slots' are over too on `combined` (`busy` p99 1.13× and 1.14×).
- `worker-local-slots` with `TURN=tasks:7` has nothing over on `mcp-long`, and on `combined` send p50 1.18× at 50,000/s and held-stream delivery p99 2.42× at 100,000/s (the third ratio counted there, delivery p50 1.06×, is one microsecond at the clock's resolution, as is delivery p50 1.07× for every other server on `a2a-live` at 50,000/s). On `a2a-live` its send, poll and stream p99 are 1.8× to 2.6× of Tokio's and release p99 1.4× to 2.5×: 1.4× to 2.1× of the native default's on send, poll and stream. On `combined` at 100,000/s its request p99s are 1.2× to 1.4× of the default's, though far below Tokio's.
- `mio-few-share` against the native default: `a2a-live` poll p99 8% to 9% lower at both rates, stream p99 14% and 19% lower, stream p50 at 100,000/s 0.65×, `combined` stream p99 at 100,000/s 0.75× and `mcp-long` progress p99 at 60,000/s 0.71×. No difference is shown in `a2a-live` control p99. `combined` control and send p50 are where the default has them, its stream p50 9% to 15% lower. Held-stream delivery p99 on `a2a-live` at 100,000/s is 1.49× of the default's.

## Linux, A/A and a bound on a busy worker's look (`linux-busy-*.tsv`, turul-rt `aab89a6`)

2026-12-25, turul-http `c915421`; commands and rule in `linux-busy.env`. **cpu-mask**: server held to four CPUs as a set. **pinned**: one worker a CPU. No run had a failed request or stream, a stranded or a leaked task.

**What five paired rounds can tell apart.** Each server was run twice under two names, the native default and Tokio with `event_interval` 7, on `a2a-live` and `combined` at 100,000/s. A metric resolves 5% here only if both pairs' 95% intervals have a half-width of 5% or less.

| Load, placement | Within 3% | Within 5% | Everything else |
| --- | --- | --- | --- |
| `a2a-live`, cpu-mask | CPU | send, control and delivery p50 | inconclusive at this precision |
| `a2a-live`, pinned | CPU, control and delivery p50 | send p50 and p99 | inconclusive |
| `combined`, cpu-mask | CPU, delivery p50 | none | inconclusive |
| `combined`, pinned | CPU | none | inconclusive |

A server was also told apart from itself (interval excluding 1) on one ratio under the mask (`event_interval` 7 control p99, 1.24× [1.00, 1.54]) and on six pinned (the largest, native control p50 on `combined`, 1.29× [1.09, 1.53]): 7 of 136, about what 95% intervals give by chance, so a single interval just past a limit is weak evidence. `event_interval` 7's `combined` request p99s varied between runs by up to 8× to 11×, in both placements. The latencies are whole microseconds, so a delivery or control p50 of 12 to 20 µs that did not move has not been shown to resolve 3%. These are the defaults' spreads over five rounds, not the screen's.

**Send lateness.** How long after it was due a live stream's task ran to send, so timer and queueing together: on `a2a-live` under the mask a median 43 to 44 µs on native and 0.8 ms on Tokio with `event_interval` 7 (p99 0.74 to 0.85 ms against 1.6 ms); on `combined` p99 1.8 to 1.9 ms against 10 to 11 ms (7.6 ms in the screen). Delivery latency is timed from the send, so it holds none of this.

**The screen**, cpu-mask, 8 rounds, all native with `TURN=tasks:7`, ratios over the unbounded look:

| | `BUSY_EVENTS=8` | `=32` | `=8`, `SUMMON=never` |
| --- | --- | --- | --- |
| `a2a-live` poll p99 | 0.76 [0.66, 0.87] | 0.71 [0.62, 0.80] | 1.11 [0.99, 1.26] |
| `a2a-live` control p99 | 0.67 [0.60, 0.75] | 0.67 [0.60, 0.74] | 1.20 [0.98, 1.47] |
| `a2a-live` pass / fail / inconclusive | 8 / 1 / 4 | 11 / 0 / 2 | 4 / 2 / 7 |
| `combined` pass / fail / inconclusive | 12 / 5 / 4 | 11 / 0 / 10 | 1 / 6 / 14 |
| `mcp-long` pass / fail / inconclusive | 2 / 2 / 9 | 10 / 0 / 3 | 1 / 3 / 9 |

- **No bound goes forward.** `=32` meets the 10% on both `a2a-live` metrics, but on `combined` notification, control, stream and progress p50 (1.06× to 1.11×), notification p99 (1.52×) and release p99 (1.14×), and on `mcp-long` release p99 (1.12×), are over 1.05× as measured. None of those fails under the interval rule: each is inconclusive, and more rounds might settle it. The notification p99 comes from one round of eight (without it 0.80×); the verdict does not rest on it.
- `=8` fails on `a2a-live` poll p50 (1.17×), `combined` p50 (poll 1.25×, progress 1.41×) and `mcp-long` control and progress p50. With `SUMMON=never` it is worse on `a2a-live` (stream p50 1.17×, delivery p99 1.58×).
- Against Tokio with `event_interval` 7, `=32` has `a2a-live` poll p99 1.15× [1.04, 1.28] and control p99 1.52× [1.37, 1.67] (unbounded 1.63× and 2.27×). On `combined` the largest failure with `TURN=tasks:7` is held-stream delivery p99: 42× unbounded (0.94 ms against 23 µs), 33× with `=8`.

### Validation of a bound of 32 (`linux-busy-validate-*.tsv`)

Run although the screen's rule was not met: the ratios over 1.05 were all inconclusive, and more runs are how those are settled. Of the seven, hand-off under the mask now passes `combined` notification p50 and p99 and release p99; `combined` control, stream and progress p50 and `mcp-long` release p99 are still inconclusive. Ten paired rounds, `a2a-live` at 50,000 and 100,000/s, `combined` at 100,000 and `mcp-long` at 30,000 and 60,000: 73 judged ratios a comparison, with the native default as a fourth arm. Hand-off and slots, each with `TURN=tasks:7`, were run one after the other. Pass / fail / inconclusive:

| | hand-off, cpu-mask | hand-off, pinned | slots, cpu-mask | slots, pinned |
| --- | --- | --- | --- | --- |
| `=32` over unbounded | 45 / 0 / 28 | 31 / 0 / 42 | 37 / 0 / 36 | 46 / 0 / 27 |
| `=32` over `event_interval` 7 | 48 / 13 / 12 | 48 / 6 / 19 | 51 / 9 / 13 | 64 / 3 / 6 |
| unbounded over `event_interval` 7 | 47 / 13 / 13 | 51 / 6 / 16 | 53 / 10 / 10 | 61 / 4 / 8 |
| `a2a-live` 100k poll p99, `=32` over unbounded | 0.67 [0.56, 0.79] | 1.01 [0.92, 1.10] | 0.63 [0.52, 0.75] | 0.86 [0.79, 0.94] |
| `a2a-live` 100k control p99, the same | 0.61 [0.52, 0.73] | 1.14 [1.03, 1.26] | 0.98 [0.82, 1.16] | 1.02 [0.91, 1.14] |

- **No setting is within every limit.** In these runs `=32` fails nothing against its unbounded look, but too many ratios stay inconclusive to call it within them. The native default is furthest from `event_interval` 7: 24 fail under the mask, 13 and 18 pinned.
- The bound's `a2a-live` gain is shown at 100,000/s and mostly under the mask; at 50,000/s every interval there takes in 1. Pinned, hand-off shows no gain and its control p99 is worse (1.14×); slots gains on poll p99, and 4% on send p99.
- The nearest to `event_interval` 7 is slots with `=32`, pinned: three fail (`a2a-live` 100k control and stream p99, 1.25× and 1.20×; `combined` held-stream delivery p99, 1.24×). Under the mask the same setting fails nine.
- Held-stream delivery p99 on `combined` is far over `event_interval` 7 with hand-off and `tasks:7` (37× with `=32` and 43× unbounded under the mask, 26× and 24× pinned; medians 0.5 to 1 ms against 23 µs) and much nearer with slots (2× under the mask, 1.2× to 1.3× pinned). It is timed from the send; the end-to-end figure is below.

### The full look's wake (`linux-wake-*.tsv`, turul-rt `8ecbd84`)

Hand-off with `tasks:7`: unbounded, `BUSY_EVENTS=32`, and `=32` with `BUSY_WAKE=no`, which turns off the wake a full look sends and leaves a blocking wait's. Ten rounds under the mask, six pinned.

- Under the mask, without the wake `a2a-live` poll p99 is 1.37× [1.23, 1.52] and control p99 1.68× [1.39, 2.02] of `=32` with it, and no gain over unbounded is shown (0.93 [0.79, 1.10] and 0.92 [0.68, 1.23]).
- Pinned, neither form of the bound differs measurably from unbounded on those two, though intervals reaching 1.25 do not show them equal.
- Against unbounded, `=32` with the wake fails one ratio in each placement here: `mcp-long` release p50 (1.42×) under the mask and `combined` stream p50 (1.15×) pinned. Both were inconclusive in the validation.
- **Held-stream events end to end**, from due to read, the two added event by event, for the three hand-off settings. p50 is far lower than on `event_interval` 7 in both placements (0.11 to 0.13 ms against 0.77 to 0.79 ms on `combined`, 0.06 against 0.85 ms on `a2a-live`). p99 on `combined` is lower under the mask (medians 2.6 to 2.9 ms against 11 ms, ratios 0.24 to 0.26×) but not shown to be pinned, where `event_interval` 7 ranged from 1.6 to 12 ms between rounds and every interval takes in 1. The delivery figure alone leaves out Tokio's later send.

## Linux, twenty rounds of slots with and without a bound (`linux-settle-*.tsv`, turul-rt `8ecbd84`)

2026-12-26, turul-http `b92a4e4`; command and scorer in `linux-settle.env`. `worker-local-slots` with `TURN=tasks:7`, unbounded and `BUSY_EVENTS=32`, beside Tokio with `event_interval` 7: fresh rows, not pooled with the validation's. 73 judged ratios a comparison (computing calls left out, as above; `busy` p99 on `combined` is over for both under the mask, 1.14× and 1.16×), pass / fail / inconclusive:

| | cpu-mask | pinned |
| --- | --- | --- |
| `=32` over unbounded | 60 / 0 / 13 | 48 / 0 / 25 |
| `=32` over `event_interval` 7 | 52 / 8 / 13 | 64 / 4 / 5 |
| unbounded over `event_interval` 7 | 51 / 11 / 11 | 64 / 4 / 5 |

- **Neither is within every limit.** Pinned, `=32` fails on `a2a-live` 100k control p99 (1.24×), stream p99 (1.18×) and release p99 (1.18×) and on `combined` held-stream delivery p99 (1.26×). Under the mask it fails eight: send, poll and stream p99 on `a2a-live` 50k (1.36× to 1.58×), send, poll, control and stream p99 at 100k (1.15× to 1.49×) and `combined` delivery p99 (2.15×).
- Under the mask the bound takes `a2a-live` send, poll and stream p99 down to 0.53× to 0.67× of unbounded, and control p99 to 0.76× to 0.84×. Pinned it does little: at 100,000/s poll p99 0.92× and send p99 0.95×, control p99 worse (1.06×), and no difference shown at 50,000/s. The two also fail different ratios there: unbounded poll p99 (1.14×), `=32` release p99.
- **Held-stream events end to end**, from due to read, are ahead of `event_interval` 7 with or without the bound. p99 on `combined`: `=32` 0.30× [0.22, 0.42] under the mask and 0.25× [0.20, 0.33] pinned (medians 2.4 to 2.5 ms against 11 ms), unbounded 0.32× and 0.25×; on `a2a-live` 100k `=32` 0.61× and 0.68×. p50 is 0.14× to 0.15× on `combined`, 0.07× on `a2a-live`. Tokio still ranged from 1.5 to 15 ms on `combined` p99 over both placements and was ahead in 3 of 20 rounds under the mask and 1 of 20 pinned. The hand-off settings, which six pinned rounds left open on this metric, were not run again.
- These rows leave out events still on their way at the end of a run, which can understate a server that is behind; the delivered rate was 1,997 to 2,002 a second against 2,000.

## Linux, two screens (`linux-tokio-busy-*.tsv`, `linux-watched-*.tsv`, turul-rt `3758c88`)

2026-12-26, turul-http `82de045`; commands and scorer in `linux-screens-3758c88.env`. Screens: no pass or fail is taken. Figures are geometric means of same-round ratios; computing calls are not counted. Held-stream events are selected by due time; delivery is still timed from send to read, and end to end from due to read.

**Tuned Tokio, `max_io_events_per_busy_tick`** (3 rounds, cpu-mask), with `event_interval` 7, over the same with the cap unset:

| | `a2a-live` 50k | 100k | `combined` 50k | 100k | `mcp-long` 30k | 60k | all |
| --- | --- | --- | --- | --- | --- | --- | --- |
| 8 | 0.98 | 1.04 | 0.86 | 0.91 | 1.01 | 0.99 | 0.950 |
| 32 | 0.99 | 1.07 | 0.99 | 0.80 | 0.94 | 0.92 | 0.939 |

- "All" is the mean over every judged ratio. Neither value is better everywhere. 32 has the lower mean over all loads and on `combined` 100k takes most p99 to 0.61× to 0.78× (control p99 by round 0.94, 0.26, 0.91), but is over on nine ratios of `combined` 50k, release p99 1.45× among them, and on `a2a-live` 100k control p99 (1.13×); release p99 there is 1.91×, from one round (1.17, 7.02, 0.85). 8 is over on no ratio of `combined` 50k (most p99 about 0.7×), raises `combined` 100k p50 on several classes to 1.2× to 1.4×, and on `a2a-live` 100k has control p99 1.25×, release p99 1.19× and stream p50 1.12×.

**`worker-local-watched`** (6 rounds), `TURN=tasks:7`, alone and with `BUSY_EVENTS=32`, beside `worker-local-slots` and `event_interval` 7 (cap unset). Ranking rule written before the rows: ratios over the limits against `event_interval` 7, over both loads and placements, fewer first.

| of 68 judged ratios an arm | ratios over a limit | geometric mean of ratios |
| --- | --- | --- |
| `worker-local-slots` | 15 | 0.68 |
| `worker-local-watched`, `=32` | 26 | 0.79 |
| `worker-local-watched` | 27 | 0.80 |

- **Slots ranks first on the rule**, but not on every tail. Under the mask on `a2a-live` 100k watched is nearer `event_interval` 7 than slots on send, poll, stream and release p99 (slots over watched 1.32× to 1.53× on the first three); slots is better there on control and delivery p99, and pinned on send, poll, stream and control p99. Slots is itself over on `combined` delivery p99 (2.8× under the mask, 1.3× pinned).
- Watched is over on `a2a-live` 100k request and control tails (control p99 2.1× to 2.7×), several p50s (1.06× to 1.26×) and held-stream delivery p99 (3.4× to 3.7× on `a2a-live`, 27× to 40× on `combined`), with and without the cap.
- **End to end, every native arm is ahead** of `event_interval` 7 on held-stream p99: 0.49× to 0.68× on `a2a-live`, 0.23× to 0.25× on `combined`. On `a2a-live` watched is ahead of slots (slots over watched 1.17× under the mask, 1.24× pinned).
- The cap on watched: under the mask `a2a-live` 100k poll p99 0.87× [0.76, 0.98] and send p99 0.85×, `combined` control p50 worse (1.12×); pinned, no difference shown. 26 against 27 over is a tie.

## Linux, the write timeout and handshake tracking (`linux-overhead-*.tsv`, turul-rt `2dc6f69`)

2026-12-26, turul-http `99ab989` (after) over `a9fc849` (before), native default, cpu mask, 10 alternated rounds, 60 rows, no failures; commands, reading rule and scorer in `linux-overhead.env`. "After" serves with the default 30 s write timeout. Ratios are geometric means of same-round after/before with t 95% intervals; an interval wholly above 1 reads "costs more".

| after over before | echo, 100,000/s | `a2a-live` 50k | `mcp-long` 60k |
| --- | --- | --- | --- |
| CPU a request | 1.000 [0.993, 1.008] | 0.999 [0.997, 1.000] | 1.000 [0.998, 1.002] |

- **No CPU difference is shown**, and the intervals leave less than 1% of one.
- **Latency after warm-up:** no difference is shown on echo (p50 0.99 [0.98, 1.01], p99 1.00 [0.98, 1.03]) or on any `a2a-live` p50 or p99, though several p99 intervals there are wide (stream p99 0.67 to 1.25, release p99 0.74 to 2.22) and do not show the two equal. On `mcp-long`, one of 14 reads "costs more": notify p50, 1.05 [1.00, 1.10].
- **Latency over the whole run**, which takes in the opening of the connections and the last half second (`run_p99_us`): on `mcp-long` notify p99 is 1.57 [1.18, 2.10], call 1.11 [1.00, 1.23] and progress 1.10 [1.01, 1.20]; list, control and tool have points of 1.45, 1.38 and 1.06 with intervals taking in 1, and echo's p99 is 1.00 [0.98, 1.02]. Notify's median of rounds went from 2.1 to 3.7 ms. The cause was not looked into. No rise is shown on `a2a-live`, though its intervals are wide.
- **Not measured:** TLS, which the harness has no case for, so the handshake tracking under `TlsListener` has no figure here; and a peer that stops reading.

## Linux, the failing comparisons again (`linux-remeasure-*.tsv`, turul-rt `694f766`)

2026-12-27, turul-http `6584b46`; command and scorer in `linux-remeasure.env`. `a2a-live` and `combined` at 100,000/s, 10 paired rounds, each placement. `live` here is delivery timed, not comparable with rows before `525ff28`. No failure in 200 rows. The counts below were scored twice, by the scorer in the `.env` and by a second implementation of its rule; no Opus check was made. Pass / fail / inconclusive of 34 ratios:

A held stream's events are timer-scheduled, so from the campaigns after 2026-12-26 they are judged from when they were due (turul-rt's ADR-001, the maintainer's adoption), this one included. The first two columns count that way; the last two time them from creation, as the scorer in the `.env` does.

| | judged: cpu-mask | judged: pinned | from creation: cpu-mask | from creation: pinned |
| --- | --- | --- | --- | --- |
| native default over Tokio default | 17 / 12 / 5 | 19 / 12 / 3 | 14 / 15 / 5 | 17 / 13 / 4 |
| `worker-local-slots`, `TURN=tasks:7`, over `event_interval` 7 | 26 / 6 / 2 | 25 / 1 / 8 | 24 / 7 / 3 | 23 / 2 / 9 |
| the same with `BUSY_EVENTS=32` | 22 / 4 / 8 | 23 / 2 / 9 | 20 / 5 / 9 | 21 / 3 / 10 |

No server here had a compute pool: computing ran on the serving workers, `a2a-live`'s in slices that yield, `combined`'s both yielding and not.

- **Every comparison still fails.** Default against default, `a2a-live` stream p50 is 2.26× under the mask and 2.59× pinned, and `combined` control p50 2.04× and 2.34×.
- **Tuned**, under the mask `a2a-live` stream p99 is 2.43× and poll p99 2.14× without the busy bound, and pinned stream p99 1.15×. With the busy bound, every ratio that fails is in `a2a-live`: control p99 1.38× under the mask and 1.20× pinned.
- Only these two loads at 100,000/s were run. The runtime pin has since moved on; nothing was repeated on it.

### Held-stream delivery from two starting points

The same rows. The handler waits on the runtime's timer for each event's due time, then stamps the event. **Due to receipt** runs from the due time, **creation to receipt** from the stamp, and the difference is how late the timer woke the handler. Figures are medians of 10 runs, native then Tokio; ratios are paired. A percentile of the sum is not the sum of percentiles.

| Load, placement, comparison | Due to receipt p99, µs | ratio | Creation to receipt p99, µs | ratio | Timer late p99, µs |
| --- | --- | --- | --- | --- | --- |
| `a2a-live`, cpu-mask, default | 816 / 1,488 | 0.55 | 34 / 26 | 1.49 | 798 / 1,471 |
| `a2a-live`, cpu-mask, busy32 / e7 | 993 / 1,569 | 0.63 | 23 / 25 | 0.92 | 977 / 1,556 |
| `a2a-live`, pinned, default | 880 / 1,513 | 0.56 | 23 / 25 | 0.91 | 864 / 1,498 |
| `a2a-live`, pinned, busy32 / e7 | 1,022 / 1,566 | 0.65 | 22 / 25 | 0.88 | 1,008 / 1,552 |
| `combined`, cpu-mask, default | 2,137 / 10,457 | 0.27 | 123 / 23 | 7.60 | 1,979 / 10,447 |
| `combined`, cpu-mask, busy32 / e7 | 2,534 / 12,314 | 0.24 | 46 / 22 | 1.98 | 2,517 / 12,304 |
| `combined`, pinned, default | 1,961 / 10,054 | 0.30 | 86 / 23 | 3.68 | 1,908 / 10,036 |
| `combined`, pinned, busy32 / e7 | 2,541 / 9,919 | 0.26 | 28 / 22 | 1.30 | 2,524 / 9,908 |

- **Why they disagree.** Tokio's timer works in milliseconds (its `sleep` documentation), and its median lateness here is about 0.8 ms against native's 0.04 to 0.10 ms. In `combined` its p99 lateness is about 10 ms: these Tokio servers run the computing calls on their I/O workers, which would delay timers, though no trace shows it. Creation to receipt starts after all of that, so it shows only the path from stamp to client, where native's p99 is higher in `combined` by tens of microseconds. That part is not explained.
- **What each qualifies.** Due to receipt is what a subscriber waits, timer included: it is the ratio that is judged. Creation to receipt isolates the write and read path and is reported beside it, to explain; native's higher `combined` p99 there is a cost that the judged ratio does not show.
- **Against a compute pool.** No Tokio server in these rows had one. The later runs that did, at `turul-http` `8119498`, keep the `combined` due-to-receipt lead: turul-rt's `traces/fairness/`.

## Linux, qualification of each workload

2026-12-27, `turul-http` `b87b0e7`, turul-rt `a4c50e3` for the confirmation runs. turul-rt ran and owns them: candidates, rule, rows and scores are in its `benchmarks/runtime-contract/traces/qualification/`. Each side had the same number of candidates, tuned per workload, then ten paired rounds at two loads under a four-CPU mask and again with one worker pinned to each CPU.

- **No profile qualifies.** `mixed-compute` (`worker-local-slots`, `TURN=adaptive:50`, not the shipped preset) is ahead of the best stable Tokio on `mcp-long` control p99 at 60,000/s but no masked case meets every limit; `io-responsive` qualifies nowhere. Tokio's arrangements included `block_in_place` and computing on 4 workers of its own.
- **Defaults against defaults,** native leads on `mcp-long` and is behind on `a2a-live` request latency. Held-stream delivery from when due is ahead on `a2a-live` in every comparison that has it.
- **Capacity of this set-up** (generator and server on one machine) does not differ between the runtimes: `mcp-long`, every server held 80,000/s and none 100,000; `a2a-live`, all held 300,000/s, the highest offered, limit not found. CPU per request is 2% to 3% higher on native on `a2a-live`, inside the 1.03 limit except one inconclusive case, and within about 1% on `mcp-long`. Past capacity on `mcp-long`, native's control p99 is far worse than Tokio's; three rounds, not scored. Those p99 figures come from a control load of 500/s over 4 connections, and turul-rt found them to be mostly the generator queueing its own requests once a reply takes more than 8 ms. The slower replies behind that are on connections used again within a few milliseconds: a handler reading its request body has hyper wake the connection task during its own poll, so the task goes to the back of its worker's queue and a request that arrives before the queue drains waits with it (`turul-http` `c5c2bf7`, `benchmarks/runtime-contract/traces/busy-connection-waits/`; one native setting traced, Tokio not traced). Polling the connection again at once helps some settings and hurts others, so it is not adopted. That does not say why native fares worse than tokio. turul-rt's overload runs (`turul-http` `e0f6bbd`, `benchmarks/runtime-contract/traces/overload/`), five rounds and a screen, have native behind tokio past capacity on control and cancellation p99 in every arrangement, and both recovering from a burst within the 30 s bound.
- **Gap:** the compute-worker arm did not run pinned, because the RPC harness refuses to pin a server with 8 worker threads.

## The keep-alive timer of an event stream (2026-12-30)

`Body::heartbeat` set a timer after every frame: turul-rt counted 16,005 registrations for 1,000 streams of 16 events, none of which expired. It now keeps one for the body and, when that ends before the silence does, sets another for the rest (`heartbeat_keeps_one_timer_however_many_frames_pass`).

Screened on macOS, `mcp-stream-19k`, six rounds of the earlier build, the reused timer and no heartbeat at all, from turul-http `6ed61cc` and turul-rt `7cf613c`:

| Against the earlier build, CPU a request, paired | native | Tokio |
| --- | --- | --- |
| reused timer | median 5.5% less, lower in 2 of 4 pairs | median 9.6% less, lower in 3 of 5 |
| no heartbeat | median 12.5% less, lower in 6 of 6 | median 2.9% less, lower in 3 of 4 |

These six rounds did not size the gain: each server's `progress` p99 fell near 2.5 ms in some runs and near 100 ms in others, two runs could not start for connections still closing, and one reused-timer native run had 25 connections reset.

The resets were then looked for, native, 20 paired runs of the earlier build and the reused timer: all 40 rows passed every check and none had a reset. In the run that had them the server's streams and finals equalled the replies the clients read, so the 25 requests reached no handler, and the changed code runs only on a response a handler returned. That points to connection setup (896 connections opened at once against macOS's queue of 128), which is not shown. Over the 20 pairs, the reused timer against the earlier build:

| Measure | median change [95% interval] | lower in |
| --- | --- | --- |
| CPU a request | −6.2% [−14.9, −0.7] | 15 of 20 |
| `progress` p50 | −2.9% [−13.5, +3.9] | 10 of 20 |
| `progress` p99 | −21% [−97, +88] | 13 of 20 |

CPU is lower; p99 is not decided, its two values occurring in both builds. Thread wake-ups are to be counted on Linux.

The queue in effect for these runs was 128: the server asked for turul-rt's default of 1,024 and macOS caps it at `kern.ipc.somaxconn` (`netstat -Lan` on the running server).

### On Linux (2026-12-30)

turul-http `6ed61cc` (before) against `b817709` (after), turul-rt `7cf613c`, clean release builds, on the AMD 9900X: `mcp-stream-19k`, 12 balanced rounds, 4 workers, server on CPUs 0-3 and load on 6-11 and 18-23. All 48 rows validated with no failure. Medians before and after, and the paired ratio with its 95% interval:

| Measure | native | ratio | Tokio | ratio |
| --- | --- | --- | --- | --- |
| CPU µs a request | 59.04 → 56.44 | 0.956 [0.953, 0.960] | 58.77 → 55.80 | 0.949 [0.947, 0.951] |
| `progress` p50 µs | 286.5 → 283 | 0.989 [0.980, 0.998] | 279.5 → 281 | 1.004 [0.990, 1.018] |
| `progress` p99 µs | 761 → 757 | 0.987 [0.900, 1.082] | 590 → 568.5 | 0.964 [0.951, 0.978] |
| `control` p99 µs | 312.5 → 299 | 0.950 [0.877, 1.030] | 139 → 142.5 | 1.012 [0.946, 1.082] |
| release p99 µs | 345.5 → 342 | 1.080 [0.878, 1.328] | 215.5 → 212 | 0.944 [0.845, 1.054] |
| context switches a second | 17,026 → 16,374 | 0.946 [0.922, 0.970] | 9,098 → 8,613 | 0.951 [0.931, 0.972] |

Timer registrations for 1,000 streamed requests, native: the keep-alive's fell from 15,742 to 1,001; the connections' stayed 81. The listen queue there was 1,024, as asked (`somaxconn` 4,096). Wake-ups, with the streamed call alone at 18,900/s, voluntary switches a request: native 0.737 to 0.697, its I/O thread's 0.187 to 0.155; Tokio 0.380 to 0.373. The raw rows are on that machine and not in the repository.

## HTTP from one core to twelve, and unrestricted (2026-12-30, screening)

turul-http `6f56107`, turul-rt `e644614`, one clean build on the AMD 9900X. `ceiling.py agent`, 3 rounds, native and Tokio, each with its defaults and tuned; the server on one thread of each of N physical cores, or unrestricted (no affinity or worker count, 24 workers). The load shared the machine: rows at 12 cores and unrestricted are contended. Tuned `mcp-stream` settings were not screened for that load. **Screening only: nothing is sized from three rounds.** 226 of 252 rows validated.

p99 µs, native / Tokio / tuned native / tuned Tokio:

| Load, operation | 4 cores | 8 cores | 12 cores | unrestricted |
| --- | --- | --- | --- | --- |
| `mcp-long-50k` `progress` | 13,800 / 43,100 / 10,600 / 15,000 | 2,220 / 13,600 / 2,020 / 3,060 | 1,930 / 10,500 / 1,340 / 2,000 | 1,830 / 9,440 / 549 / 539 |
| `mcp-long-50k` `control` | 4,140 / 14,200 / 2,130 / 2,940 | 1,690 / 11,000 / 981 / 806 | 1,450 / 9,700 / 624 / 447 | 1,470 / 8,730 / 303 / 260 |
| `mcp-stream-19k` `control` | 250 / 123 / 60 / 61 | 164 / 81 / 48 / 48 | 116 / 74 / 56 / 50 | — |
| `a2a-live-50k` `stream` | — | 305 / 899 / 415 / 818 | 231 / 528 / 297 / 513 | — |

What looks worth confirming: Tokio's default is far behind on `mcp-long` and the tuned pair is close; native's default is behind Tokio's on `mcp-stream` `control` and on held-stream delivery in `a2a-live`, the time from a frame being sent to its receipt (148 against 19 µs at 2 cores, 83 to 86 against 22 to 28 at 4 to 12). That leaves out how late the server's timer sent the frame; from due to receipt is a separate figure. CPU a request is within about 10% on the restricted `mcp-long` and `a2a-live` rows, but not everywhere: `mcp-stream` at 12 cores 59.7 / 66.8 / 69.3 / 72.2 µs; unrestricted, `mcp-stream` 81.9 / 72.3 / 91.0 / 79.9 and `a2a-live` 34.9 / 33.8 / 38.9 / 32.6.

Echo as fast as it can be offered, defaults, native / Tokio: 1 core 122k / 123k a second (p99 8.3 / 171 ms), 4 cores 478k / 485k (4.6 / 14.8 ms), 12 cores contended 865k / 1,052k (4.1 / 2.4 ms).

Held streams in `a2a-live-50k`, medians of the validated rows, µs, three rows each. **Delivery** is from a frame being sent to its receipt; **due to receipt** adds how late the server sent it, and is what a held stream is judged by. These rows counted the streams' events from 2 s, not from the 4 s of the rest of the row, which was corrected afterwards.

| Cores | native delivery p99 | native due p50 / p99 | Tokio delivery p99 | Tokio due p50 / p99 |
| --- | --- | --- | --- | --- |
| 2 | 148 | 113 / 1,981 | 19 | 775 / 1,699 |
| 4 | 83 | 52 / 809 | 22 | 853 / 1,646 |
| 6 | 28 | 49 / 201 | 29 | 876 / 1,572 |
| 8 | 85 | 50 / 216 | 27 | 822 / 1,604 |
| 12 (contended) | 86 | 48 / 232 | 28 | 844 / 1,635 |
| unrestricted (contended) | 35 | 36 / 127 | 37 | 827 / 1,547 |

So the delivery figure alone misleads: from due to receipt native is ahead at 4 cores and up, at p50 by an order of magnitude, and behind only at 2 cores' p99. Tuned native is like native; tuned Tokio is like Tokio. At 1 core, saturated, no default Tokio row validated.

**What failed.** At 1 and 2 cores `mcp-long-50k` mostly did not validate, and neither did Tokio's default on `a2a-live` and `mcp-stream` at 1 core, or the overload case at 1 and 4 cores (one cancelling client on each backend): the harness reported clients that left with no release of their handlers. In the rows read, no handler was held: none was live, every one entered had been released, and the operations less the handlers entered are the unreported clients and those of the unmeasured first second together. Those clients gave up (after 100 ms) before their requests reached a handler, which the harness counts against a measured row. The 1-core rows that did validate are saturated (p50 over 1 s) and compare nothing. No overload-and-recovery figure is valid below 12 cores, and the 12-core one was not an overload. The raw rows are on that machine and not in the repository.

