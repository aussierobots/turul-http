#!/usr/bin/env bash
# Builds the server and load driver that ceiling.py measures, with both backends and with the revisions of this
# repository and ../turul-rt in them: a measured row records them. A tree with changes is marked +dirty, which
# identifies no source. Copies without .git pass TURUL_HTTP_REV and TURUL_RT_REV. Arguments go to cargo.
set -euo pipefail
cd "$(dirname "$0")/../.."
revision() {
    local head
    head=$(git -C "$1" rev-parse HEAD)
    [[ -z $(git -C "$1" status --porcelain) ]] || head+=+dirty
    echo "$head"
}
TURUL_HTTP_REV=${TURUL_HTTP_REV:-$(revision .)}
TURUL_RT_REV=${TURUL_RT_REV:-$(revision ../turul-rt)}
export TURUL_HTTP_REV TURUL_RT_REV
cargo build --release -p turul-http-rpc --features turul-rt/tokio,tokio-block-in-place "$@"
