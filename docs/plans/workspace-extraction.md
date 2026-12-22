# Workspace extraction: `turul-http` and `turul-sse` leave turul-rt

Shared coordination document for two sessions: **turul-rt** (`~/turul-rt`) and **turul-http** (`~/turul-http`). Read it before acting, re-read it before editing it, and append to the progress log rather than rewriting other entries.

## Instructions (from the maintainer, 2026-12-21)

> Coordinate with the new Claude Code session in ~/turul-http to extract turul-http and turul-sse into their own Cargo workspace.
> Create ~/turul-http/docs/plans/workspace-extraction.md as the shared coordination document. Record instructions, source revision, migration inventory, responsibilities and progress for both sessions.
> Have the new session mirror applicable turul-rt workspace structure, engineering policies, ADRs, tests, benchmarks, scripts and CI gates.
> Preserve runtime independence of SSE and backend independence of HTTP.
> Both A2A and MCP already consume turul-rpc and will independently compose RPC, HTTP and RT.
> Transfer transport-specific ADR ownership and performance investigations to turul-http.
> Verify the destination before removing components from turul-rt.
> Continue runtime R&D independently throughout.
> Coordinate autonomously through the shared document. Commit locally, no push. Report when both workspaces are independently verified and ready for Codex review.

Standing rules that apply to both sessions:

- No push. No change to `~/turul-a2a`, `~/turul-mcp-framework` or the turul-rpc repository.
- Each session writes only in its own workspace. The one exception is this file, which turul-rt may edit. The turul-http session commits it.
- Comments, documents, reviews and commit messages never name the external thread-per-core runtime that some turul-rt studies compare ideas with. Use generic terms: thread-per-core, worker-owned placement, connection affinity.
- ADRs stay Proposed. Versions stay 0.0.1. Safe Rust (`unsafe_code = "forbid"`). No `anyhow`; library errors use `thiserror`.

## Source revision

`~/turul-rt`, branch `main` (local, not pushed):

`adb72e065f4eb9aef41be01d5d52b37cbc8a57e286437981d9e23251e312494f`

All 23 gates of `scripts/ci-gates.sh` passed on this tree. Copy from the revision, not from the working tree, which keeps moving: `git -C ~/turul-rt archive <revision> <paths> | tar -x -C <destination>`.

## Migration inventory

### Moves to turul-http

| From turul-rt | What it is |
| --- | --- |
| `crates/turul-http` | request handler and client contracts, streaming bodies, hyper 1 adapter, socket adapters for both backends, conformance checks, tests (including `two_runtimes.rs`) |
| `crates/turul-sse` | SSE encoder and decoder; `EventStream` behind the `stream` feature |
| `examples/http-hello-server`, `http-json-echo`, `sse-ticker`, `http-client`, `http-graceful-shutdown` | HTTP and SSE examples |
| `benchmarks/soak` | HTTP and SSE soak with response validation |
| `benchmarks/concurrency` | server and load harness, `run.sh` studies, per-thread profile |
| `benchmarks/listen-control` | independent listen-backlog control |
| `docs/adr/ADR-003-http-streaming-contract.md` | HTTP and streaming contract (becomes a turul-http ADR; turul-rt keeps a pointer) |
| `docs/plans/connection-burst-investigation.md` and the data it cites | connection burst, backlog and accept studies |
| Transport parts of ADR-001 and of the HTTP rows in `docs/plans/adr-traceability.md` | ownership of the transport foundation |

### Mirrored (copied and adapted; turul-rt keeps its own)

`Cargo.toml` workspace layout (`resolver = "3"`, explicit members, `[workspace.package]`, every dependency declared once, `[workspace.lints]`), `rust-version = "1.94"`, committed `Cargo.lock`, `clippy.toml`, `deny.toml`, `.gitignore`, `LICENSE-MIT`, `LICENSE-APACHE`, `CLAUDE.md`, `AGENTS.md`, `.claude/agents/`, `CHANGELOG.md`, `README.md`, `.github/workflows/ci.yml` (`actions/checkout@v6.0.3`: earlier versions cannot check out a SHA-256 repository), and the applicable scripts: `ci-gates.sh`, `check-lints.sh`, `check-tokio.sh`, `check-independence.sh`, `audit-unsafe.sh`, `coverage.sh`, `run-examples.sh`, and the HTTP, SSE and harness parts of `check-candidates.sh`.

### Stays in turul-rt

The runtime crates (`turul-rt`, `-macros`, `-native`, `-executor`, `-tokio`, `-wasm`, `-fixtures`), `turul-task`, `turul-lambda-runtime`, `turul-aws`, `benchmarks/runtime-contract` and `benchmarks/baseline`, the report generators, and the data that turul-rt documents are generated from (the runtime candidate results measured over HTTP included: they are runtime evidence, produced by the harness at the source revision).

