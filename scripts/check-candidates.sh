#!/usr/bin/env bash
# Runs the suites that exercise the native backend once for each of its scheduler candidates, chosen through
# TURUL_RT_NATIVE_CANDIDATE. A candidate is correct only if every suite passes on it; the default build runs the reference only.
# The harness packages select their backend by feature, so each runs in its own invocation on the native backend.
set -euo pipefail
cd "$(dirname "$0")/.."

CANDIDATES="${CANDIDATES:-reference borrowed worker-local borrowed-slots worker-local-slots worker-local-handoff worker-local-watched owned owned-lending}"
for candidate in $CANDIDATES; do
    echo "== candidate: $candidate"
    export TURUL_RT_NATIVE_CANDIDATE="$candidate"
    # The suites open thousands of connections, so a candidate starts only once the previous one's ports are mostly free.
    for _ in $(seq 90); do
        [ "$(netstat -an | grep -c TIME_WAIT)" -lt 2000 ] && break
        sleep 1
    done
    cargo test --release \
        -p turul-http --features turul-http/rt-native,turul-http/hyper,turul-http/conformance,turul-rt-native/candidates \
        -p turul-sse --features turul-sse/stream
    cargo test --release -p turul-http-concurrency --no-default-features --features native
    cargo test --release -p turul-http-soak --no-default-features --features native
    cargo test --release -p turul-http-rpc --no-default-features --features native
done
