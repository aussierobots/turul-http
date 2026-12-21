# Changelog

All notable changes to the `turul-http` workspace are documented here.
This project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).
Format inspired by [Keep a Changelog](https://keepachangelog.com/en/1.1.0/).

## [Unreleased]

### Added

- `turul-http`, `turul-sse`, their five examples, the soak, concurrency and listen-control harnesses, the HTTP contract (ADR-001) and the connection-burst investigation, moved from turul-rt at `adb72e0` with no library behaviour changed. The harness packages are renamed `turul-http-soak` and `turul-http-concurrency`. The concurrency `prune` study, which patches runtime sources, and the recorded concurrency results stay with turul-rt.
- `benchmarks/rpc` (`turul-http-rpc`): `turul-rpc` 0.2.5 served over HTTP and SSE on the tokio backend and every native candidate, with every answer checked against direct dispatch, a measurement script and a compile-time script. No measurements are recorded yet.