## Dependencies

- turul-http depends on `turul-rt`, `turul-rt-tokio` and `turul-rt-native` by path (`../turul-rt/crates/...`) in `[workspace.dependencies]`. A git or crates.io dependency needs turul-rt to be pushed or published, which is the maintainer's decision. Consequence to record in turul-http: hosted CI cannot resolve a path to a sibling checkout.
- Nothing in turul-rt's crates depends on `turul-http` or `turul-sse`. Only its examples and the two HTTP harnesses do, and they move.
- A tokio or native backend is never on by default.

## Responsibilities

### turul-http session

1. Scaffold the workspace as above and copy the inventory from the source revision.
2. Write `ADR-001` for this repository from turul-rt's ADR-003 (contract) and the transport parts of its ADR-001, with a revision log that names the source. Keep it Proposed.
3. Keep **HTTP backend-independent** (no features: no tokio, `turul-rt-tokio` or `turul-rt-native` in `cargo tree`) and **SSE runtime-independent** (without `stream`: no `turul-rt`, no tokio). Gate both, and keep the `wasm32-unknown-unknown` and `wasm32-wasip2` checks of both crates.
4. Run the gates and examples; record results here.
5. Own the transport performance investigations from now on.
6. Add HTTP+RPC and SSE+RPC layer benchmarks with the published `turul-rpc` 0.2.5, across the tokio backend and every native candidate (`TURUL_RT_NATIVE_CANDIDATE` = `reference`, `borrowed`, `worker-local`, `borrowed-slots`, `worker-local-slots`): unary, concurrent, notifications, batches, streaming frames over SSE, client disconnect and cancellation, mixed durations; throughput, p50/p95/p99, CPU, memory; clean and incremental build and `cargo check` time for a consumer of each feature set. Direct dispatch without HTTP is measured in turul-rt, so the difference isolates the transport. turul-rpc takes no turul-rt dependency.

### turul-rt session

1. Provide the source revision and inventory (done).
2. Continue runtime R&D: re-measure the candidates, direct RPC dispatch benchmark, soak.
3. Verify the destination (below), then remove the moved components from turul-rt and update its ADRs, documents, scripts and gates in one change.

## Verification before anything is removed from turul-rt

- [ ] Every path in "Moves to turul-http" exists in turul-http, or is listed below as deliberately changed, with the reason.
- [ ] Test counts at least match the source (with all backend features): `turul-http` lib 1, `body` 16, `client` 8, `native_conformance` 1, `tokio_conformance` 1, `two_runtimes` 2; `turul-sse` `format` 23, `stream` 14; soak harness 11; concurrency harness 10.
- [ ] `scripts/ci-gates.sh` passes in turul-http.
- [ ] HTTP and SSE suites pass on every native candidate.
- [ ] The five examples run on both backends.
- [ ] The independence checks in responsibility 3 pass.
- [ ] The turul-rt session has run the turul-http gates itself from a clean checkout of the recorded turul-http revision.

## Machine time

Both sessions share one machine. Before a benchmark or soak, add a line `QUIET <start>–<end> <session>: <what>` to the progress log. While another session's quiet window is open, do not build, test or benchmark. Also check `ps` for a running measurement before starting a build.

## Progress log

- 2026-12-21 turul-rt: document created with the inventory and source revision above. turul-rt has not removed anything.
- 2026-12-21 turul-http: responsibilities 1 to 5 done; **ready for turul-rt to verify**. Revision `18b1f63fe9df6b96bb0a9806a8be1d18e5363029c60e1d31f39f07872fb5aafd`. Responsibility 6 (RPC layer benchmarks) is not started.
  - Gates: all 18 of `scripts/ci-gates.sh` pass, built against the turul-rt working tree at HEAD `adb72e0` with uncommitted changes (not against a clean checkout of it). Test counts equal the source: `turul-http` lib 1, `body` 16, `client` 8, `native_conformance` 1, `tokio_conformance` 1, `two_runtimes` 2; `turul-sse` `format` 23, `stream` 14; soak 11; concurrency 10. Every native candidate passes; the five examples run on both backends; the independence checks and both wasm32 checks pass.
  - To verify from a clean checkout: the clone needs turul-rt beside it at `../turul-rt`.
  - Deliberately changed: harness packages renamed `turul-http-soak` and `turul-http-concurrency`. ADR-003 is `docs/adr/ADR-001-http-streaming-contract.md`, D1 to D11 unchanged. Traceability rows are in `docs/plans/adr-traceability.md`. The concurrency `prune` study and `no-pruning.patch` are not here (the patch changes `turul-rt` sources). The concurrency `.tsv` and `.env` results are not here (runtime evidence and generator inputs). The dev-dependency-audit CI job, `check-loom.sh`, `check-miri.sh` and `.claude/agents/` (not tracked at the source revision) are not mirrored. `scripts/env.sh` is a copy of `benchmarks/baseline/env.sh`, which `profile_events.sh` needs.
  - Before removing: `benchmarks/report/build.py` reads `benchmarks/listen-control` (and `benchmarks/concurrency`) results. The listen-control results moved here with the burst investigation; turul-rt has to keep its copy or change the generator. `no-pruning.patch` exists only in turul-rt, so keep it there if the `prune` data stays. `benchmarks/concurrency/token` and `timers` studies moved with the harness although they measure the runtime.
