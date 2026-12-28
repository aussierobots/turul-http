#!/usr/bin/env bash
# The checks for what has changed, to run while working: format, Clippy and tests of the packages the changed files
# belong to. It is not the full gates; CLAUDE.md says when those are due.
#
# Usage: check-changed.sh [BASE]    a file has changed if it differs from BASE (default origin/main), committed or not.
# With DRY_RUN=1 it lists what it would run. A file it cannot place counts as a change to every package.
set -uo pipefail
cd "$(dirname "$0")/.."
unset TURUL_BACKEND
base="${1:-origin/main}"
tracked=$(git diff --name-only "$base" --) || exit 2
untracked=$(git ls-files --others --exclude-standard) || exit 2
changed=$(printf '%s\n%s\n' "$tracked" "$untracked" | sed '/^$/d' | sort -u)
[ -n "$changed" ] || { echo "nothing differs from $base"; exit 0; }

http= sse= all= pin= models= package= manifests= scripts= examples= harnesses= standalone=
while IFS= read -r file; do
  case "$file" in
    *Cargo.toml | Cargo.lock | deny.toml) manifests=1 ;;
  esac
  # What decides how a crate packages.
  case "$file" in
    Cargo.toml | Cargo.lock | crates/*/Cargo.toml | crates/*/README.md | ci/turul-rt.rev) package=1 ;;
  esac
  # The files of the modelled protocols.
  case "$file" in
    crates/turul-http/src/body.rs | crates/turul-http/src/drain.rs | crates/turul-http/src/pool.rs | crates/turul-http/src/places.rs | \
      crates/turul-http/src/sync.rs | crates/turul-http/src/lazy.rs | crates/turul-http/src/unread.rs | crates/turul-http/src/context.rs | \
      crates/turul-http/src/hyper/client.rs | crates/turul-http/src/hyper/server.rs | \
      ci/turul-rt.rev) models=1 ;;
  esac
  case "$file" in
    *.md | docs/* | benchmarks/*/results/* | .github/* | .gitignore | LICENSE* | */LICENSE*) ;;
    *.sh) scripts="$scripts $file" ;;
    crates/turul-http/*) http=1 ;;
    crates/turul-sse/*) sse=1 ;;
    examples/*/*)
      name=${file#examples/}
      name=${name%%/*}
      if [ -d "examples/$name" ]; then examples="$examples $name"; else all=1; fi
      ;;
    benchmarks/rpc/*) harnesses="$harnesses rpc" standalone="$standalone hyper-control" ;;
    benchmarks/soak/*) harnesses="$harnesses soak" ;;
    benchmarks/concurrency/*) harnesses="$harnesses concurrency" ;;
    benchmarks/hyper-control/*) standalone="$standalone hyper-control" ;;
    benchmarks/http-cost/*) standalone="$standalone http-cost" ;;
    benchmarks/listen-control/*) standalone="$standalone listen-control" ;;
    ci/turul-rt.rev) all=1 pin=1 ;;
    *) all=1 ;;
  esac
done <<<"$changed"
unique() { printf '%s\n' $1 | sort -u; }

fail=0
run() {
  echo "--- $*"
  [ -n "${DRY_RUN:-}" ] && return 0
  "$@" || { echo "    FAILED: $*"; fail=1; }
}

for script in $scripts; do [ -f "$script" ] && run bash -n "$script"; done
case " $(unique "$harnesses" | tr '\n' ' ') " in
  *" rpc "*)
    run env PYTHONDONTWRITEBYTECODE=1 python3 -m unittest discover -s benchmarks/rpc -p 'test_*.py'
    run cargo test -q -p turul-http-rpc --features tokio-block-in-place --test block_in_place
    run cargo clippy -q -p turul-http-rpc --features tokio-block-in-place --all-targets -- -D warnings ;;
esac
if [ -n "$http$sse$all$examples$harnesses$standalone$manifests" ]; then
  run cargo fmt --all -- --check
  run ./scripts/check-lints.sh
fi

# A library's change reaches every member, so every member is linted; cargo rebuilds only what the change touches.
packages=
for harness in $(unique "$harnesses"); do packages="$packages -p turul-http-$harness"; done
for example in $(unique "$examples"); do packages="$packages -p example-$example"; done
if [ -n "$http$sse$all" ]; then
  run cargo clippy --workspace --all-targets -- -D warnings
elif [ -n "$packages" ]; then
  run cargo clippy $packages --all-targets -- -D warnings
fi

if [ -n "$all" ]; then
  run cargo test --workspace
else
  [ -n "$http" ] && run cargo clippy -p turul-http --features hyper,tls --all-targets -- -D warnings
  [ -n "$http" ] && run cargo test -p turul-http --features hyper,conformance,tls
  [ -n "$http$sse" ] && run cargo test -p turul-sse --features stream
  for harness in $(unique "$harnesses"); do run cargo test -p "turul-http-$harness"; done
  for example in $(unique "$examples"); do
    run cargo test -q -p "example-$example"
    run env TURUL_BACKEND=tokio cargo test -q -p "example-$example" --features turul-rt/tokio
    [ -f "examples/$example/src/main.rs" ] || continue
    run cargo run -q -p "example-$example"
    run env TURUL_BACKEND=tokio cargo run -q -p "example-$example" --features turul-rt/tokio
  done
fi

[ -n "$models" ] && run ./scripts/check-loom.sh
[ -n "$package" ] && run ./scripts/check-package.sh
for crate in $(unique "$standalone"); do
  run cargo clippy --manifest-path "benchmarks/$crate/Cargo.toml" --all-targets -- -D warnings
done
[ -n "$http$sse$all" ] && run cargo check -p turul-sse -p turul-http --target wasm32-unknown-unknown
if [ -n "$manifests" ]; then
  run ./scripts/check-independence.sh
  run ./scripts/check-tokio.sh
  run cargo deny check
fi

[ -n "$pin" ] && echo "The pinned turul-rt moved, which is an integration: the full gates are due (scripts/check-pinned.sh)."
[ -n "$scripts" ] && echo "Changed scripts were only parsed: run each, or the gate that runs it."
if [ -n "${DRY_RUN:-}" ]; then echo "dry run: nothing was run"; exit 0; fi
if [ "$fail" = 0 ]; then echo "targeted checks passed, against $base"; else echo "targeted checks FAILED, against $base"; fi
exit "$fail"
