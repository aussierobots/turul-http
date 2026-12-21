#!/usr/bin/env bash
# Measures JSON-RPC over HTTP and server-sent events against the tokio backend and every native candidate, with the server
# and the load in separate processes. One client build (tokio) drives every server, so the load costs each the same. The
# order of the servers rotates each run. Writes rpc.tsv and rpc.env here. Needs a quiet machine and macOS `time -l`.
#
# Environment: RUNS (5), DURATION (10, seconds of each load; the first is not measured), WORKLOADS, ACTIVE (64),
# SERVERS (default `tokio reference borrowed worker-local borrowed-slots worker-local-slots`), OUT (rpc.tsv here).
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/../.."
out="${OUT:-$here/rpc.tsv}"
runs="${RUNS:-5}" duration="${DURATION:-10}" active="${ACTIVE:-64}"
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --release --quiet -p turul-http-rpc
cp "$target/release/turul-http-rpc" "$scratch/tokio"
cargo build --release --quiet -p turul-http-rpc --no-default-features --features native
cp "$target/release/turul-http-rpc" "$scratch/native"
scripts/env.sh > "${out%.tsv}.env"

cpu_seconds() { ps -o time= -p "$1" | awk -F'[:.]' '{ if (NF == 3) print $1 * 60 + $2 + $3 / 100; else print $1 * 3600 + $2 * 60 + $3 + $4 / 100 }'; }

one() { # server workload run
  local server=$1 workload=$2 run=$3 dir="$scratch/run" binary=native timer pid address before after row
  # A run does not inherit the previous run's ports.
  for _ in $(seq 90); do [ "$(netstat -an -p tcp | grep -c TIME_WAIT)" -lt 500 ] && break; sleep 1; done
  if [ "$server" = tokio ]; then binary=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else export TURUL_RT_NATIVE_CANDIDATE=$server; fi
  rm -rf "$dir"; mkdir "$dir"; mkfifo "$dir/stop"
  # The server ends when its input has a line or ends, so it reads a pipe this shell holds open.
  /usr/bin/time -l -o "$dir/time" "$scratch/$binary" serve 4 < "$dir/stop" > "$dir/serve" &
  timer=$!
  exec 3> "$dir/stop"
  for _ in $(seq 100); do grep -q '^listening' "$dir/serve" 2>/dev/null && break; sleep 0.1; done
  address=$(sed -n 's/^listening //p' "$dir/serve")
  pid=$(pgrep -P "$timer" | head -1)
  before=$(cpu_seconds "$pid")
  row=$("$scratch/tokio" load "$address" "$workload" "$duration" "$active")
  # The load ends by waiting a second for handlers to stop, so the CPU interval is DURATION plus that idle second.
  after=$(cpu_seconds "$pid")
  exec 3>&-
  wait "$timer"
  printf 'server=%s\trun=%s\t%s\tserver_cpu_s=%s\tserver_max_rss_kib=%s\n' "$server" "$run" "$row" \
    "$(awk -v a="$before" -v b="$after" 'BEGIN { printf "%.2f", b - a }')" \
    "$(awk '/maximum resident set size/ { print int($1 / 1024) }' "$dir/time")" >> "$out"
}

set -- ${SERVERS:-tokio reference borrowed worker-local borrowed-slots worker-local-slots}
: > "$out"
for run in $(seq "$runs"); do
  for workload in ${WORKLOADS:-unary concurrent notify batch stream disconnect cancel mixed}; do
    for server in "$@"; do one "$server" "$workload" "$run"; done
  done
  first=$1; shift; set -- "$@" "$first"
done
