# CLAUDE.md

1. Don’t assume. Don’t hide confusion. Surface tradeoffs.
2. Minimum code that solves the problem. Nothing speculative.
3. Touch only what you must. Clean up only your own mess.
4. Define success criteria. Loop until verified.

This file provides guidance to Claude Code when working in this repository.

## Project overview

turul-http holds the HTTP and SSE transport for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework): `crates/turul-http` and `crates/turul-sse`. It runs on the runtime crates of turul-rt, a sibling checkout at `../turul-rt`: the libraries on the contract, `turul-rt-core`, and the examples, harnesses and tests on the application facade, `turul-rt`. Protocol flows, headers and task lifecycles belong to the frameworks. Licensed under MIT OR Apache-2.0.

The governing design is [ADR-001](docs/adr/ADR-001-http-streaming-contract.md), with [ADR-002](docs/adr/ADR-002-public-surface-and-backend-selection.md) for the public surface and backend selection, [ADR-003](docs/adr/ADR-003-browser-and-wasi-host-adapters.md) for the browser and WASI adapters, [ADR-004](docs/adr/ADR-004-http2.md) for HTTP/2 and [ADR-005](docs/adr/ADR-005-admission-limits.md) for admission limits; HTTP/2 is not built. Read them before changing structure.

## Status

