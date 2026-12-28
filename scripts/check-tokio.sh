#!/usr/bin/env bash
# Enforces the tokio rules, on each supported target:
#   - turul-http and turul-sse, without a feature, have no tokio path in the normal graph.
#   - Every tokio feature other than `sync` is enabled by turul-rt-tokio alone. Other crates may enable `sync`.
#   - The browser bindings declare tokio only for an Emscripten build with an unstable `cfg`, which no supported
#     target is. cargo-deny allows them as wrappers whatever the condition, so the condition is held to that here.
# The wrapper allowlist for tokio is enforced by cargo-deny (deny.toml), not here.
#
# Usage:
#   scripts/check-tokio.sh               check this workspace
#   scripts/check-tokio.sh --root DIR    check the workspace at DIR
#   scripts/check-tokio.sh --self-test   prove each path on temp workspaces: a sync-only tokio user must PASS;
#                                        a tokio `rt` user, a crate whose own feature forwards to `tokio/net`, and
#                                        any `cargo` command that fails, must FAIL. Exits non-zero if any is wrong.
# A check whose command fails fails. Environment: CARGO (cargo).
set -uo pipefail
CARGO="${CARGO:-cargo}"

SELF="$(cd "$(dirname "$0")" && pwd)/$(basename "$0")"

TARGETS="x86_64-unknown-linux-gnu aarch64-apple-darwin wasm32-unknown-unknown wasm32-wasip2"

