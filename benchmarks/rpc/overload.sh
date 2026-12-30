#!/usr/bin/env bash
# One server takes a baseline rate, then more than it can serve, then the baseline again, over HTTP. It must keep
# serving, leak no handler, and come back to its earlier latency. Writes a row for each phase. Needs a quiet machine.
#
# Usage: overload.sh OUT.tsv
# Environment: SERVERS (default `tokio reference`), BASE (75000) and PEAK (250000) operations a second, DURATION (6,
# seconds of each phase), ACTIVE (1000), CONNECT_MS (2000, over which each phase opens its connections, so that no
# failure comes from a connection burst). The server sheds nothing but a request past its timeout, with 503: any other
# failure class is unexpected.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
cd "$here/../.."
out="${1:?the file to write}"
target=$(cargo metadata --no-deps --format-version 1 | python3 -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')
scratch=$(mktemp -d)
trap 'rm -rf "$scratch"' EXIT
cargo build --release --quiet -p turul-http-rpc --features turul-rt/tokio,turul-rt/experimental-reference-scheduler
cp "$target/release/turul-http-rpc" "$scratch/server"
scripts/env.sh > "${out%.tsv}.env"
: > "$out"
export TURUL_RPC_CONNECT_MS="${CONNECT_MS:-2000}"
for server in ${SERVERS:-tokio reference}; do
  if [ "$server" = tokio ]; then backend=tokio; unset TURUL_RT_NATIVE_CANDIDATE; else backend=native; export TURUL_RT_NATIVE_CANDIDATE=$server; fi
  rm -f "$scratch/stop"; mkfifo "$scratch/stop"
  TURUL_BACKEND=$backend "$scratch/server" serve 4 < "$scratch/stop" > "$scratch/serve" &
  pid=$!
  exec 3> "$scratch/stop"
  for _ in $(seq 100); do grep -q '^listening' "$scratch/serve" 2>/dev/null && break; sleep 0.1; done
  address=$(sed -n 's/^listening //p' "$scratch/serve")
  for phase in before:${BASE:-75000} overload:${PEAK:-250000} after:${BASE:-75000}; do
    status=0
    row=$(env TURUL_RT_NATIVE_CANDIDATE=reference TURUL_BACKEND=native "$scratch/server" load "$address" concurrent \
      "${DURATION:-6}" "${ACTIVE:-1000}" 8 "${phase#*:}") || status=$?
    printf 'server=%s\tphase=%s\tverified=%s\t%s\n' "$server" "${phase%:*}" "$([ $status = 0 ] && echo yes || echo no)" "$row" >> "$out"
  done
  exec 3>&-
  wait "$pid"
done
