#!/usr/bin/env bash
# The system calls a server makes for each socket write: a one-second Instruments System Trace of the server under closed
# load, tallied by syscalls.py. Needs Xcode and a quiet machine.
#
# Usage: syscalls.sh OUT_TSV
# Environment: SERVERS (`tokio reference worker-local worker-local-handoff`), WORKLOADS (`unary concurrent stream`),
# ACTIVE (64; `unary` uses 1). Writes server, workload, call, count and per_write.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
out="${1:?a TSV to write}"
cd "$here/../.."
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --release --quiet -p turul-http-rpc --features turul-rt/tokio
cp "$target/release/turul-http-rpc" "$scratch/tokio"
cargo build --release --quiet -p turul-http-rpc
cp "$target/release/turul-http-rpc" "$scratch/native"
scripts/env.sh > "${out%.tsv}.env"
printf 'server\tworkload\tcall\tcount\tper_write\n' > "$out"
for server in ${SERVERS:-tokio reference worker-local worker-local-handoff}; do
  for workload in ${WORKLOADS:-unary concurrent stream}; do
    binary=native active=${ACTIVE:-64}
    if [ "$server" = tokio ]; then binary=tokio; export TURUL_BACKEND=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else export TURUL_BACKEND=native TURUL_RT_NATIVE_CANDIDATE=$server; fi
    [ "$workload" = unary ] && active=1
    for _ in $(seq 90); do [ "$(netstat -an -p tcp | grep -c TIME_WAIT)" -lt 500 ] && break; sleep 1; done
    rm -f "$scratch/stop"; mkfifo "$scratch/stop"
    "$scratch/$binary" serve 4 < "$scratch/stop" > "$scratch/serve" &
    pid=$!
    exec 3> "$scratch/stop"
    for _ in $(seq 100); do grep -q '^listening' "$scratch/serve" 2>/dev/null && break; sleep 0.1; done
    TURUL_BACKEND=tokio "$scratch/tokio" load "$(sed -n 's/^listening //p' "$scratch/serve")" "$workload" 6 "$active" > "$scratch/row" &
    loader=$!
    sleep 3
    rm -rf "$scratch/trace.trace"
    xcrun xctrace record --template 'System Trace' --attach "$pid" --time-limit 1s --output "$scratch/trace.trace" > "$scratch/record.log" 2>&1 ||
      { cat "$scratch/record.log" >&2; exit 1; }
    wait "$loader" || { cat "$scratch/row" >&2; echo "did not verify" >&2; exit 1; }
    exec 3>&-
    wait "$pid"
    xcrun xctrace export --input "$scratch/trace.trace" --xpath '/trace-toc/run[@number="1"]/data/table[@schema="syscall"]' \
      --output "$scratch/syscall.xml" > "$scratch/record.log" 2>&1 || { cat "$scratch/record.log" >&2; exit 1; }
    python3 -I "$here/syscalls.py" "$scratch/syscall.xml" |
      awk -F'\t' -v OFS='\t' -v server="$server" -v workload="$workload" '{ print server, workload, $1, $2, $3 }' >> "$out"
    rm -rf "$scratch/trace.trace" "$scratch/syscall.xml"
  done
done
