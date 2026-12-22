#!/usr/bin/env bash
# Where a server's CPU goes: for each workload, the share of its on-CPU samples in each kind of work (Instruments Time
# Profiler, grouped by profile.py, which also names each kind's commonest symbols), and for each operation its CPU (the
# load's own sample of the serving process), system calls and context switches (top), counted in a run of their own with
# no profiler attached. Needs Xcode and a quiet machine.
#
# Usage: profile.sh OUT_DIR
# Environment: SERVERS (`tokio reference worker-local`), WORKLOADS (`unary concurrent stream`), TRANSPORTS
# (`http direct`), ACTIVE (64). Writes profile-counts.tsv, profile-shares.tsv, profile-symbols.tsv and profile.env in
# OUT_DIR. A share's
# cpu_us_per_op is that share of the counted run's CPU for an operation.
#
# Over HTTP the process profiled and counted is the server. Dispatched directly it is the one process, load and all.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
mkdir -p "${1:?a directory for the results}"
out="$(cd "$1" && pwd)"
cd "$here/../.."
active="${ACTIVE:-64}"
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
# Line tables let the profiler name a function that was inlined into its caller; the optimisation is the same.
export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only CARGO_PROFILE_RELEASE_SPLIT_DEBUGINFO=packed
cargo build --release --quiet -p turul-http-rpc --features turul-rt/tokio
cp "$target/release/turul-http-rpc" "$scratch/tokio"
cp -RL "$target/release/turul-http-rpc.dSYM" "$scratch/tokio.dSYM"
cargo build --release --quiet -p turul-http-rpc
cp "$target/release/turul-http-rpc" "$scratch/native"
cp -RL "$target/release/turul-http-rpc.dSYM" "$scratch/native.dSYM"
scripts/env.sh > "$out/profile.env"
printf 'server\ttransport\tworkload\tper_s\tcpu_us_per_op\tsyscalls_per_op\tcontext_switches_per_op\n' > "$out/profile-counts.tsv"
printf 'server\ttransport\tworkload\tcategory\tshare\tcpu_us_per_op\n' > "$out/profile-shares.tsv"
printf 'server\ttransport\tworkload\tcategory\tshare\tsymbol\n' > "$out/profile-symbols.tsv"

now() { python3 -c 'import time; print(time.monotonic())'; }
# The requests a server has answered and the streams it has ended since it started.
served() { curl -s "http://$1/stats" | awk '{ print $7 }'; }
# Context switches and BSD system calls of a process since it started.
counters() {
  top -l 1 -stats pid,csw,sysbsd -pid "$1" | awk -v pid="$1" '$1 == pid { gsub(/[+-]/, ""); if ($2 !~ /^[0-9]+$/ || $3 !~ /^[0-9]+$/) exit 1; print $2, $3; found = 1 } END { exit !found }'
}

start() { # server transport workload: sets `pid`, the process to look at, and leaves the load running
  local server=$1 transport=$2 workload=$3 binary=native
  address=
  if [ "$server" = tokio ]; then binary=tokio; export TURUL_BACKEND=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else export TURUL_BACKEND=native TURUL_RT_NATIVE_CANDIDATE=$server; fi
  for _ in $(seq 90); do [ "$(netstat -an -p tcp | grep -c TIME_WAIT)" -lt 500 ] && break; sleep 1; done
  if [ "$transport" = direct ]; then
    "$scratch/$binary" direct "$workload" 16 "$active" > "$scratch/row" &
    loader=$!
    pid=$loader
    server_pid=
  else
    rm -f "$scratch/stop"; mkfifo "$scratch/stop"
    "$scratch/$binary" serve 4 < "$scratch/stop" > "$scratch/serve" &
    server_pid=$!
    exec 3> "$scratch/stop"
    for _ in $(seq 100); do grep -q '^listening' "$scratch/serve" 2>/dev/null && break; sleep 0.1; done
    address=$(sed -n 's/^listening //p' "$scratch/serve")
    TURUL_BACKEND=tokio "$scratch/tokio" load "$address" "$workload" 16 "$active" > "$scratch/row" &
    loader=$!
    pid=$server_pid
  fi
}

finish() { # waits for the load, which fails if the run does not verify, and stops the server
  wait "$loader" || { cat "$scratch/row" >&2; echo "did not verify" >&2; exit 1; }
  if [ -n "$server_pid" ]; then exec 3>&-; wait "$server_pid"; fi
}

for server in ${SERVERS:-tokio reference worker-local}; do
  for workload in ${WORKLOADS:-unary concurrent stream}; do
    for transport in ${TRANSPORTS:-http direct}; do
      start "$server" "$transport" "$workload"
      sleep 3
      first=$(counters "$pid"); t0=$(now); [ -z "$address" ] || done0=$(served "$address")
      sleep 6
      second=$(counters "$pid"); t1=$(now); [ -z "$address" ] || done1=$(served "$address")
      finish
      per_s=$(tr '\t' '\n' < "$scratch/row" | sed -n 's/^per_s=//p')
      cpu_us=$(tr '\t' '\n' < "$scratch/row" | sed -n 's/^cpu_us_per_op=//p')
      read -r csw0 sys0 <<< "$first"
      read -r csw1 sys1 <<< "$second"
      # The operations between the two counts: the server's own, or for a direct run, which cannot be asked, the rate.
      if [ -n "$address" ]; then ops=$((done1 - done0)); else ops=$(awk -v r="$per_s" -v s="$t0" -v e="$t1" 'BEGIN { printf "%d", r * (e - s) }'); fi
      awk -v OFS='\t' -v server="$server" -v transport="$transport" -v workload="$workload" -v r="$per_s" -v cpu="$cpu_us" \
        -v n="$ops" -v sys="$((sys1 - sys0))" -v csw="$((csw1 - csw0))" \
        'BEGIN { print server, transport, workload, r, cpu, sprintf("%.3f", sys / n), sprintf("%.3f", csw / n) }' \
        >> "$out/profile-counts.tsv"

      start "$server" "$transport" "$workload"
      sleep 3
      rm -rf "$scratch/trace.trace"
      xcrun xctrace record --template 'Time Profiler' --attach "$pid" --time-limit 6s --output "$scratch/trace.trace" > "$scratch/record.log" 2>&1 ||
        { cat "$scratch/record.log" >&2; exit 1; }
      finish
      xcrun xctrace export --input "$scratch/trace.trace" --xpath '/trace-toc/run[@number="1"]/data/table[@schema="time-profile"]' \
        --output "$scratch/export.xml" > "$scratch/record.log" 2>&1 || { cat "$scratch/record.log" >&2; exit 1; }
      python3 -I "$here/profile.py" "$scratch/export.xml" |
        awk -F'\t' -v OFS='\t' -v server="$server" -v transport="$transport" -v workload="$workload" -v cpu="$cpu_us" \
          '{ print server, transport, workload, $1, $2, sprintf("%.3f", $2 * cpu) }' >> "$out/profile-shares.tsv"
      python3 -I "$here/profile.py" "$scratch/export.xml" 6 |
        awk -F'\t' -v OFS='\t' -v server="$server" -v transport="$transport" -v workload="$workload" \
          '{ print server, transport, workload, $1, $2, $3 }' >> "$out/profile-symbols.tsv"
      rm -rf "$scratch/trace.trace" "$scratch/export.xml"
    done
  done
done
