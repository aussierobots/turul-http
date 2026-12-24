#!/usr/bin/env bash
# Runs the host adapters against real hosts: the wasi:http component example and probe under `wasmtime serve`, and the
# `fetch` client in a headless browser. Needs `wasmtime`, `curl`, `python3`, `wasm-bindgen-test-runner` of the version of
# `wasm-bindgen` in Cargo.lock, and a ChromeDriver that matches the installed Chrome, named by CHROMEDRIVER, or in
# CHROMEWEBDRIVER, or on the path.
set -euo pipefail
cd "$(dirname "$0")/.."

locked=$(awk '$0 == "name = \"wasm-bindgen\"" { getline; gsub(/version = |"/, ""); print }' Cargo.lock)
runner=$(wasm-bindgen-test-runner --version | awk '{ print $NF }')
if [[ "$runner" != "$locked" ]]; then
  echo "FAIL: wasm-bindgen-test-runner is $runner and Cargo.lock has wasm-bindgen $locked"
  exit 1
fi
driver="${CHROMEDRIVER:-${CHROMEWEBDRIVER:+$CHROMEWEBDRIVER/chromedriver}}"
driver="${driver:-$(command -v chromedriver || true)}"
if [[ ! -x "$driver" ]]; then
  echo "FAIL: no ChromeDriver: set CHROMEDRIVER"
  exit 1
fi

scratch=$(mktemp -d)
pids=()
trap 'kill "${pids[@]}" 2>/dev/null || true; rm -rf "$scratch"' EXIT

port=${HOST_TEST_PORT:-18440}
wasi_port=$((port + 1))
python3 -I scripts/host-test-server.py "$port" > "$scratch/server.log" 2>&1 &
pids+=($!)

cargo build --locked -p example-wasi-http-server --target wasm32-wasip2
component="$(cargo metadata --format-version 1 --no-deps | python3 -I -c 'import json,sys; print(json.load(sys.stdin)["target_directory"])')/wasm32-wasip2/debug/example_wasi_http_server.wasm"
wasmtime serve -S cli --addr "127.0.0.1:$wasi_port" "$component" > "$scratch/wasi.log" 2>&1 &
pids+=($!)

cargo build --locked -p turul-http --example wasi_probe --features wasi --target wasm32-wasip2
probe_component="${component%/*}/examples/wasi_probe.wasm"
probe_port=$((port + 2))
wasmtime serve -S cli --addr "127.0.0.1:$probe_port" "$probe_component" > "$scratch/probe.log" 2>&1 &
pids+=($!)

wasi="http://127.0.0.1:$wasi_port"
probe="http://127.0.0.1:$probe_port"
host="http://127.0.0.1:$port"
for url in "$host/left" "$wasi/" "$probe/"; do
  for _ in $(seq 100); do
    curl -s -o /dev/null "$url" && break
    sleep 0.1
  done
done

fail() { echo "FAIL: $1"; cat "$scratch/wasi.log" "$scratch/probe.log"; exit 1; }
# expect WHAT WANTED CURL-ARGUMENTS: the body followed by the status is what is wanted.
expect() {
  local what=$1 wanted=$2 got
  shift 2
  got=$(curl -sS -m 20 -w ' %{http_code}' "$@") || fail "$what: curl failed"
  [[ "$got" == $wanted ]] || fail "$what: got '$got', wanted '$wanted'"
  echo "ok   wasi: $what"
}
head -c 2000000 /dev/zero > "$scratch/big"
expect "echo" "hello 200" -d hello "$wasi/echo"
expect "a declared body over the limit" "* 413" --data-binary "@$scratch/big" "$wasi/echo"
expect "a streamed body over the limit" "* 413" -H 'transfer-encoding: chunked' --data-binary "@$scratch/big" "$wasi/echo"
expect "a handler past the timeout" "* 503" "$wasi/slow"
expect "a call out" "said: from the component 200" -X POST "$wasi/call?$host/echo"
expect "a call past its deadline" "* 502" -X POST "$wasi/call?$wasi/slow"
expect "a call to nobody" "* 502" -X POST "$wasi/call?http://127.0.0.1:1/"
expect "events" "*data: 0*data: 4* 200" "$wasi/events"

# The first event arrives before the last is made.
first=$(curl -sN -m 0.5 "$wasi/events" || true)
[[ "$first" == *"data: 0"* && "$first" != *"data: 4"* ]] || fail "events are not sent as they are made: '$first'"
echo "ok   wasi: events are sent as they are made"
curl -sN -m 0.5 "$wasi/events?forever" > /dev/null || true
for _ in $(seq 50); do
  grep -q 'served /events?forever' "$scratch/wasi.log" && break
  sleep 0.1
done
grep -q 'served /events?forever' "$scratch/wasi.log" || fail "an endless stream did not notice that its reader left"
echo "ok   wasi: a departed reader ends the stream"

# Trailers to and from the component as a server, on the wire: no client at hand shows a response's trailers.
python3 -I - "$probe_port" <<'PY' || fail "trailers through the component as a server"
import socket, sys
port = int(sys.argv[1])
with socket.create_connection(("127.0.0.1", port), timeout=10) as sock:
    sock.sendall(b"POST /trailers HTTP/1.1\r\nhost: 127.0.0.1:%d\r\nte: trailers\r\ntrailer: x-checksum\r\n"
                 b"transfer-encoding: chunked\r\nconnection: close\r\n\r\n"
                 b"4\r\nping\r\n0\r\nx-checksum: from-client\r\n\r\n" % port)
    answer = b""
    while chunk := sock.recv(4096):
        answer += chunk
body = answer.partition(b"\r\n\r\n")[2].lower()
if b"ping" not in body or b"x-checksum: from-client" not in body:
    sys.exit(f"got {answer!r}")
PY
echo "ok   wasi: a server reads a request's trailers and sends its own"
expect "a client sends a request's trailers and reads a response's" \
  "ping, trailer from-component; response trailer from-component 200" "$probe/call-trailers?$host/trailers"
expect "a cancelled call ends and is aborted" "request cancelled; the server saw it leave 200" \
  "$probe/call-cancel?$host"
expect "a timeout answers" "* 503" "$probe/held"
for _ in $(seq 50); do
  grep -q 'served /held' "$scratch/probe.log" && break
  sleep 0.1
done
# Released while the runtime still stood, so by the adapter and not by the runtime being dropped.
[[ "$(grep -oE 'released|served /held' "$scratch/probe.log" | head -1)" == released ]] \
  || fail "the timeout did not release the handler's task"
echo "ok   wasi: a timeout releases the handler's tasks"
curl -sN -m 0.5 "$probe/quiet" > /dev/null || true
for _ in $(seq 50); do
  grep -q 'served /quiet' "$scratch/probe.log" && break
  sleep 0.1
done
grep -q 'served /quiet' "$scratch/probe.log" || fail "a silent stream did not find that its reader had left"
echo "ok   wasi: a keep-alive finds that the reader of a silent stream has left"

HOST_TEST_SERVER="$host" CHROMEDRIVER="$driver" CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER=wasm-bindgen-test-runner \
  cargo test --locked -p turul-http --features fetch --test fetch --target wasm32-unknown-unknown
echo "PASS: host adapters"
