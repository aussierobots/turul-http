# Changelog

All notable changes to the `turul-http` workspace are documented here.
This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Format inspired by [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `turul-http`, `turul-sse`, their five examples, the soak, concurrency and listen-control harnesses, the HTTP contract (ADR-001) and the connection-burst investigation, moved from turul-rt at `adb72e0` with no library behaviour changed. The harness packages are renamed `turul-http-soak` and `turul-http-concurrency`. The concurrency `prune` study, which patches runtime sources, and the recorded concurrency results stay with turul-rt.
- `benchmarks/rpc` (`turul-http-rpc`): `turul-rpc` 0.2.5 served over HTTP and SSE on the tokio backend and every native candidate, or dispatched with no transport by the same load. Every operation has its own request ids, every reply and event is checked, a run fails on an error, unknown server state or a handler not released, and loads can be closed or offered at a fixed rate. `profile.sh` attributes a server's CPU to kinds of work. `benchmarks/rpc/README.md` records compile times, closed and offered load and a CPU profile against turul-rt `5a0bbb6`, with the data in `results/`; `preliminary/` holds a run from before those checks.
- `scripts/check-independence.sh` and `scripts/check-tokio.sh` fail when a `cargo` command they rely on fails; both passed before. Each has a self-test.
- Hosted CI checks turul-rt out beside this repository at the revision in `ci/turul-rt.rev`; `scripts/check-pinned.sh` does the same locally from clones.