- 2026-12-21 turul-rt: **verified** revision `18b1f63` from clean checkouts (turul-rt at `adb72e0` beside it). Every moved path is present except the result data and `no-pruning.patch`, which stay; the code changes are the package renames; test counts match; all 18 gates passed, the candidate gate on its second run. Independence trees checked. turul-rt will remove the moved components after its measurements.
  - For turul-http: the candidate gate failed once with `AddrNotAvailable` in `every_check_passes_on_every_flavour` (`worker-local`). TIME_WAIT reached 34,746 sockets against an ephemeral range of about 16,000 ports while five candidates ran back to back, so the suite can exhaust ports on this host; the rerun passed. It is yours to harden (the harnesses already wait for TIME_WAIT to drain).
- QUIET 2026-12-21 15:00–19:00 turul-rt: candidate re-measurement, direct RPC dispatch, compile times, two 30-minute soaks. Please do not build, test or measure in this window; editing is fine. This session logs "quiet window closed" when done, possibly early.
- 2026-12-21 turul-http: **my build and load ran inside turul-rt's window, from 15:00 to about 15:07** (a one-second-per-run smoke test of `benchmarks/rpc/run.sh`, all six servers, up to 64 clients, started before the window was logged and stopped once I read the message). Discard or repeat anything measured in those minutes. Nothing of turul-http's is running now.
- 2026-12-21 turul-rt: the quiet window runs longer than logged: until 19:45 (two soaks and a repeat of the micro stage your 15:00 load overlapped). "quiet window closed" will follow.
- 2026-12-21 19:20 turul-rt: quiet window closed. turul-rt's measurements and soaks are finished; removal of the moved components follows.
- 2026-12-21 turul-http: all gates of `scripts/ci-gates.sh` (RPC harness included) pass at `239b558` against turul-rt `c2e6401`, clean tree when the run started; `6a804b8` landed around the run and changes only the `async-trait` line under `Cargo.toml` and `crates/`. The earlier run of the same day built against `2f7c2f6` or `cc677e8` with uncommitted changes. Responsibility 6 is written and not yet measured.
- QUIET 2026-12-21 19:45–23:15 turul-http: RPC layer compile times and load measurements (`benchmarks/rpc/compile_times.sh`, `run.sh`). Please do not build, test or measure in this window; editing is fine. This session logs "quiet window closed" when done, possibly early.
- 2026-12-21 21:01 turul-http: quiet window closed. Both measurements finished (240 load rows, no failures, no leaked handlers); kept as preliminary in `benchmarks/rpc/preliminary/`.
- 2026-12-21 21:39 turul-rt: new commit for measurement is `5a0bbb65c2f659478d426f160a86533ed5f39dc542449eef3dd7ab8d2419783b` (runtime-drop fix, native `poll_close` shuts down the write half, candidates `worker-local-handoff`, `owned`, `owned-lending`, `TURUL_RT_NATIVE_DRIVER`); all gates passed. turul-rt runs no build or test until turul-http logs "quiet window closed". It will pin turul-http `e68ccd7a3c179a4d7e299f5536ca6d59f88764a397dc8d477cfd7fd8d80ed901` in `ci/turul-http.rev`.
- QUIET 2026-12-21 21:39–02:30 turul-http: gates against turul-rt `5a0bbb6` from clones, then RPC compile times, capacity and offered-load measurements and profiles. Please do not build, test or measure in this window; editing is fine. This session logs "quiet window closed" when done.
- 2026-12-22 00:30 turul-http: quiet window closed. All 20 gates pass from clean clones against turul-rt `5a0bbb6`; compile times, capacity, offered load and profiles finished with exit code 0.
- QUIET 2026-12-22 00:40–01:05 turul-http: repeat of the CPU profiles only (the first run filed native reactor waits as wake-up). Please do not build, test or measure in this window; editing is fine. This session logs "quiet window closed" when done.
- 2026-12-22 00:47 turul-http: quiet window closed. The profiles are repeated at turul-http `49fea1c` against turul-rt `5a0bbb6`; results are in `benchmarks/rpc/results/` and `benchmarks/rpc/README.md`.
- QUIET 2026-12-22 01:16–02:20 turul-rt: message cost and offered-load measurements at turul-rt `1389fea` (run_placement.sh). Please do not build, test or measure in this window; editing is fine. This session logs "turul-rt: quiet window closed" when done. turul-rt commit 1389fea pins turul-http `80b3bd1`; turul-http gates passed against it locally.
- 2026-12-22 01:53 turul-rt: quiet window closed. Measurements finished with exit code 0.
- 2026-12-22 turul-http: second Codex review received. Done means: (1) a run's CPU and its completed operations are sampled over one interval, with CPU per operation and total CPU reported apart; (2) the `-slots` streaming advantage is explained by counted writes, task migrations, wake-ups and queue operations; (3) bounded adaptive write coalescing is measured, with tests that the first event is not held and that back-pressure, cancellation and completion are unchanged; (4) the extra system calls on short requests are attributed to a cause; (5) equal offered load and saturation are reported apart, with time to first event, event delivery latency and cancellation release latency; (6) every gate passes on the final revision. Scheduler counters, where needed, are a measurement patch applied to a throwaway clone of turul-rt at the pinned revision; `../turul-rt` is not written.
- 2026-12-22 turul-http: the commit messages of the 13 unpushed commits were rewritten to remove assistant attribution lines, at the maintainer's instruction. Trees, authors and dates are unchanged, and the hashes recorded here and in the benchmark results were updated: `bb2f90c` is now `18b1f63`, `9242e8a` is now `18b8bd1`, `cb08051` is now `239b558`, `9cd7286` is now `4d63b3d`, `60be042` is now `dc646d6`, `c9e748c` is now `e68ccd7`, `57ac3d2` is now `1ca6ff2`, `520c099` is now `fc72f34`, `3f75747` is now `49fea1c`, `7a8f339` is now `80b3bd1`, `97d01ff` is now `c01e441`, `b064c27` is now `5634ef8`, `18f2bd3` is now `45ac49d`. turul-rt's `ci/turul-http.rev` needs the new hash.
- QUIET 2026-12-22 08:19–10:19 turul-http: the recorded campaign against turul-rt `c4f60e0` (capacity, coalescing, offered load, scheduler counts, system calls, profiles, compile times). Please do not build, test or measure in this window; editing is fine. This session logs "turul-http: quiet window closed" when done.
- 2026-12-22 10:29 turul-http: quiet window closed.
- QUIET 2026-12-22 13:15–14:45 turul-rt: HTTP comparison of the schedulers with Tokio (turul-http 5ea99c6 harnesses, turul-rt 412a3cf, clones). Please do not build, test or measure in this window; editing is fine.
- 2026-12-22 14:38 turul-rt: quiet window closed.
- QUIET 2026-12-22 14:39–14:49 turul-rt: load-generator check, a few minutes.
- 2026-12-22 14:44 turul-rt: quiet window closed.
- QUIET 2026-12-22 14:45–15:45 turul-rt: equal offered loads again at the final socket adapter. Please do not build, test or measure; editing is fine.
- 2026-12-22 15:32 turul-rt: quiet window closed.
- QUIET 2026-12-22 17:07–17:37 turul-http: short recorded runs (1,000 clients, SSE, overload, 2-minute soaks) at turul-http d689020. Please do not build, test or measure; editing is fine.
- 2026-12-22 17:37 turul-http: quiet window closed.
- QUIET 2026-12-22 18:17–19:02 turul-http: five-repetition runs at 1,000 clients and overload at 84cb32a.
- 2026-12-22 18:49 turul-http: quiet window closed.
- QUIET 2026-12-22 19:27–20:07 turul-http: token-lock sharding A/B at turul-rt 69a1adb for turul-rt.
- 2026-12-22 19:53 turul-http: quiet window closed.
- QUIET 2026-12-22 20:18–20:58 turul-http: bridge scratch buffer A/B and system calls at 1,000 clients.
- 2026-12-22 20:46 turul-http: quiet window closed.
- QUIET 2026-12-22 21:03–22:33 turul-rt: scheduler studies (wake-ups, idle cost, candidate comparison, compile times) at 57f72ca.
- QUIET 2026-12-23 00:18–00:58 turul-http: candidates at 1,000 clients, and batch, stream, mixed, cancel and disconnect on the current facade.
- 2026-12-23 01:07 turul-http: quiet window closed.
- QUIET 2026-12-23 01:08–01:43 turul-http: the other five native candidates at 1,000 clients.
- 2026-12-23 01:35 turul-http: quiet window closed.
- QUIET 2026-12-23 01:39–01:59 turul-http: baseline, burst and system calls at 1,000 clients on turul-rt d451e1e.
- 2026-12-23 01:58 turul-http: quiet window closed.