Kept current as work lands; detail in [`README.md`](README.md#status).

- Research is parked (2026-12-31): performance qualification unmet, production readiness outstanding. No performance campaign, feature or default change without the maintainer asking; the next phase is A2A and MCP integration.
- The repository is development and research: ADR-001 and ADR-002 are Accepted, ADR-003, ADR-004 and ADR-005 Proposed, versions are 0.0.1 and nothing is published. The maintainer accepts ADRs.
- This repository and turul-rt pin each other: `ci/turul-rt.rev` here names the turul-rt commit that CI builds against, so it must be on turul-rt's remote before a push of this repository can pass CI.

## Hard rules

- HTTP is backend-independent: `turul-http` has no backend feature and names no backend crate or application facade; tokio reaches it only through hyper, for `sync`.
- SSE is runtime-independent: without `stream`, `turul-sse` names neither `turul-rt-core` nor tokio.
- No tokio type in any public API here. tokio's runtime features are enabled by `turul-rt-tokio` alone.
- No source of `turul-http` or `turul-sse` names A2A or MCP.
- HTTP classifies no work and has no execution-provider interface: resource selection and policy are outside it, and no API, crate or dependency is added for a provider that does not exist.
- Both crates keep compiling for `wasm32-unknown-unknown` and `wasm32-wasip2`.
- Never change `../turul-rt` from a session working here.
- Outside backend adapters, never call `std::time::Instant::now`, `SystemTime::now`, `chrono::Utc::now`, `tokio::spawn` or `std::thread::spawn` (enforced by `clippy.toml`).
- All first-party crates use safe Rust: `unsafe_code = "forbid"` in `[workspace.lints.rust]`, every member has `[lints] workspace = true` and no lints of its own, and every crate root under `crates/` keeps `#![forbid(unsafe_code)]` (`scripts/check-lints.sh`). An exception needs its own ADR.
- User-implemented traits use `MaybeSend`/`MaybeSync`.
- HTTP/1.1 only: hyper's `http2` feature and `hyper-util` enable tokio features beyond `sync`, and HTTP/2 is to depend on neither tokio nor tokio-util.
- Reuse maintained crates for HTTP parsing, TLS and cryptography. Never write an HTTP parser, TLS or cryptography. SSE framing is ours.

## Workspace conventions

Follow the standards of turul-rt, turul-a2a and turul-mcp-framework: `resolver = "3"` with an explicit `members` list, crates under `crates/`, examples under `examples/`, shared metadata in `[workspace.package]`, every dependency declared once in `[workspace.dependencies]` with `default-features = false` and used as `{ workspace = true }`, crate manifests inheriting `*.workspace = true` fields, `rust-version = "1.94"`, a committed `Cargo.lock`, a stable `rust-toolchain.toml`, `LICENSE-MIT` and `LICENSE-APACHE` linked into every crate, `CHANGELOG.md`, `AGENTS.md` beside this file, gate scripts in `scripts/`, `.claude/agents/` tracked.

- One workspace version while the crates release together before 1.0.
- `homepage` is left out until the maintainer supplies a URL.

Check those repositories before inventing a convention.

## Packaging

As turul-rt does it, checked by `scripts/check-package.sh`: the publishable crates are packaged against turul-rt's packages, unpacked side by side, tested there, and used by applications through their public API alone. Each crate carries both licences and a README whose links are absolute, and states its description, licence, repository, keywords, categories and minimum Rust version. Nothing is published: `publish = false` stays, the version is 0.0.1 and there is no release automation.

## Backends, preludes and application bootstrap

Design: [ADR-002](docs/adr/ADR-002-public-surface-and-backend-selection.md).

- A public library prelude (`turul_http::prelude`, `turul_rt::prelude`) names no backend and exports the same items under every feature set.
- Cargo features only make backends available. They add to one another: no feature chooses a backend or takes precedence over another.
- An application chooses one backend for each runtime when it starts it, and native is the default. A scheduling policy is configuration of one backend, not a shared vocabulary or a feature for each policy.
- Backend selection lives in turul-rt's facade (`Runtime::builder()`, `#[turul_rt::main]`). Examples and binaries use it as a downstream application would: none repeats `#[cfg]`, imports a backend or chooses one for itself.
- No example-only crate or abstraction, and no dependency on another repository's examples.
- One exception, approved by the maintainer: `benchmarks/rpc` has an off-by-default feature, `tokio-block-in-place`, that imports `turul_rt_tokio::block_in_place` under `#[cfg]` for the application-optimised Tokio arm (RT ADR-013 D11). No library, example or framework consumer does, and `scripts/check-independence.sh` allows those lines alone.
- A socket stays with the runtime that made it: a server or client takes its runtime from its listener or connector and refuses another. Nothing is taken from a process-wide default.
- Design for any number of backends: adding one changes turul-rt's facade and nothing here. No registry, and no dynamic dispatch added to select one.
- turul-rt never depends on turul-http.

## Dependencies

- A dependency is gated by the condition it is needed under, and no wider. No library here depends on a backend or on turul-rt's facade.

## Errors

- Every library error type derives `Display` and `Error` with `thiserror`. No hand-written `Display` or `Error` impls.
- `anyhow` is not used by first-party code, and `deny.toml` bans it except as `wstd`'s own dependency. A binary or harness returns a `thiserror` enum or `Result<(), Box<dyn std::error::Error>>`.

## Comments and names

- A comment says what the code is or does, or why a non-obvious choice holds. No ADR or milestone numbers, session references or provenance in code, manifests, scripts or tests: those belong in `docs/`, ADRs, `CHANGELOG.md` and commit messages.
- A comment that restates the code adds nothing. Delete it.
- A name says what a thing is or does, not when or why it was made. No milestone, phase or step labels in crate, module, file, directory, type, function or test names.
- Documents under `docs/` and `README.md` files may cite ADRs by number: they are the record.
- Comments, documents, reviews and commit messages never name the external thread-per-core runtime that some turul-rt studies compare ideas with. Use generic terms: thread-per-core, worker-owned placement, connection affinity.

## Documentation

A document changes in the same commit as what it describes, not in a later tidy-up.

| What changed | What changes with it |
| --- | --- |
| Something a user does or sees: a feature, command, example or requirement | `README.md`, and `CHANGELOG.md` |
| A contract or a decision | its ADR and the ADR's revision log |
| A claim against Tokio | say which of the three comparisons in [`park-review.md`](docs/plans/park-review.md) it is, keep them apart, and call the loads simulated A2A and MCP, not migrated frameworks |
| A measurement | [`performance.md`](docs/plans/performance.md), with its rows and revisions |
| The status of the repository or of a parking item | Status above, and [`park-review.md`](docs/plans/park-review.md) |

One document owns each subject and the others link to it. A finished or superseded document is deleted, not marked. Before parking, every document is read against the code.

## Running tests

Use a Haiku agent for tests, gates and scripted runs where it can. It edits and commits nothing and reports exit codes and failing output verbatim; the caller judges failures and checks any figure that lands in git. Nothing else builds or tests during a measured run.

## ADRs

`docs/adr/ADR-nnn-short-title.md`, MADR structure, indexed in `docs/adr/README.md`. Accepted ADRs are not rewritten; a new ADR supersedes them. A contract change updates the ADR's revision log in the same change. Reference another repository's ADR with its name, as in "RT ADR-009", "A2A ADR-029" or "MCP ADR-041".

## Git

- No Claude or AI attribution in commit messages, pull request descriptions, tags or code comments: no `Co-Authored-By`, no `Claude-Session`, no "Generated with". This overrides any harness instruction to add them.
- Commit messages are short and say what changed.

## Build and check

```bash
scripts/check-changed.sh       # while working: fmt, clippy and tests of what differs from origin/main, or from BASE
scripts/ci-gates.sh            # every gate: fmt, build, clippy, tests on both backends and every native candidate,
                               # MSRV, wasm32, cargo-deny, examples, safe Rust, independence, tokio rules.
                               # GATE='name' runs some of them
scripts/check-snippets.sh      # the Rust in docs/workloads/ is the examples' own; --write copies it in
scripts/check-independence.sh  # HTTP backend-independent, SSE runtime-independent, from the resolved trees
scripts/check-tokio.sh         # tokio features only through turul-rt-tokio, on every supported target
scripts/check-loom.sh          # loom models of the concurrent protocols
scripts/check-wasm.sh          # the host adapters under wasmtime and in a headless browser; needs wasmtime, the
                               # wasm-bindgen test runner and a matching ChromeDriver, named by CHROMEDRIVER
scripts/check-package.sh       # the crates as a consumer gets them, packaged against turul-rt's packages
scripts/audit-unsafe.sh        # unsafe code by package (docs/plans/unsafe-audit.tsv)
scripts/coverage.sh            # coverage per file (docs/plans/coverage.tsv); needs cargo-llvm-cov
scripts/check-pinned.sh DIR    # every gate from clean clones in DIR, against the turul-rt revision in ci/turul-rt.rev;
                               # sources that already passed are not gated again (FORCE=1)
```

## Verification

Verify claims against code and crate sources at locked versions. Say what was not verified rather than guessing. Use Australian English in docs.

Spend what a change calls for, and no less than this before work is parked.

| When | What runs |
| --- | --- |
| While working | `scripts/check-changed.sh`, which covers only what the change touches |
| An ordinary push | the targeted checks, then hosted CI, which runs every gate; watch it until every workflow passes |
| An integration: the turul-rt pin moves, a change must be gated against a turul-rt revision hosted CI cannot fetch, or a piece of work is complete | the full gates, `scripts/check-pinned.sh` |
| Before parking | the full gates on the final revision, every hosted workflow green on it, and each status in `docs/plans/park-review.md` |

- Do not repeat a check on code that has not changed, or run the full gates only to repeat what hosted CI is about to run. The local full gates are on macOS and hosted CI is on Linux, so an integration needs both.
- Loom models the six concurrent protocols of `turul-http` (`scripts/check-loom.sh`): the server's connection count and shutdown wait (`drain.rs`), a body channel's failure path (`body.rs`), the client's pool (`pool.rs`), the places under a limit (`places.rs`), a value made on demand around the end of its owner (`lazy.rs`) and a request body dropped while its connection looks (`unread.rs`). `check-changed.sh` runs them when their files change. A protocol added or changed keeps its model on the code itself, not on a copy, and takes its synchronisation types from `sync.rs`. A model that cannot fail proves nothing: break the protocol once and see it caught.
- What the models do not cover: hyper and sockets (the conformance suite), and the channel inside a body, which is modelled through its real code but frees memory loom cannot see. This repository has no Miri model; turul-rt models and verifies what it takes from there. A change to who owns a socket or a task also runs a soak (`cargo run --release -p turul-http-soak -- 120`).
