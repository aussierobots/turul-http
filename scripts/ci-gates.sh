#!/usr/bin/env bash
# Local gate runner for turul-http; hosted CI runs the same script (.github/workflows/ci.yml).
# Usage: scripts/ci-gates.sh   (runs every gate; exits non-zero if any fails)
# SKIP is a pattern of gate names to leave out, for hosted CI, where some gates have workflows of their own so that each
# runs once and has a badge: GATE selects the ones that such a workflow runs.
set -uo pipefail
cd "$(dirname "$0")/.."
unset TURUL_BACKEND # a run is native unless this script says otherwise

# Hosted CI builds against the pinned turul-rt; here the sibling checkout is whatever it is, and this says which.
echo "turul-rt $(git -C ../turul-rt rev-parse HEAD), $(git -C ../turul-rt status --porcelain | wc -l | tr -d ' ') files not committed; pinned $(cat ci/turul-rt.rev)"

fail=0
run() {
  if [[ -n "${SKIP:-}" && "$1" =~ ^($SKIP)$ ]] || [[ -n "${GATE:-}" && ! "$1" =~ ^($GATE)$ ]]; then
    return
  fi
  echo "=== $1 ==="
  shift
  local began=$SECONDS
  if "$@"; then echo "  PASS ($((SECONDS - began)) s)"; else echo "  FAIL ($*)"; fail=1; fi
}

run "rustfmt (--check)" cargo fmt --all -- --check
run "build" cargo build --workspace
run "clippy (deny warnings)" cargo clippy --workspace --all-targets -- -D warnings
run "test" cargo test --workspace
# The minimum supported Rust version is declared once, in the workspace manifest.
msrv=$(sed -n 's/^rust-version = "\(.*\)"/\1/p' Cargo.toml)
run "build, turul-http's tests with its own features" cargo test -p turul-http --features hyper,conformance --no-run
run "clippy, turul-http with TLS" cargo clippy -p turul-http --features hyper,tls --all-targets -- -D warnings
run "test, TLS" cargo test -p turul-http --features hyper,tls --test tls
run "test, soak harness checks on the tokio backend" env TURUL_BACKEND=tokio cargo test -p turul-http-soak --features turul-rt/tokio
run "test, concurrency harness checks on the tokio backend" env TURUL_BACKEND=tokio cargo test -p turul-http-concurrency --features turul-rt/tokio
run "test, RPC harness checks on the tokio backend" env TURUL_BACKEND=tokio cargo test -p turul-http-rpc --features turul-rt/tokio
run "test, RPC harness with Tokio's block_in_place" cargo test -p turul-http-rpc --features tokio-block-in-place --test block_in_place
run "clippy, RPC harness with Tokio's block_in_place" cargo clippy -p turul-http-rpc --features tokio-block-in-place --all-targets -- -D warnings
run "test, SSE on the tokio backend" env TURUL_BACKEND=tokio cargo test -p turul-sse --features stream
run "test, the preludes with no feature" cargo test -p turul-http --test prelude
run "test, every native scheduler candidate" ./scripts/check-candidates.sh
run "test, what a benchmark row must agree on" env PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s benchmarks/rpc -p 'test_*.py'
run "clippy, plain hyper control" cargo clippy --manifest-path benchmarks/hyper-control/Cargo.toml --all-targets -- -D warnings
run "clippy, HTTP cost benchmark" cargo clippy --manifest-path benchmarks/http-cost/Cargo.toml --all-targets --all-features -- -D warnings
run "clippy, independent listen control" cargo clippy --manifest-path benchmarks/listen-control/Cargo.toml --all-targets -- -D warnings
run "minimum supported Rust version ($msrv)" cargo "+$msrv" check --workspace --locked
run "wasm32-unknown-unknown" cargo check -p turul-sse -p turul-http --target wasm32-unknown-unknown
run "wasm32-wasip2" cargo check -p turul-sse -p turul-http --target wasm32-wasip2
run "clippy, the wasi:http adapter" cargo clippy -p turul-http -p example-wasi-http-server --lib --example wasi_probe --features turul-http/wasi --target wasm32-wasip2 -- -D warnings
run "clippy, the fetch adapter" cargo clippy -p turul-http --features fetch --lib --test fetch --target wasm32-unknown-unknown -- -D warnings
run "test, the host adapters under wasmtime and in a browser" ./scripts/check-wasm.sh
# Two versions of wstd would be two event loops.
one_wstd() { [[ $(grep -c '^name = "wstd"$' Cargo.lock) == 1 ]]; }
run "one wstd" one_wstd
run "cargo-deny" cargo deny check
run "guide snippets" ./scripts/check-snippets.sh
run "examples" ./scripts/run-examples.sh
run "packaging" ./scripts/check-package.sh
run "loom models" ./scripts/check-loom.sh
run "safe Rust policy" ./scripts/check-lints.sh
run "crate independence check self-test (a failing cargo)" ./scripts/check-independence.sh --self-test
run "crate independence" ./scripts/check-independence.sh
run "tokio check self-test (both paths)" ./scripts/check-tokio.sh --self-test
run "tokio guarantees" ./scripts/check-tokio.sh

exit "$fail"
