#!/usr/bin/env bash
# Measures JSON-RPC over HTTP and server-sent events against the tokio backend and every native candidate, with the server
# and the load in separate processes, and the same load dispatched with no transport. Stops at the first run that does
# not verify. Needs a quiet machine and macOS `time -l`. The order of the servers rotates each run.
#
# Usage: run.sh [capacity | offered]
#   capacity (default)  every workload as fast as its clients can go (disconnect and cancel at a fixed rate), over HTTP
#                       and, where there is no client to leave, dispatched directly. The tokio build drives every server,
#                       so the load costs each the same. Writes rpc.tsv and rpc.env here.
#   offered             operations arriving at fixed rates, the same for every server, latency counted from each arrival.
#                       The native build, whose timers are fine enough to keep a schedule, drives every server. Writes
#                       offered.tsv and offered.env here.
#
# Environment: RUNS (5), DURATION (10, seconds of each load; the first is not measured), ACTIVE (64), SERVERS (default
# `tokio reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff`), OUT (the TSV); WORKLOADS and TRANSPORTS
# (`http direct`) for capacity; LOADS (workload:rate pairs, operations a second) for offered.
#
# Over HTTP, cpu_s and max_rss_kib are the server's. Dispatched directly, they are the one process's, load and all.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/../.."
study="${1:-capacity}"
case "$study" in
  capacity) out="${OUT:-$here/rpc.tsv}" ;;
  offered) out="${OUT:-$here/offered.tsv}" ;;
  *) echo "usage: run.sh [capacity | offered]" >&2; exit 2 ;;
esac
runs="${RUNS:-5}" duration="${DURATION:-10}" active="${ACTIVE:-64}"
# About a half and three quarters of what the slowest server does when its clients go as fast as they can.
loads="${LOADS:-concurrent:75000 concurrent:115000 stream:11000 stream:16000 mixed:65000 mixed:97000}"
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --release --quiet -p turul-http-rpc
cp "$target/release/turul-http-rpc" "$scratch/tokio"
cargo build --release --quiet -p turul-http-rpc --no-default-features --features native
cp "$target/release/turul-http-rpc" "$scratch/native"
scripts/env.sh > "${out%.tsv}.env"

cpu_seconds() { ps -o time= -p "$1" | awk -F'[:.]' '{ if (NF == 3) print $1 * 60 + $2 + $3 / 100; else print $1 * 3600 + $2 * 60 + $3 + $4 / 100 }'; }
max_rss_kib() { awk '/maximum resident set size/ { print int($1 / 1024) }' "$1"; }
refused() { printf 'did not verify: %s\n' "$*" >&2; exit 1; }

one() { # server transport workload run [rate]
  local server=$1 transport=$2 workload=$3 run=$4 rate=${5:-} dir="$scratch/run" binary=native
  local timer pid address before after row cpu
  if [ "$server" = tokio ]; then binary=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else export TURUL_RT_NATIVE_CANDIDATE=$server; fi
  rm -rf "$dir"; mkdir "$dir"
  if [ "$transport" = direct ]; then
    row=$(/usr/bin/time -l -o "$dir/time" "$scratch/$binary" direct "$workload" "$duration" "$active") ||
      refused "server=$server run=$run $row"
    cpu=$(awk '/ real .* user .* sys$/ { printf "%.2f", $3 + $5 }' "$dir/time")
  else
    # A run does not inherit the previous run's ports.
    for _ in $(seq 90); do [ "$(netstat -an -p tcp | grep -c TIME_WAIT)" -lt 500 ] && break; sleep 1; done
    mkfifo "$dir/stop"
    # The server ends when its input has a line or ends, so it reads a pipe this shell holds open.
    /usr/bin/time -l -o "$dir/time" "$scratch/$binary" serve 4 < "$dir/stop" > "$dir/serve" &
    timer=$!
    exec 3> "$dir/stop"
    for _ in $(seq 100); do grep -q '^listening' "$dir/serve" 2>/dev/null && break; sleep 0.1; done
    address=$(sed -n 's/^listening //p' "$dir/serve")
    pid=$(pgrep -P "$timer" | head -1)
    before=$(cpu_seconds "$pid")
    if [ -z "$rate" ]; then
      row=$("$scratch/tokio" load "$address" "$workload" "$duration" "$active") || refused "server=$server run=$run $row"
    else
      row=$(env -u TURUL_RT_NATIVE_CANDIDATE "$scratch/native" load "$address" "$workload" "$duration" "$active" 8 "$rate") ||
        refused "server=$server run=$run $row"
    fi
    # The load ends by waiting a second for handlers to stop, so the CPU interval is DURATION plus that idle second.
    after=$(cpu_seconds "$pid")
    exec 3>&-
    wait "$timer"
    cpu=$(awk -v a="$before" -v b="$after" 'BEGIN { printf "%.2f", b - a }')
  fi
  printf 'server=%s\trun=%s\t%s\tcpu_s=%s\tmax_rss_kib=%s\n' "$server" "$run" "$row" "$cpu" "$(max_rss_kib "$dir/time")" >> "$out"
}

# `owned` and `owned-lending` keep a task on the worker that spawned it, so this server, which places no connection,
# would run every one on one worker and measure that: they are left out.
set -- ${SERVERS:-tokio reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff}
: > "$out"
for run in $(seq "$runs"); do
  if [ "$study" = offered ]; then
    for load in $loads; do
      for server in "$@"; do one "$server" http "${load%:*}" "$run" "${load#*:}"; done
    done
  else
    for workload in ${WORKLOADS:-unary concurrent notify batch stream disconnect cancel mixed}; do
      for server in "$@"; do
        for transport in ${TRANSPORTS:-http direct}; do
          # Disconnect and cancel are the client leaving, which a dispatch with no transport has no way to do.
          case "$transport:$workload" in direct:disconnect | direct:cancel) continue ;; esac
          one "$server" "$transport" "$workload" "$run"
        done
      done
    done
  fi
  first=$1; shift; set -- "$@" "$first"
done
