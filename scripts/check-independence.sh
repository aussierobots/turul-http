#!/usr/bin/env bash
# Checks that HTTP stays backend-independent and SSE runtime-independent, from the resolved dependency trees (normal
# edges, the features named). Every line it prints is evidence: the command and its result. A check whose command fails
# fails: an answer that could not be had is not a clean one.
#   - HTTP and SSE name no backend, no application facade and no protocol crate, under any of their features;
#   - HTTP without features names no hyper or tokio; SSE without features names no runtime either;
#   - tokio is present only through hyper and only with `sync`;
#   - no example or harness selects a backend or names one;
#   - no library source names a protocol (A2A, MCP).
#
# Usage: check-independence.sh [--self-test]
# --self-test runs the checks with a cargo that always fails and passes only if no check of a dependency tree does.
# Environment: CARGO (cargo).
set -uo pipefail
self="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"
cd "$(dirname "$0")/.."
CARGO="${CARGO:-cargo}"

if [ "${1:-}" = "--self-test" ]; then
  out=$(CARGO=false "$self" 2>&1); status=$?
  if [ "$status" -ne 0 ] && ! printf '%s\n' "$out" | grep -q '^ok .*cargo tree'; then
    echo "ok   with a failing cargo, no dependency check passes"; exit 0
  fi
  echo "FAIL: with a failing cargo the script exited $status and printed:"; printf '%s\n' "$out"; exit 1
fi

fail=0
# Prints the sorted unique crate names of `cargo tree` with the arguments given, or fails as it does.
tree() {
  local out
  out=$("$CARGO" tree "$@" -e normal --prefix none) || return 1
  [ -n "$out" ] || return 1
  printf '%s\n' "$out" | sed 's/ (\*)//; s/ (proc-macro)//; s/ v[0-9].*//' | sort -u
}
unanswered() { # $1 = description, rest = cargo tree arguments
  local what="$1"; shift
  echo "FAIL: $what: cargo tree $* failed"; fail=1
}
absent() { # $1 = description, $2 = pattern, rest = cargo tree arguments
  local what="$1" pattern="$2" names; shift 2
  names=$(tree "$@") || { unanswered "$what" "$@"; return; }
  if printf '%s\n' "$names" | grep -Eq "$pattern"; then
    echo "FAIL: $what: cargo tree $* has $(printf '%s\n' "$names" | grep -E "$pattern" | tr '\n' ' ')"; fail=1
  else
    echo "ok   $what: cargo tree $* -e normal has none of /$pattern/"
  fi
}
present() { # $1 = description, $2 = crate name, rest = cargo tree arguments
  local what="$1" name="$2" names; shift 2
  names=$(tree "$@") || { unanswered "$what" "$@"; return; }
  if printf '%s\n' "$names" | grep -x "$name" > /dev/null; then echo "ok   $what: cargo tree $* has $name"
  else echo "FAIL: $what: cargo tree $* lacks $name"; fail=1; fi
}
# Fails unless the tokio features the tree enables are `sync` and, at most, the empty `default`.
tokio_sync_only() { # $1 = description, rest = cargo tree arguments
  local what="$1" out features; shift
  out=$("$CARGO" tree "$@" -e normal,features -i tokio --prefix none) || { unanswered "$what" "$@"; return; }
  features=$(printf '%s\n' "$out" | sed -n 's/^tokio feature "\(.*\)"$/\1/p' | sort -u | tr '\n' ' ')
  if [ "$features" = "default sync " ] || [ "$features" = "sync " ]; then
    echo "ok   $what: cargo tree $* -i tokio enables only: $features"
  else
    echo "FAIL: $what: tokio features enabled: $features"; fail=1
  fi
}

backends='^turul-rt-(tokio|native|wasm)$'
# The application facade: a library names the contract, never the facade.
facade='^turul-rt$'
protocols='^turul-(a2a|mcp)'
absent "HTTP without features names no hyper, tokio, backend, facade or protocol" "^hyper$|^tokio$|$backends|$facade|$protocols" -p turul-http --no-default-features
present "HTTP names the runtime contract" turul-rt-core -p turul-http --no-default-features
absent "HTTP with its features names no backend, facade or protocol" "$backends|$facade|$protocols" -p turul-http --no-default-features --features hyper,conformance
absent "HTTP over wasi:http names no backend, facade, protocol, hyper or tokio" "^hyper$|^tokio$|$backends|$facade|$protocols" -p turul-http --no-default-features --features wasi --target wasm32-wasip2
absent "HTTP over fetch names no backend, facade, protocol, hyper or tokio" "^hyper$|^tokio$|$backends|$facade|$protocols" -p turul-http --no-default-features --features fetch --target wasm32-unknown-unknown
tokio_sync_only "HTTP reaches tokio through hyper only for sync" -p turul-http --no-default-features --features hyper,conformance
absent "SSE without features names no runtime, transport, backend or protocol" "^turul-rt(-core)?$|^turul-http$|^tokio$|$backends|$protocols" -p turul-sse --no-default-features
absent "SSE streams name no backend, facade or protocol" "^tokio$|$backends|$facade|$protocols" -p turul-sse --no-default-features --features stream

# Which backend runs is the facade's affair: an application selects nothing and names none.
selection='cfg\(.*feature *= *"(native|tokio)"|turul[_-]rt[_-](native|tokio)|\.backend\("|backend *= *"|^turul-rt *=.*"(native|tokio)"'
# The one exception: the RPC benchmark's application-optimised Tokio arm, off unless its feature is built. Each entry is
# a whole line of a named file, so anything else in those files is still found.
excepted='^benchmarks/rpc/src/lib\.rs:[0-9]+: +turul_rt_tokio::block_in_place\(\|\| compute\(rounds\)\)$
^benchmarks/rpc/tests/block_in_place\.rs:[0-9]+: +\.backend\("tokio"\)$
^benchmarks/rpc/Cargo\.toml:[0-9]+:tokio-block-in-place = \["turul-rt/tokio", "dep:turul-rt-tokio"\]$
^benchmarks/rpc/Cargo\.toml:[0-9]+:turul-rt-tokio = \{ workspace = true, optional = true \}$'
found=$(grep -rnE "$selection" examples benchmarks/rpc/src benchmarks/rpc/tests benchmarks/soak/src benchmarks/soak/tests benchmarks/concurrency/src benchmarks/concurrency/tests examples/*/Cargo.toml benchmarks/{rpc,soak,concurrency}/Cargo.toml)
status=$?
if [ "$status" -eq 0 ]; then
  printf '%s\n' "$found" | grep -vE "$excepted"
  status=$?
fi
case $status in
  0) echo "FAIL: an example or harness selects or names a backend"; fail=1 ;;
  1) echo "ok   no example or harness selects or names a backend" ;;
  *) echo "FAIL: the examples and harnesses could not be read"; fail=1 ;;
esac

grep -rniE 'a2a|mcp' crates/*/src > /dev/null
case $? in
  0) echo "FAIL: a library source names a protocol"; fail=1 ;;
  1) echo "ok   no source of turul-http or turul-sse names A2A or MCP" ;;
  *) echo "FAIL: the library sources could not be read"; fail=1 ;;
esac
exit "$fail"
