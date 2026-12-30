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
# Environment: RUNS (5), DURATION (10, seconds of each load; the first is not measured), ACTIVE (64), SERVER_WORKERS (4),
# LOAD_WORKERS (8), SERVERS (default
# `tokio reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff worker-local-watched worker-local-selective`; a name ending in
# `+coalesce` is that server joining a stream's frames into writes of up to COALESCE bytes, 16384), OUT (the TSV);
# WORKLOADS and TRANSPORTS (`http direct`) for capacity; LOADS (workload:rate pairs, operations a second) for offered.
#
# KEEP_GOING=1 records an HTTP run that did not verify, with its failures, instead of stopping at it.
#
# A server name ending in `@NAME` serves with another build, the binaries in $VARIANTS/NAME (`tokio` and `native`), so
# that two versions of the code are compared in one interleaved study; the load stays this tree's. A study cannot say
# from which sources they came: record that beside the rows.
#
# A server name ending in `+notimeouts` serves with no request, header read or write timeout.
#
# A server name ending in `+reactor-home` serves with that native driver, chosen at run time.
#
# TIME_WAIT_LIMIT (500) is how many sockets may still be closing when a run starts. A run of 1,000 clients leaves that
# many behind, so a study of many short runs raises it rather than wait; 8000 is half the range of local ports.
#
# CONNECT_MS opens the clients' connections over that long before the load starts; by default they all connect at once.
# METER=1 has the server count its socket calls (writes, reads, task moves) for a diagnostic run: it costs atomic
# operations the plain control does not make, so a comparison of performance leaves it off.
#
# COUNTERS=1 builds the native server with its scheduler's counters, which the server prints as it stops and `one` adds to
# the row as totals over the server's life; the counters cost a little, so a study that uses them does not report CPU.
#
# window_cpu_s and cpu_us_per_op are the serving process's CPU over the measured window, and the operations are those it
# finished in that window. total_cpu_s and max_rss_kib are that process's over its whole life, start and idle time
# included. Over HTTP the serving process is the server; dispatched directly it is the one process, load and all.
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
server_workers="${SERVER_WORKERS:-4}" load_workers="${LOAD_WORKERS:-8}"
export TURUL_RPC_CONNECT_MS="${CONNECT_MS:-0}"
if [ -n "${METER:-}" ]; then export TURUL_RPC_METER_SOCKETS=1; else unset TURUL_RPC_METER_SOCKETS; fi
# About a half and three quarters of what the slowest server does when its clients go as fast as they can.
loads="${LOADS:-concurrent:75000 concurrent:115000 stream:11000 stream:16000 mixed:65000 mixed:97000}"
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --release --quiet -p turul-http-rpc --features turul-rt/tokio,turul-rt/experimental-reference-scheduler
cp "$target/release/turul-http-rpc" "$scratch/tokio"
cargo build --release --quiet -p turul-http-rpc --features turul-rt/experimental-reference-scheduler ${COUNTERS:+--features counters}
cp "$target/release/turul-http-rpc" "$scratch/native"
# `hyper` is the control: plain tokio and hyper, for the request and response workloads.
case " ${SERVERS:-} " in
  *" hyper "*|*" hyper+"*|*" hyper-"*)
    cargo build --release --quiet --manifest-path benchmarks/hyper-control/Cargo.toml
    control=$(cargo metadata --no-deps --format-version 1 --manifest-path benchmarks/hyper-control/Cargo.toml |
      python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
    cp "$control/release/hyper-control" "$scratch/hyper"
    ;;
esac
scripts/env.sh > "${out%.tsv}.env"

max_rss_kib() { awk '/maximum resident set size/ { print int($1 / 1024) }' "$1"; }
# Instructions and cycles over the process's whole life, where the system counts them.
counted() { awk -v what="$2" '$0 ~ what { print $1 }' "$1"; }
# Voluntary and involuntary, over the process's whole life.
switches() { awk '/voluntary context switches/ && !/involuntary/ { v = $1 } /involuntary context switches/ { i = $1 } END { print v "/" i }' "$1"; }
refused() { printf 'did not verify: %s\n' "$*" >&2; exit 1; }
# With KEEP_GOING=1 a run that did not verify keeps its row, which counts its failures, and the study goes on.
unverified() { if [ -n "${KEEP_GOING:-}" ]; then printf 'did not verify: %s\n' "$*" >&2; else refused "$@"; fi; }

one() { # server transport workload run [rate]
  local server=$1 transport=$2 workload=$3 run=$4 rate=${5:-} dir="$scratch/run" binary=native
  local label=$1 timer address row cpu stopped= serve=("$server_workers")
  unset TURUL_RPC_NO_TIMEOUTS TURUL_RT_NATIVE_DRIVER CONTROL_NATIVE
  case "$server" in *+reactor-home) server=${server%+reactor-home}; export TURUL_RT_NATIVE_DRIVER=reactor-home ;; esac
  case "$server" in *+notimeouts) server=${server%+notimeouts}; export TURUL_RPC_NO_TIMEOUTS=1 ;; esac
  case "$server" in *+coalesce) server=${server%+coalesce}; serve=("$server_workers" "${COALESCE:-16384}") ;; esac
  local builds=$scratch
  case "$server" in *@*) builds=${VARIANTS:?a directory of other builds}/${server#*@}; server=${server%@*} ;; esac
  if [ "$server" = hyper ]; then binary=hyper; elif [ "$server" = hyper-native ]; then binary=hyper; export CONTROL_NATIVE=1 TURUL_RT_NATIVE_CANDIDATE=${CONTROL_CANDIDATE:-worker-local-handoff}; elif [ "$server" = tokio ]; then binary=tokio; export TURUL_BACKEND=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else export TURUL_BACKEND=native TURUL_RT_NATIVE_CANDIDATE=$server; fi
  rm -rf "$dir"; mkdir "$dir"
  if [ "$transport" = direct ]; then
    row=$(/usr/bin/time -l -o "$dir/time" "$builds/$binary" direct "$workload" "$duration" "$active") ||
      refused "server=$label run=$run $row"
    cpu=$(awk '/ real .* user .* sys$/ { printf "%.2f", $3 + $5 }' "$dir/time")
  else
    # A run does not inherit the previous run's ports.
    for _ in $(seq 90); do [ "$(netstat -an -p tcp | grep -c TIME_WAIT)" -lt "${TIME_WAIT_LIMIT:-500}" ] && break; sleep 1; done
    mkfifo "$dir/stop"
    # The server ends when its input has a line or ends, so it reads a pipe this shell holds open.
    /usr/bin/time -l -o "$dir/time" "$builds/$binary" serve "${serve[@]}" < "$dir/stop" > "$dir/serve" &
    timer=$!
    exec 3> "$dir/stop"
    for _ in $(seq 100); do grep -q '^listening' "$dir/serve" 2>/dev/null && break; sleep 0.1; done
    address=$(sed -n 's/^listening //p' "$dir/serve")
    if [ -z "$rate" ]; then
      row=$(TURUL_BACKEND=tokio "$scratch/tokio" load "$address" "$workload" "$duration" "$active" "$load_workers") || unverified "server=$label run=$run $row"
    else
      row=$(env -u TURUL_RT_NATIVE_DRIVER TURUL_RT_NATIVE_CANDIDATE=reference TURUL_BACKEND=native "$scratch/native" load "$address" "$workload" "$duration" "$active" "$load_workers" "$rate") ||
        unverified "server=$label run=$run $row"
    fi
    exec 3>&-
    wait "$timer"
    cpu=$(awk '/ real .* user .* sys$/ { printf "%.2f", $3 + $5 }' "$dir/time")
    [ "$binary" = hyper ] || stopped=$(tail -1 "$dir/serve")
  fi
  printf 'server=%s\trun=%s\t%s\ttotal_cpu_s=%s\tinstructions=%s\tcycles=%s\tmax_rss_kib=%s\tswitches=%s\tserver_workers=%s\tload_workers=%s\t%s\n' "$label" "$run" "$row" "$cpu" "$(counted "$dir/time" 'instructions retired')" "$(counted "$dir/time" 'cycles elapsed')" "$(max_rss_kib "$dir/time")" "$(switches "$dir/time")" "$server_workers" "$load_workers" "${stopped:-}" >> "$out"
}

# `owned` and `owned-lending` keep a task on the worker that spawned it, so this server, which places no connection,
# would run every one on one worker and measure that: they are left out.
set -- ${SERVERS:-tokio reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff worker-local-watched worker-local-selective}
: > "$out"
for run in $(seq "$runs"); do
  if [ "$study" = offered ]; then
    for load in $loads; do
      for server in "$@"; do one "$server" http "${load%:*}" "$run" "${load#*:}"; done
    done
  else
    for workload in ${WORKLOADS:-unary concurrent notify batch stream ticks disconnect cancel mixed}; do
      for server in "$@"; do
        for transport in ${TRANSPORTS:-http direct}; do
          # A dispatch with no transport has no client to leave, no frames to time and no writes to join.
          case "$transport:$workload:$server" in direct:disconnect:* | direct:cancel:* | direct:ticks:* | direct:*+coalesce | direct:*:hyper) continue ;; esac
          one "$server" "$transport" "$workload" "$run"
        done
      done
    done
  fi
  first=$1; shift; set -- "$@" "$first"
done
