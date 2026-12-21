# CLAUDE.md

1. Don’t assume. Don’t hide confusion. Surface tradeoffs.
2. Minimum code that solves the problem. Nothing speculative.
3. Touch only what you must. Clean up only your own mess.
4. Define success criteria. Loop until verified.

## Project overview

turul-http holds the HTTP and SSE transport for [turul-a2a](https://github.com/aussierobots/turul-a2a) and [turul-mcp-framework](https://github.com/aussierobots/turul-mcp-framework): `crates/turul-http` and `crates/turul-sse`. It runs on the runtime crates of turul-rt, a sibling checkout at `../turul-rt`. Protocol flows, headers and task lifecycles belong to the frameworks. Licensed under MIT OR Apache-2.0.

The governing design is [ADR-001](docs/adr/ADR-001-http-streaming-contract.md). Read it before changing structure. The repository is development and research: the ADR is Proposed, versions are 0.0.1 and nothing is published.

## Hard rules

- HTTP is backend-independent: `turul-http` has no default backend feature, and without one names neither tokio nor a backend crate.
- SSE is runtime-independent: without `stream`, `turul-sse` names neither `turul-rt` nor tokio.
- No tokio type in any public API here. tokio's runtime features are enabled by `turul-rt-tokio` alone.
- No source of `turul-http` or `turul-sse` names A2A or MCP.
- Both crates keep compiling for `wasm32-unknown-unknown` and `wasm32-wasip2`.
- Never change `../turul-rt` from a session working here.
- Outside backend adapters, never call `std::time::Instant::now`, `SystemTime::now`, `chrono::Utc::now`, `tokio::spawn` or `std::thread::spawn` (enforced by `clippy.toml`).
- All first-party crates use safe Rust: `unsafe_code = "forbid"` in `[workspace.lints.rust]`, every member has `[lints] workspace = true` and no lints of its own, and every crate root under `crates/` keeps `#![forbid(unsafe_code)]` (`scripts/check-lints.sh`). An exception needs its own ADR.
- User-implemented traits use `MaybeSend`/`MaybeSync`.
- HTTP/1.1 only: hyper's `http2` feature and `hyper-util` enable tokio features beyond `sync`.
- Reuse maintained crates for HTTP parsing, TLS and cryptography. Never write an HTTP parser, TLS or cryptography. SSE framing is ours.

## Workspace conventions

`resolver = "3"` with an explicit `members` list, crates under `crates/`, examples under `examples/`, shared metadata in `[workspace.package]`, every dependency declared once in `[workspace.dependencies]` with `default-features = false` and used as `{ workspace = true }`, one workspace version, `rust-version = "1.94"`, a committed `Cargo.lock`, gate scripts in `scripts/`.

- A dependency is gated by the condition it is needed under, and no wider. A backend is never on by default.
- Every library error type derives `Display` and `Error` with `thiserror`. `anyhow` is not used anywhere. A binary or harness returns a `thiserror` enum or `Result<(), Box<dyn std::error::Error>>`.

## Comments and names

- A comment says what the code is or does, or why a non-obvious choice holds. No ADR or milestone numbers, session references or provenance in code, manifests, scripts or tests: those belong in `docs/`, ADRs, `CHANGELOG.md` and commit messages.
- A name says what a thing is or does, not when or why it was made.

## ADRs

`docs/adr/ADR-nnn-short-title.md`, MADR structure, indexed in `docs/adr/README.md`. Accepted ADRs are not rewritten; a new ADR supersedes them. A contract change updates the ADR's revision log in the same change.

## Build and check

```bash
scripts/ci-gates.sh            # every gate: fmt, build, clippy, tests on both backends and every native candidate,
                               # MSRV, wasm32, cargo-deny, examples, safe Rust, independence, tokio rules
scripts/check-independence.sh  # HTTP backend-independent, SSE runtime-independent, from the resolved trees
scripts/check-tokio.sh         # tokio features only through turul-rt-tokio
scripts/audit-unsafe.sh        # unsafe code by package (docs/plans/unsafe-audit.tsv)
scripts/coverage.sh            # coverage per file (docs/plans/coverage.tsv); needs cargo-llvm-cov
```

## Verification

Verify claims against code and crate sources at locked versions. Say what was not verified rather than guessing. Use Australian English in docs.
