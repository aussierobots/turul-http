#!/usr/bin/env bash
# Runs every example under examples/: a binary is run, a library with tests is tested. An example exits non-zero when
# its own assertions fail.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TURUL_BACKEND # a run is native unless this script says otherwise

for dir in examples/*/; do
  package="example-$(basename "$dir")"
  if [ -f "$dir/src/main.rs" ]; then
    echo "--- $package"
    cargo run --quiet -p "$package"
    echo "--- $package (tokio backend)"
    TURUL_BACKEND=tokio cargo run --quiet -p "$package" --features turul-rt/tokio
  else
    echo "--- $package (tests)"
    cargo test --quiet -p "$package"
  fi
done
