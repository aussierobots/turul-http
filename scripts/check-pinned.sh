#!/usr/bin/env bash
# Runs every gate on this repository's HEAD beside turul-rt at a revision, both cloned, as hosted CI checks them out: what
# is not committed in either working tree is not built.
#
# Usage: check-pinned.sh DIR [REVISION]
# DIR is a new directory for the two clones and their build. REVISION is turul-rt's, by default the one in
# ci/turul-rt.rev.
#
# A pass is recorded in the repository's git directory against the sources the gates read (everything committed but
# documents and recorded results), turul-rt's commit and the compiler. The same three are not gated again: FORCE=1 does.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
dir="${1:?a new directory for the clones}"
revision="${2:-$(cat "$repo/ci/turul-rt.rev")}"
revision=$(git -C "$repo/../turul-rt" rev-parse --verify "$revision^{commit}")
sources=$(git -C "$repo" ls-tree -r HEAD |
  awk -F'\t' '$2 !~ /\.md$|^docs\/|^benchmarks\/[^\/]+\/results\//' | git hash-object --stdin)
key="$sources $revision $(rustc -V)"
passed="$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir)/gates-passed"
if [ -z "${FORCE:-}" ] && grep -qxF "$key" "$passed" 2>/dev/null; then
  echo "every gate already passed on these sources beside turul-rt $revision with this compiler; FORCE=1 runs them again"
  exit 0
fi
[ ! -e "$dir" ] || { echo "$dir exists" >&2; exit 2; }
git clone --quiet "$repo" "$dir/turul-http"
git clone --quiet --no-checkout "$repo/../turul-rt" "$dir/turul-rt"
git -C "$dir/turul-rt" checkout --quiet "$revision"
echo "turul-http $(git -C "$dir/turul-http" rev-parse HEAD) beside turul-rt $(git -C "$dir/turul-rt" rev-parse HEAD)"
CARGO_TARGET_DIR="$dir/target" "$dir/turul-http/scripts/ci-gates.sh"
git -C "$dir/turul-http" diff --exit-code --stat -- Cargo.lock ||
    { echo "Cargo.lock does not resolve turul-rt at this revision" >&2; exit 1; }
echo "$key" >> "$passed"
