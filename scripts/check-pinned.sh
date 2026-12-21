#!/usr/bin/env bash
# Runs every gate on this repository's HEAD beside turul-rt at a revision, both cloned, as hosted CI checks them out: what
# is not committed in either working tree is not built.
#
# Usage: check-pinned.sh DIR [REVISION]
# DIR is a new directory for the two clones and their build. REVISION is turul-rt's, by default the one in
# ci/turul-rt.rev.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:?a new directory for the clones}"
revision="${2:-$(cat "$repo/ci/turul-rt.rev")}"
[ ! -e "$dir" ] || { echo "$dir exists" >&2; exit 2; }
git clone --quiet "$repo" "$dir/turul-http"
git clone --quiet --no-checkout "$repo/../turul-rt" "$dir/turul-rt"
git -C "$dir/turul-rt" checkout --quiet "$revision"
echo "turul-http $(git -C "$dir/turul-http" rev-parse HEAD) beside turul-rt $(git -C "$dir/turul-rt" rev-parse HEAD)"
CARGO_TARGET_DIR="$dir/target" "$dir/turul-http/scripts/ci-gates.sh"
git -C "$dir/turul-http" diff --exit-code --stat -- Cargo.lock ||
    { echo "Cargo.lock does not resolve turul-rt at this revision" >&2; exit 1; }
