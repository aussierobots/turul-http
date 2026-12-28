#!/usr/bin/env bash
# Runs the loom models of turul-http's concurrent protocols: the server's connection count and shutdown wait, the
# failure path of a body channel, the client's pool, the places under a limit, a value made on demand, and a request body
# dropped while its connection looks. Loom replaces the synchronisation types, so this builds with
# `--cfg loom` into its own target directory and leaves the normal build cache alone.
# Usage: scripts/check-loom.sh
set -euo pipefail
cd "$(dirname "$0")/.."

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$PWD/target}/loom"
# Three pre-emptions finish in seconds and cover every interleaving that needs at most three context switches.
export LOOM_MAX_PREEMPTIONS="${LOOM_MAX_PREEMPTIONS:-3}"
RUSTFLAGS="--cfg loom ${RUSTFLAGS:-}" cargo test --release -p turul-http --lib model
