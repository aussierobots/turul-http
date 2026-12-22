#!/usr/bin/env bash
# Runs the suites that exercise the native backend once for each of its scheduler candidates, chosen through
# TURUL_RT_NATIVE_CANDIDATE. A candidate is correct only if every suite passes on it; the default build runs the reference only.
# The harness packages run on the native backend unless asked otherwise, each in its own invocation.
set -euo pipefail
cd "$(dirname "$0")/.."
unset TURUL_BACKEND # a run is native unless this script says otherwise

CANDIDATES="${CANDIDATES:-reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff worker-local-watched worker-local-selective owned owned-lending}"
for candidate in $CANDIDATES; do
    echo "== candidate: $candidate"
    export TURUL_RT_NATIVE_CANDIDATE="$candidate"
    # The suites open thousands of connections, so a candidate starts only once the previous one's ports are mostly free.
    for _ in $(seq 90); do
        [ "$(netstat -an | grep -c TIME_WAIT)" -lt 2000 ] && break
        sleep 1
    done
    cargo test --release \
        -p turul-http --features turul-http/hyper,turul-http/conformance,turul-rt/candidates \
        -p turul-sse --features turul-sse/stream
    cargo test --release -p turul-http-concurrency
    cargo test --release -p turul-http-soak
    cargo test --release -p turul-http-rpc
done
