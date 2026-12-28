#!/usr/bin/env bash
# The HTTP performance studies on Linux, with the server and the load pinned to separate cores. The method is in
# README.md beside this file.
#
# Usage: linux.sh DIR STAGE
#   DIR is a work directory: clones, builds and results. STAGE is one of
#     setup    clone both repositories, build the three servers, record the machine and choose the core sets
#     smoke    every server setting once, briefly: run this first
#     capacity echo as fast as it can be offered, and mcp-long at STEPS: the loads come from this
#     aa       the default native server against itself, on what `compare` runs: the noise a difference has to clear
#     screen   each setting of each runtime, one at a time from its default, at LOW and HIGH
#     compare  NATIVE against TOKIO, ten paired runs of the a2a and mcp-long shapes at LOW and HIGH
#     fixed    NATIVE against TOKIO, echo at RATES
#     mixed    NATIVE against TOKIO, the mixed study and the agent shapes at their own rates
#
# LOW and HIGH (a2a and echo) and MCP_LOW and MCP_HIGH (mcp-long, which costs far more a request) are in requests a
# second, whole thousands. NATIVE and TOKIO are names from the lists below. WORKERS (4, at `setup`) server workers, on
# as many physical cores. SERVER_CPUS and LOAD_CPUS override the chosen sets; TAG ends a result file's name, to run a
# stage again. TURUL_RT is the turul-rt checkout to clone, by default the sibling of this one.
set -euo pipefail
repo="$(cd "$(dirname "$0")/../.." && pwd)"
usage() { sed -n '/^# Usage/,/^set -/p' "$0" | sed '$d'; exit 2; }
[ $# -eq 2 ] || usage
mkdir -p "$1"
dir="$(cd "$1" && pwd)"
stage="$2"
export WORKERS="${WORKERS:-4}"
export LC_ALL=C

# One setting a line, from the default of its runtime: NAME then what the server is given. `default` is no setting.
native_settings() {
  cat <<SETTINGS
native=$dir/bin/native:default
native-turn250=$dir/bin/native:default,TURN=adaptive:250
native-tasks200=$dir/bin/native:default,TURN=tasks:200
native-watched=$dir/bin/native:default,CANDIDATE=worker-local-watched
native-local=$dir/bin/native:default,CANDIDATE=worker-local
native-mio=$dir/bin/native:default,DRIVER=mio
native-perworker=$dir/bin/native:default,DRIVER=mio-per-worker
native-reactor=$dir/bin/native:default,DRIVER=reactor
native-home=$dir/bin/native:default,DRIVER=reactor-home
native-own=$dir/bin/native:default,YIELDED=own
native-local-tasks200=$dir/bin/native:default,CANDIDATE=worker-local,TURN=tasks:200
SETTINGS
}
tokio_settings() {
  local unstable="$dir/bin/tokio-unstable"
  cat <<SETTINGS
tokio=$dir/bin/tokio
tokio-e7=$dir/bin/tokio,EVENT_INTERVAL=7
tokio-e31=$dir/bin/tokio,EVENT_INTERVAL=31
tokio-g31=$dir/bin/tokio,GLOBAL_QUEUE_INTERVAL=31
tokio-g7=$dir/bin/tokio,GLOBAL_QUEUE_INTERVAL=7
tokio-unstable=$unstable
tokio-e7g31=$dir/bin/tokio,EVENT_INTERVAL=7,GLOBAL_QUEUE_INTERVAL=31
tokio-handoff=$unstable,EAGER_DRIVER_HANDOFF=1
tokio-nolifo=$unstable,DISABLE_LIFO_SLOT=1
tokio-handoff-nolifo=$unstable,EAGER_DRIVER_HANDOFF=1,DISABLE_LIFO_SLOT=1
tokio-handoff-e7=$unstable,EAGER_DRIVER_HANDOFF=1,EVENT_INTERVAL=7
tokio-e31g31=$dir/bin/tokio,EVENT_INTERVAL=31,GLOBAL_QUEUE_INTERVAL=31
tokio-e31g7=$dir/bin/tokio,EVENT_INTERVAL=31,GLOBAL_QUEUE_INTERVAL=7
tokio-handoff-e31=$unstable,EAGER_DRIVER_HANDOFF=1,EVENT_INTERVAL=31
tokio-handoff-g31=$unstable,EAGER_DRIVER_HANDOFF=1,GLOBAL_QUEUE_INTERVAL=31
tokio-handoff-e31g31=$unstable,EAGER_DRIVER_HANDOFF=1,EVENT_INTERVAL=31,GLOBAL_QUEUE_INTERVAL=31
SETTINGS
}

need() { command -v "$1" >/dev/null || { echo "missing: $1${2:+ ($2)}" >&2; exit 1; }; }

choose_cpus() {
  # The server takes the first WORKERS physical cores, one thread each, of one last-level cache (a die on AMD), the one
  # with the fastest core; the load takes the cores of every other such cache, with their threads, or what is left where
  # there is one. A sibling thread of a server core is used by neither.
  lscpu -p=CPU,CORE,SOCKET,MAXMHZ,CACHE | python3 -I -c '
import sys
workers = int(sys.argv[1])
cores = {}
for line in sys.stdin:
    if line.startswith("#"):
        continue
    cpu, core, socket, mhz, cache = (line.strip().split(",") + ["", ""])[:5]
    die = (int(socket), cache.split(":")[-1])
    cores.setdefault((die, int(core)), [float(mhz or 0), []])[1].append(cpu)
dies = {}
for (die, core), (mhz, cpus) in cores.items():
    dies.setdefault(die, []).append((-mhz, core, cpus))
large = [d for d in dies if len(dies[d]) >= workers]
if not large:
    sys.exit(f"no last-level cache has {workers} physical cores: set WORKERS lower")
die = min(large, key=lambda d: (min(dies[d])[0], d))
server = sorted(dies[die])[:workers]
load = [c for d in dies if d != die for c in sorted(dies[d])] or sorted(dies[die])[workers:]
if len(load) < workers:
    sys.exit(f"{len(load)} cores left for the load: set WORKERS lower")
print("SERVER_CPUS=" + ",".join(c[2][0] for c in server))
print("LOAD_CPUS=" + ",".join(cpu for c in load for cpu in c[2]))
' "$WORKERS"
}

if [ "$stage" = setup ]; then
  need git; need cargo "https://rustup.rs"; need python3; need taskset util-linux; need lscpu util-linux
  need oha "cargo install oha --locked"
  python3 -I -c 'import sqlite3'
  cpus=$(choose_cpus)
  runtime="${TURUL_RT:-$repo/../turul-rt}"
  [ -d "$runtime/.git" ] || { echo "no turul-rt checkout at $runtime: clone it beside this repository, or set TURUL_RT" >&2; exit 1; }
  [ ! -e "$dir/turul-http" ] || { echo "$dir/turul-http exists: use a new directory" >&2; exit 1; }
  git clone -q "$repo" "$dir/turul-http"
  git clone -q "$runtime" "$dir/turul-rt"
  git -C "$dir/turul-rt" checkout -q "$(cat "$dir/turul-http/ci/turul-rt.rev")"
  mkdir -p "$dir/bin" "$dir/results"
  cd "$dir/turul-http"
  export CARGO_TARGET_DIR="$dir/target"
  # Built into every server, for its rows: the revisions checked out, before a manifest is patched to build an arm.
  TURUL_HTTP_REV=$(git rev-parse HEAD)
  TURUL_RT_REV=$(git -C "$dir/turul-rt" rev-parse HEAD)
  export TURUL_HTTP_REV TURUL_RT_REV
  cargo build -q --release --locked -p turul-http-rpc
  cp "$CARGO_TARGET_DIR/release/turul-http-rpc" "$dir/bin/native"
  # The Tokio servers read tuning settings, which takes turul-rt-tokio's `tuning` feature.
  cp benchmarks/rpc/Cargo.toml "$dir/Cargo.toml.keep"
  sed -i.bak 's|^\[dependencies\]$|[dependencies]\nturul-rt-tokio = { path = "../../../turul-rt/crates/turul-rt-tokio", features = ["tuning"] }|' benchmarks/rpc/Cargo.toml
  cargo build -q --release -p turul-http-rpc --features turul-rt/tokio
  cp "$CARGO_TARGET_DIR/release/turul-http-rpc" "$dir/bin/tokio"
  RUSTFLAGS="--cfg tokio_unstable" CARGO_TARGET_DIR="$dir/target-unstable" \
    cargo build -q --release -p turul-http-rpc --features turul-rt/tokio
  cp "$dir/target-unstable/release/turul-http-rpc" "$dir/bin/tokio-unstable"
  cp "$dir/Cargo.toml.keep" benchmarks/rpc/Cargo.toml
  git checkout -q -- . && git clean -qf benchmarks/rpc
  printf '%s\nWORKERS=%s\n' "$cpus" "$WORKERS" > "$dir/cpus"
  { scripts/env.sh; printf 'oha\t%s\n' "$(oha --version)"; tr '=' '\t' < "$dir/cpus"; sha256sum "$dir"/bin/*; } > "$dir/results/host.txt"
  cat "$dir/results/host.txt"
  exit 0
fi

[ -x "$dir/bin/native" ] || { echo "run '$0 $1 setup' first" >&2; exit 1; }
chosen_server=$(sed -n 's/^SERVER_CPUS=//p' "$dir/cpus")
chosen_load=$(sed -n 's/^LOAD_CPUS=//p' "$dir/cpus")
WORKERS=$(sed -n 's/^WORKERS=//p' "$dir/cpus")
export SERVER_CPUS="${SERVER_CPUS:-$chosen_server}" LOAD_CPUS="${LOAD_CPUS:-$chosen_load}"
ulimit -n 65536 2>/dev/null || ulimit -n "$(ulimit -Hn)"
[ "$(ulimit -n)" -ge 4096 ] || { echo "open files are limited to $(ulimit -n): raise the hard limit" >&2; exit 1; }
governor=$(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor 2>/dev/null | sort -u | paste -sd, - || true)
[ -z "$governor" ] || [ "$governor" = performance ] || echo "warning: CPU governor is '$governor', not 'performance'" >&2

study() { # STUDY NAME SERVER...
  local kind="$1" out="$dir/results/$2${TAG:+-$TAG}.tsv"
  shift 2
  [ ! -e "$out" ] || { echo "$out exists: set TAG, or move it away" >&2; exit 1; }
  python3 -I "$dir/turul-http/benchmarks/rpc/ceiling.py" "$kind" "$out" "$dir/bin/tokio" "$@"
}

summarise() { # BASE NAME
  python3 -I "$dir/turul-http/benchmarks/rpc/summary.py" --base "$1" "$dir/results/$2${TAG:+-$TAG}.tsv"
}

loads() {
  : "${LOW:?set LOW, HIGH, MCP_LOW and MCP_HIGH from the capacity stage}" "${HIGH:?}" "${MCP_LOW:?}" "${MCP_HIGH:?}"
  export RATES="$LOW $HIGH $MCP_LOW $MCP_HIGH"
  cases="a2a-$((LOW / 1000))k,a2a-$((HIGH / 1000))k,mcp-long-$((MCP_LOW / 1000))k,mcp-long-$((MCP_HIGH / 1000))k"
}

pair() { # sets `pair` to the lines NATIVE and TOKIO name
  : "${NATIVE:?a name from the native list}" "${TOKIO:?a name from the tokio list}"
  pair=("$(native_settings | grep "^$NATIVE=")" "$(tokio_settings | grep "^$TOKIO=")") || true
  [ -n "${pair[0]}" ] && [ -n "${pair[1]}" ] || { echo "no such setting: $NATIVE or $TOKIO" >&2; exit 1; }
}

default_native="native=$dir/bin/native:default"
case "$stage" in
  smoke)
    mapfile -t servers < <(native_settings; tokio_settings)
    RUNS=1 DURATION=4 WARM=1 RATES=20000 study fixed smoke "${servers[@]}"
    ! grep -E 'error=|failures=[1-9]' "$dir/results/smoke${TAG:+-$TAG}.tsv" || { echo "smoke failed" >&2; exit 1; }
    ;;
  capacity)
    RUNS=3 DURATION=8 WARM=2 RATES=0 study fixed capacity "$default_native" "tokio=$dir/bin/tokio"
    steps="${STEPS:-20000 40000 60000 80000 100000}"
    step_cases=$(for rate in $steps; do printf 'mcp-long-%sk,' $((rate / 1000)); done)
    RUNS=1 DURATION=8 WARM=2 RATES="$steps" CASES="${step_cases%,}" study agent capacity-mcp "$default_native" "tokio=$dir/bin/tokio"
    ;;
  aa)
    loads
    RUNS=10 DURATION=8 WARM=2 CASES="$cases" study agent aa "$default_native" "native-again=$dir/bin/native:default"
    summarise native aa
    ;;
  screen)
    loads
    mapfile -t servers < <(native_settings; tokio_settings)
    RUNS=3 DURATION=8 WARM=2 CASES="$cases" study agent screen "${servers[@]}"
    summarise tokio screen
    summarise native screen
    ;;
  compare)
    loads
    pair
    RUNS=10 DURATION=8 WARM=2 CASES="$cases" study agent "compare-$NATIVE-$TOKIO" "${pair[@]}"
    summarise "$TOKIO" "compare-$NATIVE-$TOKIO"
    ;;
  fixed)
    pair
    RUNS=10 DURATION=8 WARM=2 RATES="${RATES:-50000 75000 100000 150000}" study fixed "fixed-$NATIVE-$TOKIO" "${pair[@]}"
    summarise "$TOKIO" "fixed-$NATIVE-$TOKIO"
    ;;
  mixed)
    pair
    RUNS=5 study mixed "mixed-$NATIVE-$TOKIO" "${pair[@]}"
    RUNS=5 DURATION=8 WARM=2 CASES=a2a,mcp,mcp-busy,mcp-long,mcp-heavy study agent "shapes-$NATIVE-$TOKIO" "${pair[@]}"
    summarise "$TOKIO" "mixed-$NATIVE-$TOKIO"
    summarise "$TOKIO" "shapes-$NATIVE-$TOKIO"
    ;;
  *) usage ;;
esac
