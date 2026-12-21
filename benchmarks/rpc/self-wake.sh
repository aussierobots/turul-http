#!/usr/bin/env bash
# Whether a connection's task wakes itself while it runs, for a request with no body, one whose body the handler does not
# read, and one it reads. Builds the server from clean clones at ci/turul-rt.rev with probe.patch, which counts the wakes
# of each connection's task by whether they came during its own poll, from the polling thread or another, and between
# polls. Deterministic: it counts, and does not time.
#
# Usage: self-wake.sh NEW_DIR [CANDIDATE]   (CANDIDATE defaults to reference)
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
dir="${1:?a new directory for the clones}"
[ ! -e "$dir" ] || { echo "$dir exists" >&2; exit 2; }
git clone --quiet "$repo" "$dir/turul-http"
git clone --quiet --no-checkout "$repo/../turul-rt" "$dir/turul-rt"
git -C "$dir/turul-rt" checkout --quiet "$(cat "$repo/ci/turul-rt.rev")"
git -C "$dir/turul-http" apply "$here/self-wake/probe.patch"
(cd "$dir/turul-http" && CARGO_TARGET_DIR="$dir/target" cargo build --release --quiet -p turul-http-rpc --no-default-features --features native)
mkfifo "$dir/stop"
TURUL_RT_NATIVE_CANDIDATE="${2:-reference}" "$dir/target/release/turul-http-rpc" serve 4 < "$dir/stop" > "$dir/serve" 2> "$dir/probe" &
server=$!
exec 3> "$dir/stop"
for _ in $(seq 100); do grep -q '^listening' "$dir/serve" 2>/dev/null && break; sleep 0.1; done
python3 -I "$here/self-wake/requests.py" "$(sed -n 's/^listening //p' "$dir/serve")" > "$dir/asked"
exec 3>&-
wait "$server"
paste -d'\t' "$dir/asked" <(grep '^PROBE' "$dir/probe" | sed 's/^PROBE //')
