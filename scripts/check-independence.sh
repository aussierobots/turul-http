#!/usr/bin/env bash
# Checks that HTTP stays backend-independent and SSE runtime-independent, from the resolved dependency trees (normal
# edges, the features named). Every line it prints is evidence: the command and its result. A check whose command fails
# fails: an answer that could not be had is not a clean one.
#   - HTTP without features names no hyper, tokio or backend; SSE without features names no runtime either;
#   - HTTP and SSE name no protocol crate, and no backend unless its feature is on;
#   - with the native feature alone, tokio is present only through hyper and only with `sync`, and the tokio backend
#     crate is absent: feature unification across the workspace does not reach a build that selects packages itself;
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
protocols='^turul-(a2a|mcp)'
absent "HTTP without features names no hyper, tokio, backend or protocol" "^hyper$|^tokio$|$backends|$protocols" -p turul-http --no-default-features
absent "SSE without features names no runtime, transport, backend or protocol" "^turul-rt$|^turul-http$|^tokio$|$backends|$protocols" -p turul-sse --no-default-features
absent "SSE streams name no backend or protocol" "^tokio$|$backends|$protocols" -p turul-sse --no-default-features --features stream
absent "HTTP on native names no tokio backend crate" "^turul-rt-tokio$|$protocols" -p turul-http --no-default-features --features hyper,rt-native
present "HTTP on native does name the native backend" turul-rt-native -p turul-http --no-default-features --features hyper,rt-native
absent "HTTP on tokio names no native backend crate" "^turul-rt-native$|$protocols" -p turul-http --no-default-features --features hyper,rt-tokio
tokio_sync_only "HTTP on native reaches tokio through hyper only for sync" -p turul-http --no-default-features --features hyper,rt-native

grep -rniE 'a2a|mcp' crates/*/src > /dev/null
case $? in
  0) echo "FAIL: a library source names a protocol"; fail=1 ;;
  1) echo "ok   no source of turul-http or turul-sse names A2A or MCP" ;;
  *) echo "FAIL: the library sources could not be read"; fail=1 ;;
esac
exit "$fail"
