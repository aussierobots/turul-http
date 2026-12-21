#!/usr/bin/env bash
# Checks that HTTP stays backend-independent and SSE runtime-independent, from the resolved dependency trees (normal
# edges, the features named). Every line it prints is evidence: the command and its result.
#   - HTTP without features names no hyper, tokio or backend; SSE without features names no runtime either;
#   - HTTP and SSE name no protocol crate, and no backend unless its feature is on;
#   - with the native feature alone, tokio is present only through hyper and only with `sync`, and the tokio backend
#     crate is absent: feature unification across the workspace does not reach a build that selects packages itself;
#   - no library source names a protocol (A2A, MCP).
set -uo pipefail
cd "$(dirname "$0")/.."

fail=0
tree() { # $@ = cargo tree arguments; prints the sorted unique crate names
  cargo tree "$@" -e normal --prefix none 2>&1 | sed 's/ (\*)//; s/ (proc-macro)//; s/ v[0-9].*//' | sort -u
}
absent() { # $1 = description, $2 = pattern, rest = cargo tree arguments
  local what="$1" pattern="$2"; shift 2
  local names; names=$(tree "$@")
  if printf '%s\n' "$names" | grep -Eq "$pattern"; then
    echo "FAIL: $what: cargo tree $* has $(printf '%s\n' "$names" | grep -E "$pattern" | tr '\n' ' ')"; fail=1
  else
    echo "ok   $what: cargo tree $* -e normal has none of /$pattern/"
  fi
}
present() { # $1 = description, $2 = crate name, rest = cargo tree arguments
  local what="$1" name="$2"; shift 2
  if tree "$@" | grep -qx "$name"; then echo "ok   $what: cargo tree $* has $name"
  else echo "FAIL: $what: cargo tree $* lacks $name"; fail=1; fi
}
tokio_features() { # rest = cargo tree arguments; prints the tokio features enabled, sorted
  cargo tree "$@" -e normal,features -i tokio --prefix none 2>/dev/null | sed -n 's/^tokio feature "\(.*\)"$/\1/p' | sort -u | tr '\n' ' '
}

backends='^turul-rt-(tokio|native|wasm)$'
protocols='^turul-(a2a|mcp)'
absent "HTTP without features names no hyper, tokio, backend or protocol" "^hyper$|^tokio$|$backends|$protocols" -p turul-http --no-default-features
absent "SSE without features names no runtime, transport, backend or protocol" "^turul-rt$|^turul-http$|^tokio$|$backends|$protocols" -p turul-sse --no-default-features
absent "SSE streams name no backend or protocol" "^tokio$|$backends|$protocols" -p turul-sse --no-default-features --features stream
absent "HTTP on native names no tokio backend crate" "^turul-rt-tokio$|$protocols" -p turul-http --no-default-features --features hyper,rt-native
present "HTTP on native does name the native backend" turul-rt-native -p turul-http --no-default-features --features hyper,rt-native
absent "HTTP on tokio names no native backend crate" "^turul-rt-native$|$protocols" -p turul-http --no-default-features --features hyper,rt-tokio

features=$(tokio_features -p turul-http --no-default-features --features hyper,rt-native)
if [ "$features" = "default sync " ] || [ "$features" = "sync " ]; then
  echo "ok   HTTP on native reaches tokio through hyper with only: $features"
else
  echo "FAIL: HTTP on native enables tokio features: $features"; fail=1
fi

if grep -rniE 'a2a|mcp' crates/*/src > /dev/null; then
  echo "FAIL: a library source names a protocol"; fail=1
else
  echo "ok   no source of turul-http or turul-sse names A2A or MCP"
fi
exit "$fail"