check_root() { # $1 = workspace root; returns 0 when every guarantee holds
  local fail=0 p t tree bad edges metadata default_ok
  cd "$1" || return 1

  if ! metadata=$("$CARGO" metadata --format-version 1 2>/dev/null); then
    echo "FAIL: cargo metadata failed"; return 1
  fi
  if ! bad=$(printf '%s' "$metadata" | python3 -c '
import json, sys
gate = "cfg(all(target_os = \"emscripten\", wasm_bindgen_unstable_tokio))"
for p in json.load(sys.stdin)["packages"]:
    if p["name"] in ("js-sys", "wasm-bindgen-futures"):
        for d in p["dependencies"]:
            if d["name"] == "tokio" and d["kind"] != "dev" and d["target"] != gate:
                print(p["name"] + " " + p["version"] + " declares tokio for " + (d["target"] or "every target"))'); then
    echo "FAIL: the bindings' declarations could not be read"; return 1
  fi
  if [ -n "$bad" ]; then echo "FAIL: beyond the Emscripten condition:"; echo "$bad"; fail=1; fi
  # tokio's own `default` feature is empty, so a dependent that keeps default features enables nothing by it. The
  # exemption holds only while that is true, so it is read from the resolved metadata and not assumed.
  default_ok=0
  if printf '%s' "$metadata" | python3 -c '
import json, sys
packages = json.load(sys.stdin)["packages"]
sys.exit(0 if all(p["features"].get("default") == [] for p in packages if p["name"] == "tokio") else 1)'; then
    default_ok=1
  fi

  for t in $TARGETS; do
    for p in turul-http turul-sse; do
      if ! tree=$("$CARGO" tree -p "$p" -e normal --prefix none --target "$t" 2>&1); then
        echo "FAIL: cargo tree failed for $p on $t"; echo "$tree"; fail=1; continue
      fi
      if printf '%s\n' "$tree" | grep -q '^tokio '; then
        echo "FAIL: tokio is reachable from $p on $t"; fail=1
      fi
    done

    if ! tree=$("$CARGO" tree --workspace -e normal --prefix none --target "$t" 2>&1); then
      echo "FAIL: cargo tree failed for the workspace on $t"; echo "$tree"; return 1
    fi
    printf '%s\n' "$tree" | grep '^tokio ' > /dev/null || continue
    # With depth markers, a node listed directly under a `tokio feature "X"` node enables X. It is either the crate
    # itself or one of the crate's own features that forwards to X; either way its first word is the crate name.
    if ! edges=$("$CARGO" tree --workspace -e normal,features -i tokio --prefix depth --target "$t" 2>/dev/null); then
      echo "FAIL: cargo tree failed for tokio's features on $t"; return 1
    fi
    bad=$(printf '%s\n' "$edges" | awk -v default_ok="$default_ok" '
      { match($0, /^[0-9]+/); depth = substr($0, 1, RLENGTH) + 0; node = substr($0, RLENGTH + 1); at[depth] = node }
      depth > 0 && at[depth - 1] ~ /^tokio feature "/ && at[depth - 1] !~ /^tokio feature "sync"/ \
          && !(default_ok == 1 && at[depth - 1] ~ /^tokio feature "default"/) {
        split(node, parts, " ")
        if (parts[1] != "tokio" && parts[1] != "turul-rt-tokio") print parts[1] " enables " at[depth - 1]
      }' | sort -u)
    if [ -n "$bad" ]; then
      echo "FAIL: tokio features other than sync enabled outside turul-rt-tokio on $t:"; echo "$bad"; fail=1
    fi
  done

  if [ "$fail" -eq 0 ]; then echo "PASS: tokio guarantees ($1)"; fi
  return "$fail"
}

make_fixture() { # $1 = dir, $2 = the manifest lines after [dependencies] of a crate that uses tokio, $3 = the same of
  # a crate named js-sys, when one is wanted
  local dir="$1" user="$2" bindings="${3:-}" extra=""
  mk() { # $1 = crate name, $2 = dependency line or empty
    mkdir -p "$dir/$1/src"; : > "$dir/$1/src/lib.rs"
    printf '[package]\nname = "%s"\nversion = "0.0.1"\nedition = "2024"\n\n[dependencies]\n%s\n' "$1" "$2" > "$dir/$1/Cargo.toml"
  }
  mkdir -p "$dir"
  [ -z "$bindings" ] || extra=', "js-sys"'
  printf '[workspace]\nresolver = "3"\nmembers = ["turul-http", "turul-sse", "turul-rt-tokio", "tokio-user"%s]\n' "$extra" > "$dir/Cargo.toml"
  [ -z "$bindings" ] || mk js-sys "$bindings"
  mk turul-http ""
  mk turul-sse ""
  mk turul-rt-tokio 'tokio = { version = "1", default-features = false, features = ["rt"] }'
  mk tokio-user "$user"
}

self_test() {
  local tmp rc_pass rc_fail rc_forward rc_default broken ok=0
  tmp=$(mktemp -d) || return 1
  make_fixture "$tmp/sync-only" 'tokio = { version = "1", default-features = false, features = ["sync"] }'
  make_fixture "$tmp/sync-default" 'tokio = { version = "1", features = ["sync"] }'
  make_fixture "$tmp/tokio-rt" 'tokio = { version = "1", default-features = false, features = ["rt"] }'
  make_fixture "$tmp/tokio-forwarded" 'tokio = { version = "1", default-features = false, optional = true }

[features]
default = ["server"]
server = ["dep:tokio", "tokio/net"]'

  # tokio for one target alone, which the host may not be.
  make_fixture "$tmp/one-target" '
[target.'"'"'cfg(target_os = "linux")'"'"'.dependencies]
tokio = { version = "1", default-features = false, features = ["rt"] }'
  local gated='
[target.'"'"'cfg(all(target_os = "emscripten", wasm_bindgen_unstable_tokio))'"'"'.dependencies]
tokio = { version = "1", default-features = false, features = ["rt"] }'
  make_fixture "$tmp/bindings-gated" "" "$gated"
  make_fixture "$tmp/bindings-wider" "" '
[target.'"'"'cfg(target_os = "emscripten")'"'"'.dependencies]
tokio = { version = "1", default-features = false, features = ["rt"] }'
  if "$SELF" --root "$tmp/one-target" > "$tmp/target.log" 2>&1; then
    echo "  BAD  tokio on a supported target other than the host should fail"; ok=1
  else echo "  ok   tokio on one supported target fails"; fi
  if "$SELF" --root "$tmp/bindings-gated" > "$tmp/gated.log" 2>&1; then echo "  ok   the bindings' Emscripten declaration passes"
  else echo "  BAD  the bindings' Emscripten declaration should pass"; cat "$tmp/gated.log"; ok=1; fi
  if "$SELF" --root "$tmp/bindings-wider" > "$tmp/wider.log" 2>&1; then
    echo "  BAD  a wider declaration by the bindings should fail"; ok=1
  else echo "  ok   a wider declaration by the bindings fails"; fi

  "$SELF" --root "$tmp/sync-only" > "$tmp/pass.log" 2>&1; rc_pass=$?
  "$SELF" --root "$tmp/tokio-rt" > "$tmp/fail.log" 2>&1; rc_fail=$?
  "$SELF" --root "$tmp/tokio-forwarded" > "$tmp/forward.log" 2>&1; rc_forward=$?
  "$SELF" --root "$tmp/sync-default" > "$tmp/default.log" 2>&1; rc_default=$?

  # A cargo that fails for one kind of command and runs the rest, on the workspace that otherwise passes.
  for broken in 'tree -p' 'tree --workspace -e normal --prefix' metadata '-i tokio'; do
    printf '#!/bin/sh\ncase "$*" in *"%s"*) exit 101 ;; esac\nexec cargo "$@"\n' "$broken" > "$tmp/cargo"
    chmod +x "$tmp/cargo"
    if CARGO="$tmp/cargo" "$SELF" --root "$tmp/sync-only" > "$tmp/broken.log" 2>&1; then
      echo "  BAD  a failing \`cargo $broken\` should fail"; cat "$tmp/broken.log"; ok=1
    else
      echo "  ok   a failing \`cargo $broken\` fails"
    fi
  done

  if [ "$rc_pass" -eq 0 ]; then echo "  ok   sync-only tokio passes"; else echo "  BAD  sync-only tokio should pass"; cat "$tmp/pass.log"; ok=1; fi
  if [ "$rc_default" -eq 0 ]; then echo "  ok   sync with tokio default features passes"; else echo "  BAD  sync with default features should pass"; cat "$tmp/default.log"; ok=1; fi
  if [ "$rc_fail" -ne 0 ]; then echo "  ok   tokio rt fails"; else echo "  BAD  tokio rt should fail"; cat "$tmp/fail.log"; ok=1; fi
  if [ "$rc_forward" -ne 0 ]; then echo "  ok   tokio feature forwarded by a crate feature fails"; else echo "  BAD  forwarded tokio feature should fail"; cat "$tmp/forward.log"; ok=1; fi

  rm -rf "$tmp"
  return "$ok"
}

case "${1:-}" in
  --self-test)
    echo "check-tokio self-test"
    self_test
    ;;
  --root)
    check_root "${2:?--root needs a directory}"
    ;;
  "")
    check_root "$(cd "$(dirname "$0")/.." && pwd)"
    ;;
  *)
    echo "usage: $0 [--root DIR | --self-test]"; exit 2
    ;;
esac
