#!/usr/bin/env bash
# A consumer that names a backend compiles turul-rt's facade and its macros with it.
# Times `cargo check`, `cargo build` and `cargo build --release` for a consumer of each feature set of turul-http and
# turul-sse, with and without turul-rpc: from a clean target directory, then again after touching the consumer's source.
# Each consumer is a generated crate outside the workspace, built offline with the workspace's lock file. Writes
# compile-times.tsv and compile-times.env here. Needs a quiet machine.
#
# Usage: compile_times.sh SCRATCH_DIR
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
repo="$(cd "$here/../.." && pwd)"
scratch="${1:?a scratch directory outside the repository}"
runs="${RUNS:-3}"
unset RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER

consumer() { # name, dependency lines
  local dir="$scratch/consumers/$1"
  mkdir -p "$dir/src"
  printf '[package]\nname = "consumer"\nversion = "0.0.0"\nedition = "2024"\npublish = false\n\n[dependencies]\n%b\n[workspace]\n' "$2" > "$dir/Cargo.toml"
  printf 'fn main() {}\n' > "$dir/src/main.rs"
  cp "$repo/Cargo.lock" "$dir/Cargo.lock"
  (cd "$dir" && cargo metadata --offline --format-version 1 > /dev/null)
}
http() { printf 'turul-http = { path = "%s/crates/turul-http", features = [%s] }\\n' "$repo" "$1"; }
sse() { printf 'turul-sse = { path = "%s/crates/turul-sse", features = [%s] }\\n' "$repo" "$1"; }
runtime() { printf 'turul-rt = { path = "%s/../turul-rt/crates/turul-rt", default-features = false, features = [%s] }\\n' "$repo" "$1"; }
rpc='turul-rpc = { version = "=0.2.5", default-features = false, features = ["async", "streams"] }\n'
consumer sse "$(sse '')"
consumer sse-stream "$(sse '"stream"')"
consumer http "$(http '')"
consumer http-hyper "$(http '"hyper"')"
consumer http-tokio "$(http '"hyper"')$(runtime '"tokio"')"
consumer http-native "$(http '"hyper"')$(runtime '"native"')"
consumer rpc-http-sse-tokio "$(http '"hyper"')$(runtime '"tokio"')$(sse '"stream"')$rpc"
consumer rpc-http-sse-native "$(http '"hyper"')$(runtime '"native"')$(sse '"stream"')$rpc"

out="$here/compile-times.tsv"
"$repo/scripts/env.sh" > "$here/compile-times.env"
printf 'consumer\tcommand\tstate\trun\tseconds\tcrates\n' > "$out"
timed() { # consumer, command words, state, run
  local name=$1 command=$2 state=$3 run=$4 log="$scratch/build.log" began ended
  began=$(python3 -c 'import time; print(time.monotonic())')
  # shellcheck disable=SC2086
  (cd "$scratch/consumers/$name" && CARGO_TARGET_DIR="$scratch/target" cargo $command --offline 2> "$log")
  ended=$(python3 -c 'import time; print(time.monotonic())')
  printf '%s\t%s\t%s\t%s\t%s\t%s\n' "$name" "$command" "$state" "$run" \
    "$(python3 -c "print(f'{$ended - $began:.2f}')")" "$(grep -cE '^ +(Compiling|Checking) ' "$log" || true)" >> "$out"
}
for run in $(seq "$runs"); do
  for name in sse sse-stream http http-hyper http-tokio http-native rpc-http-sse-tokio rpc-http-sse-native; do
    for command in check build "build --release"; do
      rm -rf "$scratch/target"
      timed "$name" "$command" clean "$run"
      touch "$scratch/consumers/$name/src/main.rs"
      timed "$name" "$command" touched "$run"
    done
  done
done
