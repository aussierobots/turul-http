#!/usr/bin/env bash
# Instructions, cycles and time a request for each variant, and the allocations of each, over the in-memory pipe.
#
#   benchmarks/http-cost/run.sh [NAME]     writes results/NAME.tsv, NAME-alloc.tsv and NAME.env (default: cost)
#
# REQUESTS (2000000) and RUNS (5) size the study. Instructions and cycles come from `/usr/bin/time -l`, so macOS only.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
name=${1:-cost}
requests=${REQUESTS:-2000000}
runs=${RUNS:-5}
variants="direct bridge bridge-timer bridge-box1 bridge-box2 turul turul-notimeouts turul-token turul-spawn"
target=${CARGO_TARGET_DIR:-$here/target}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

CARGO_TARGET_DIR=$target cargo build --release --quiet --manifest-path "$here/Cargo.toml"
cp "$target/release/http-cost" "$work/timed"
CARGO_TARGET_DIR=$target cargo build --release --quiet --manifest-path "$here/Cargo.toml" --features count
cp "$target/release/http-cost" "$work/counted"

mkdir -p "$here/results"
"$here/../../scripts/env.sh" > "$here/results/$name.env"
: > "$here/results/$name.tsv"
for run in $(seq "$runs"); do
  for variant in $variants; do
    row=$(/usr/bin/time -l -o "$work/time" "$work/timed" "$variant" "$requests")
    printf '%s\trun=%s\tinstructions=%s\tcycles=%s\n' "$row" "$run" \
      "$(awk '/instructions retired/ {print $1}' "$work/time")" "$(awk '/cycles elapsed/ {print $1}' "$work/time")" \
      >> "$here/results/$name.tsv"
  done
done
: > "$here/results/$name-alloc.tsv"
for variant in $variants; do
  "$work/counted" "$variant" 100000 >> "$here/results/$name-alloc.tsv"
done
