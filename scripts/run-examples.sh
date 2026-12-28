#!/usr/bin/env bash
# Runs every example under examples/: its tests, and then its program, which calls itself and exits. A library with no
# program is tested alone. A program still running after two minutes is stopped, and fails.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TURUL_BACKEND # a run is native unless this script says otherwise

# Runtime settings are given from outside, so the same example shows them.
unset TURUL_RT_NATIVE_PROFILE TURUL_RT_NATIVE_COMPUTE_WORKERS
echo "--- example-rpc-tools (mixed-compute profile, with compute workers)"
TURUL_RT_NATIVE_PROFILE=mixed-compute TURUL_RT_NATIVE_COMPUTE_WORKERS=2 cargo test --quiet -p example-rpc-tools
echo "--- example-rpc-stream (io-responsive profile)"
TURUL_RT_NATIVE_PROFILE=io-responsive cargo test --quiet -p example-rpc-stream

bounded() { perl -e 'alarm 120; exec @ARGV' "$@"; }

for dir in examples/*/; do
  package="example-$(basename "$dir")"
  echo "--- $package (tests)"
  cargo test --quiet -p "$package"
  echo "--- $package (tests, tokio backend)"
  TURUL_BACKEND=tokio cargo test --quiet -p "$package" --features turul-rt/tokio
  if [ -f "$dir/src/main.rs" ]; then
    cargo build --quiet -p "$package"
    echo "--- $package"
    bounded cargo run --quiet -p "$package"
    echo "--- $package (tokio backend)"
    cargo build --quiet -p "$package" --features turul-rt/tokio
    TURUL_BACKEND=tokio bounded cargo run --quiet -p "$package" --features turul-rt/tokio
  fi
done

