#!/usr/bin/env python3
"""What limits request throughput on one machine, and what long computations do to short requests. macOS and Linux.

Usage: ceiling.py ceiling|fixed|mixed|agent|check OUT.tsv LOAD_BINARY NAME=SERVER_BINARY[:DRIVER][,KEY=VALUE]...

A server whose name starts with `tokio` runs on the tokio backend; any other on native worker-local-handoff with DRIVER
(reactor-home), or, with DRIVER `default`, on native with no setting at all, which is its default. Each KEY=VALUE sets TURUL_RT_TOKIO_KEY or TURUL_RT_NATIVE_KEY for that server (a KEY starting TURUL_ is
set as written, as TURUL_RPC_COMPUTE_WORKERS; TURUL_RPC_TASK_CLASSES=1 spawns `work` calls with the computing class and
TURUL_RPC_CONTROL_CLASS=1 the control probe's `status` calls with the control class, both off otherwise): `CANDIDATE=reference` (in a binary built with `turul-rt/experimental-reference-scheduler`),
`TURN=adaptive:1000`, `EVENT_INTERVAL=7` (which needs a tokio binary built with turul-rt-tokio's `tuning`).
LOAD_BINARY is this package built for tokio: it drives the harness loads, so they cost every server the same. `oha`, a
load generator that shares no code with these crates, must be on the path. RUNS (3), DURATION (8), CASES (a
comma-separated subset), WARM (4). oha opens its connections all at once, so many overflow the listen queue and retry
their first packet seconds later: WARM must outlast that, or what was held back is answered inside the window.

`ceiling` varies, one at a time, the connections, the load processes, the offered rate, keep-alive and the number of
independent server and load pairs, and adds two processes beside the load that either only compute (`spin`) or send
loopback datagrams nothing reads (`udp`): a limit in the shared loopback path falls to the second and not the first.
`server_cores` and `load_cores` are CPU used by each side between two samples,
`kernel_task` and `idle` the machine's; `served` is what the servers counted over their lives and `answered` what oha
counted, which agree when the reported rate is real.

`fixed` offers echo requests from oha at each of RATES ("50000 75000 100000 150000"; 0 is as fast as it can). CPU a
request and the rate come from two reads of the server's own `/stats`, so both cover one window after the first WARM
seconds. In `fixed` and `agent`, latency is that of the requests scheduled after the first WARM seconds and before the last half
second, the window CPU is sampled over, so that opening
the connections, which the listen backlog spreads over seconds, is not in it; `run_p99_us` is the whole run's. The
`answered` count and the errors are the whole run's. oha finishes what it has sent, and `aborted` counts any it did not.

`mixed` runs short requests, ticking streams, cancellations, long computing requests and a trickle of small control
requests against one server at once. The short requests come from oha at a fixed rate, and their latency is reported
for each second of the run. The `yield` cases are the `long` ones with a handler that yields every 100 µs or so.
The ticking streams and the cancellations are held to a rate, so both backends send the same events. The `_during_` and
`_after_` columns of the control requests, streams and cancellations are cut to the short requests' windows; their other
latency columns span the whole run. `server_cores` is
CPU over the burst, `recovery_cores` from the last long answer to the end of the run (`-` where under half a second is
left), and `burst_cpu_s` all of it from the burst's start to that last answer, `backlog_s` after the burst ended.
`long_compute_ms` is what one long call took with the server idle. The latencies measure different things:
`tick_delivery` is transport, from a frame being sent to its receipt, not how late its timer woke; `release` is from a
client leaving to the server having let go of its request. Nothing here acknowledges a cancellation or measures when a
cancelled computation stopped.

`agent` offers traffic shaped like an A2A or MCP server's, every request load from oha at a fixed rate, so that every
server does the same work and its CPU compares: `a2a` is message sends, streamed sends, task polls, short tool work and
a control probe; `mcp` is tool calls, a large list reply, streamed progress and the probe; `mcp-busy`
adds 10 ms tool calls that yield, and `mcp-long` and
`mcp-heavy` ones that do not. Cancelling clients run beside each; `stranded` and `leaked` count what the server still
holds after the load. `cores` is the server's CPU over one window of its own
`/stats`; `rate_ratio` is the lowest of answered rate over offered among the loads. `a2a-50k`, `mcp-long-100k` and the
like are those shapes offered at RATES requests a second in all over 1,000 connections, the control requests and the
computing calls at their own rates.

Rows of each pair by run in `summary.py --base tokio`.

Cores. On Linux, SERVER_CPUS and LOAD_CPUS (`taskset` lists) pin the server and everything that loads it, and each
row of `fixed` or `agent` records them and the server's context switches a second; WORKERS (4) is its worker count,
and `auto` leaves that to the runtime, a row then carrying the count the server says it runs with.
SERVER_CPUS is a mask its threads may move within: WORKER_CPUS also gives each worker thread one processor of its own.
macOS cannot pin, so on a machine with two levels of core such a row says what share of the server's CPU time was on the
faster one, `server_fast_core_pct`.

Two machines (`fixed` only): REMOTE is a command prefix that runs a server elsewhere, such as "ssh user@host", BIND
the address it listens on there, and each SERVER_BINARY a path on that machine. The servers then accept connections
from the network: use a private one.
"""
import ctypes
import hashlib
import json
import os
import re
import shlex
import sqlite3
import subprocess
import sys
import tempfile
import time
import urllib.request

# `python3 -I` leaves the script's own directory off the path.
sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
sys.dont_write_bytecode = True
import verify  # noqa: E402

study, out, load_binary, *named = sys.argv[1:]
servers = {}
for item in named:
    name, _, path = item.partition("=")
    path, *settings = path.split(",")
    path, _, driver = path.partition(":")
    backend = "tokio" if name.startswith("tokio") else "native"
    chosen = {} if backend == "tokio" or driver == "default" else {"CANDIDATE": "worker-local-handoff",
                                                                  "DRIVER": driver or "reactor-home"}
    chosen.update(setting.split("=", 1) for setting in settings)
    servers[name] = (path, backend, {k if k.startswith("TURUL_") else f"TURUL_RT_{backend.upper()}_{k}": v
                                     for k, v in chosen.items()})
RUNS = int(os.environ.get("RUNS", "3"))
DURATION = int(os.environ.get("DURATION", verify.DURATION))
WARM = float(os.environ.get("WARM", verify.WARM))
ONLY = [c for c in os.environ.get("CASES", "").split(",") if c]
SERVER_WORKERS = os.environ.get("WORKERS", "4")
if SERVER_WORKERS == "auto" and os.environ.get("WORKER_CPUS"):
    sys.exit("WORKER_CPUS gives each worker a processor, which needs their number: set WORKERS")
LINUX = sys.platform == "linux"
SERVER_CPUS = os.environ.get("SERVER_CPUS", "")
LOAD_CPUS = os.environ.get("LOAD_CPUS", "")
WORKER_CPUS = [int(cpu) for cpu in os.environ.get("WORKER_CPUS", "").split(",") if cpu]
REMOTE = shlex.split(os.environ.get("REMOTE", ""))
BIND = os.environ.get("BIND", "")
RATES = [int(r) for r in os.environ.get("RATES", "50000 75000 100000 150000").split()]
ECHO = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "echo", "params": {
    "tenant": "acme", "message": {"role": "user", "messageId": "m-0001", "parts": [
        {"kind": "text", "text": "Summarise the quarterly report and list the three largest risks."}]},
    "configuration": {"acceptedOutputModes": ["text/plain", "application/json"], "historyLength": 10}}},
    separators=(",", ":"))


def environment(backend, settings=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TURUL_", "METER"))}
    env["TURUL_BACKEND"] = backend
    env.update(settings or {})
    return env


def pinned(cpus, command):
    return ["taskset", "-c", cpus, *command] if cpus else command


def connections():
    """What shows how many closed connections still hold a port: on Linux their count; on macOS the kernel's count of
    every TCP connection, since `netstat` run from a script lists none of them and succeeds."""
    if LINUX:
        count = 0
        for table in ("/proc/net/tcp", "/proc/net/tcp6"):
            if os.path.exists(table):
                with open(table, encoding="ascii") as lines:
                    count += sum(line.split()[3] == "06" for line in list(lines)[1:])
        return count
    said = subprocess.run(["sysctl", "-n", "net.inet.tcp.pcbcount"], capture_output=True, text=True, check=True).stdout
    return int(said)


# Linux keeps a closed connection for a minute. Each run's server has a port of its own, so an earlier run's
# connections take no port from it, and runs back to back level off at about 20,000: a lower limit only adds a wait.
TIME_WAIT_LIMIT = 30_000 if LINUX else 500
# What `connections` shows with nothing being measured: nothing on Linux, where only closing ones are counted. A macOS
# machine holds some thousands that no run made, so they are counted before the first run.
standing = 0 if LINUX else None


def settled():
    """The count once it has not fallen for longer than a closed connection is kept."""
    lowest, since = connections(), time.monotonic()
    while time.monotonic() - since < 35:
        time.sleep(1)
        if (now := connections()) < lowest - 50:
            lowest, since = now, time.monotonic()
    return lowest


def drain():
    global standing
    if standing is None:
        standing = settled()
    for _ in range(90):
        # A count taken while another program held connections is corrected by any later, lower one.
        standing = min(standing, connections())
        if connections() - standing < TIME_WAIT_LIMIT:
            return
        time.sleep(1)
    raise RuntimeError(f"{connections() - standing} closing connections after 90 s")


class Usage(ctypes.Structure):  # macOS `rusage_info_v6`: 16 bytes, then 64-bit fields.
    _fields_ = [("uuid", ctypes.c_uint8 * 16), ("v", ctypes.c_uint64 * 64)]


def scheduling(pid):
    """What the server's threads have done so far: on Linux their context switches; on macOS, where there are two levels
    of core, their CPU time and the part of it on the faster level."""
    if REMOTE:
        return None
    if LINUX:
        switches = 0
        for task in os.listdir(f"/proc/{pid}/task"):
            try:
                with open(f"/proc/{pid}/task/{task}/status", encoding="ascii") as status:
                    switches += sum(int(line.split()[1]) for line in status if "ctxt_switches" in line)
            except (FileNotFoundError, ProcessLookupError):  # The thread has ended.
                pass
        return {"switches": switches, "at": time.monotonic()}
    levels = subprocess.run(["sysctl", "-n", "hw.nperflevels"], capture_output=True, text=True).stdout.strip()
    usage = Usage()
    if levels in ("", "1") or ctypes.CDLL("/usr/lib/libproc.dylib").proc_pid_rusage(pid, 6, ctypes.byref(usage)):
        return None
    # user_time and system_time; user_ptime and system_ptime, the same on the first level.
    return {"cpu": usage.v[0] + usage.v[1], "fast": usage.v[36] + usage.v[37]}


def scheduling_row(before, after):
    # Left to the runtime, the count is the one the server reported, which the row already carries.
    row = {} if SERVER_WORKERS == "auto" else {"workers": SERVER_WORKERS}
    if SERVER_CPUS and not REMOTE:
        row.update(server_cpus=SERVER_CPUS, load_cpus=LOAD_CPUS or "-")
    if WORKER_CPUS:
        row["worker_cpus"] = ",".join(map(str, WORKER_CPUS))
    if before and after and LINUX:
        row["server_switches_per_s"] = round((after["switches"] - before["switches"]) / (after["at"] - before["at"]))
    elif before and after and after["cpu"] > before["cpu"]:
        row["server_fast_core_pct"] = round(100 * (after["fast"] - before["fast"]) / (after["cpu"] - before["cpu"]))
    return row


def pin_workers(pid):
    """Gives each of the server's worker threads a processor of its own from WORKER_CPUS."""
    time.sleep(0.2)  # A thread names itself once it runs.
    named = []
    for tid in sorted(map(int, os.listdir(f"/proc/{pid}/task"))):
        with open(f"/proc/{pid}/task/{tid}/comm", encoding="ascii") as comm:
            if comm.read().strip() in ("tokio-rt-worker", "turul-rt-native"):
                named.append(tid)
    # The kernel keeps 15 bytes of a name, which native's watcher shares with its workers; the watcher starts first.
    workers = int(SERVER_WORKERS)
    if len(WORKER_CPUS) != workers or len(named) not in (workers, workers + 1):
        raise RuntimeError(f"{len(named)} threads named as workers, {len(WORKER_CPUS)} processors, {workers} workers")
    for tid, cpu in zip(named[-workers:], WORKER_CPUS):
        os.sched_setaffinity(tid, {cpu})


configuration = {}
# The checked reply of each load offered to a server that is running, by address, path and body; and what a case started, to
# be stopped if it fails.
checked, started = {}, []


def check_reply(addr, path, body):
    """Asks once for what a load is going to offer and has the harness hold the reply to the one correct answer: a status
    says nothing of that, since a JSON-RPC error is answered 200."""
    if (addr, path, body) not in checked:
        done = subprocess.run([load_binary, "check", addr, path, body], capture_output=True, text=True, timeout=120,
                              env=environment("tokio"))
        if done.returncode:
            raise RuntimeError(f"{path} {body[:60]}: {done.stderr.strip()[-300:]}")
        checked[addr, path, body] = {k: int(v) for k, v in (field.split("=", 1) for field in done.stdout.split())}
    return checked[addr, path, body]


def examined(path, settings):
    """The start of the SHA-256 of a server's binary, which tells two builds apart. A runtime ignores a setting it does
    not know, so one that the binary never names is refused: the arm would not be what it says. `-` when the server is on
    another machine."""
    if REMOTE:
        return "-"
    with open(path, "rb") as file:
        binary = file.read()
    unknown = verify.unnamed(settings, binary)
    if unknown:
        raise RuntimeError(f"{path} has no setting {', '.join(unknown)}")
    return hashlib.sha256(binary).hexdigest()[:16]


def serve(name, scratch, index):
    path, backend, settings = servers[name]
    env = environment(backend, settings)
    binary = examined(path, env)
    command = [path, "serve", SERVER_WORKERS]
    if BIND:
        env["TURUL_RPC_BIND"] = BIND
    if REMOTE:
        # The environment does not travel with the command.
        command = REMOTE + ["env", *(f"{k}={v}" for k, v in env.items() if k.startswith("TURUL_")), *command]
    if not REMOTE:
        command = pinned(SERVER_CPUS, command)
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env)
    # A server says how it was set up before it says where it listens. One that does not has only the second line.
    said = []
    while (line := process.stdout.readline().split()) and line[0] != "listening":
        said = line[1:]
    if not line:
        process.kill()
        raise RuntimeError(f"{name} stopped before it listened")
    addr = line[1]
    # What the server says it made of its settings, and the TURUL_ settings it was given.
    given = ",".join(f"{k}={v}" for k, v in sorted(env.items()) if k.startswith("TURUL_") and k != "TURUL_BACKEND")
    configuration[name] = {**dict(f.split("=", 1) for f in said), "given": given or "-", "binary": binary}
    if name.startswith("tokio"):
        configuration[name]["tokio_kind"] = verify.kind(env)
    if unused := verify.ignored(env, configuration[name].get("rt_settings", "")):
        process.kill()
        raise RuntimeError(f"{name} runs without {', '.join(unused)}")
    if WORKER_CPUS:
        try:
            pin_workers(process.pid)
        except Exception:
            process.kill()
            raise
    checked.clear()
    started.append(process)
    return process, addr


def stop(process):
    said, _ = process.communicate("\n", timeout=60)
    return dict(f.split("=", 1) for f in said.strip().splitlines()[-1].split("\t") if "=" in f)


def cpu_seconds(pid):
    if LINUX:  # `ps` counts whole seconds there.
        try:
            with open(f"/proc/{pid}/stat", encoding="ascii") as stat:
                fields = stat.read().rpartition(")")[2].split()
        except FileNotFoundError:
            return 0.0
        return (int(fields[11]) + int(fields[12])) / os.sysconf("SC_CLK_TCK")
    clock = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not clock:
        return 0.0
    total = 0.0
    for part in clock.split(":"):
        total = total * 60 + float(part)
    return total


def machine():
    """(idle %, kernel_task %) over one second; Linux has no kernel_task."""
    if LINUX:
        def ticks():
            with open("/proc/stat", encoding="ascii") as stat:
                values = [int(v) for v in stat.readline().split()[1:9]]
            return values[3] + values[4], sum(values)
        idle, total = ticks()
        time.sleep(1)
        later_idle, later_total = ticks()
        return round(100 * (later_idle - idle) / (later_total - total), 2), "-"
    text = subprocess.run(["top", "-l", "2", "-s", "1", "-n", "30", "-o", "cpu", "-stats", "command,cpu"],
                          capture_output=True, text=True).stdout
    text = text[text.rindex("Processes:"):]
    idle = float(re.search(r"([\d.]+)% idle", text).group(1))
    kernel = re.search(r"^kernel_task\s+([\d.]+)", text, re.M)
    return idle, float(kernel.group(1)) if kernel else "-"


def sample(server_pids, load_pids, span):
    before = [sum(map(cpu_seconds, p)) for p in (server_pids, load_pids)]
    begun = time.monotonic()
    idle, kernel = machine()
    time.sleep(max(0.0, span - (time.monotonic() - begun)))
    elapsed = time.monotonic() - begun
    cores = [(sum(map(cpu_seconds, p)) - b) / elapsed for p, b in zip((server_pids, load_pids), before)]
    return cores[0], cores[1], idle, kernel


def harness(addr, workload, active, threads, rate=0, seconds=DURATION, long_env=None, samples=None):
    env = environment("tokio")
    if samples:
        env["TURUL_RPC_SAMPLES"] = samples
    env["TURUL_RPC_CONNECT_MS"] = "1500"
    command = [load_binary, "load", addr, workload, str(seconds), str(active), str(threads)]
    if rate:
        command.append(str(rate))
    process = subprocess.Popen(pinned(LOAD_CPUS, command), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)
    started.append(process)
    return process


def harness_row(process):
    """The load driver's line. It exits with an error when its run does not verify, which its counts alone need not show."""
    said, complained = process.communicate(timeout=180)
    row = dict(f.split("=", 1) for f in said.strip().splitlines()[-1].split("\t") if "=" in f)
    if process.returncode:
        row["failures"] = str(max(1, int(row.get("failures", 0))))
        row["errors"] = row["failure_classes"] = "driver: " + " ".join(complained.split())[-300:]
    return row


def oha(addr, connections, rate=0, seconds=DURATION, keepalive=True, body=ECHO, threads=8, output="json",
        wait=True, path="/rpc", record=None):
    command = ["oha", "--no-tui", "-z", f"{seconds}s", "-c", str(connections), "-m", "POST", "-d", body,
               "-H", "content-type: application/json", "-t", "10s", "--worker-threads", str(threads),
               "--output-format", output]
    if rate:
        command += ["-q", str(rate), "--latency-correction"]
    if not keepalive:
        command.append("--disable-keepalive")
    if wait:
        command.append("--wait-ongoing-requests-after-deadline")
    if record:
        command += ["--db-url", record]
    length = check_reply(addr, path, body)["bytes"]
    process = subprocess.Popen(pinned(LOAD_CPUS, command + [f"http://{addr}{path}"]), stdout=subprocess.PIPE,
                               stderr=subprocess.PIPE, text=True)
    process.reply_bytes = length
    started.append(process)
    return process


def oha_row(process, ok="200"):
    said, _ = process.communicate(timeout=180)
    report = json.loads(said)
    latency = report["latencyPercentiles"]
    statuses = report["statusCodeDistribution"]
    aborted = sum(v for k, v in report["errorDistribution"].items() if "deadline" in k)
    errors = {k: v for k, v in report["errorDistribution"].items() if "deadline" not in k}
    micros = lambda key: round(latency[key] * 1e6) if latency.get(key) is not None else 0
    refused = {f"status {k}": v for k, v in statuses.items() if k != ok}
    wrong = verify.replies(statuses, report["summary"]["totalData"], ok, process.reply_bytes)
    if wrong and not refused:
        refused = {f"replies: {wrong}": 1}
    return {"per_s": report["summary"]["requestsPerSec"], "p50_us": micros("p50"), "p99_us": micros("p99"),
            "p999_us": micros("p99.9"), "answered": sum(statuses.values()), "passed": statuses.get(ok, 0),
            "failures": sum(errors.values()) + sum(refused.values()),
            "errors": ";".join(f"{k}:{v}" for k, v in {**errors, **refused}.items()) or "-", "aborted": aborted}


def steady(record, length, ok="200"):
    """p50, p99 and p99.9 in µs of the requests in `record` scheduled within the window CPU is sampled over: after the
    first WARM seconds, and before the last half second. Only replies with the status `ok` count: a refusal is quick."""
    with sqlite3.connect(record) as rows:
        took = sorted(d for (d,) in rows.execute(
            "SELECT duration FROM oha WHERE COALESCE(start_latency_correction, start) >= ?"
            " AND COALESCE(start_latency_correction, start) < ? AND status = ?", (WARM, DURATION - 0.5, int(ok))))
        wrong = wrong_lengths(rows, length, ok)
    os.remove(record)
    micros = [d * 1e6 for d in took]
    cut = {key: at(micros, fraction) for key, fraction in (("p50_us", 0.5), ("p99_us", 0.99), ("p999_us", 0.999))}
    return {**cut, "samples": len(micros), "wrong_lengths": wrong}


def wrong_lengths(rows, length, ok):
    """How many recorded replies with the status `ok` do not have the checked reply's length."""
    return rows.execute("SELECT COUNT(*) FROM oha WHERE status = ? AND len_bytes != ?", (int(ok), length)).fetchone()[0]


def judged(reasons):
    return {"validated": "no" if reasons else "yes", "invalid": ",".join(reasons) or "-"}


def counts(stopped):
    """What one or more stopped servers say they did."""
    keys = ("results", "refused", "notified", "streams", "frames", "finals", "live_events")
    return {key: sum(int(server[f"done_{key}"]) for server in stopped) for key in keys}


def seen_by(unary, aborted, notifications=0, streams=0):
    return {"unary": unary, "notifications": notifications, "streams": streams, "events": 0, "aborted": aborted}


def case(generator="harness", connections=1000, processes=1, rate=0, keepalive=True, pairs=1, seconds=DURATION, noise=None):
    return dict(generator=generator, connections=connections, processes=processes, rate=rate, keepalive=keepalive,
                pairs=pairs, seconds=seconds, noise=noise)


CEILING = {
    "base": case(), "c64": case(connections=64), "c256": case(connections=256), "c4000": case(connections=4000),
    "procs2": case(processes=2), "procs4": case(processes=4),
    "oha": case("oha"), "oha2": case("oha", processes=2), "oha4": case("oha", processes=4),
    "rate50k": case("oha", rate=50_000), "rate100k": case("oha", rate=100_000),
    "rate150k": case("oha", rate=150_000), "rate200k": case("oha", rate=200_000),
    "noreuse": case("oha", connections=64, keepalive=False, seconds=4),
    "pairs2": case(pairs=2), "pairs3": case(pairs=3),
    "spin": case(noise="spin"), "udp": case(noise="udp"),
}

NOISE = {
    "spin": "while True: pass",
    "udp": """
import socket
sink = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
sink.bind(("127.0.0.1", 0))
out = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
out.connect(sink.getsockname())
while True:
    try:
        out.send(b"x" * 64)
    except OSError:
        pass
""",
}


def ceiling(name, spec, scratch):
    drain()
    started = [serve(name, scratch, i) for i in range(spec["pairs"])]
    noise = [subprocess.Popen([sys.executable, "-I", "-c", NOISE[spec["noise"]]]) for _ in range(2 if spec["noise"] else 0)]
    loads = []
    each = lambda total: total // (spec["processes"] * spec["pairs"])
    # Every server's load is checked before the first is started, so no check runs beside a load.
    if spec["generator"] == "oha":
        for _, addr in started:
            check_reply(addr, "/rpc", ECHO)
    threads = max(2, 8 // (spec["processes"] * spec["pairs"]))
    for _, addr in started:
        for _ in range(spec["processes"]):
            if spec["generator"] == "oha":
                loads.append(oha(addr, each(spec["connections"]), each(spec["rate"]), spec["seconds"],
                                 spec["keepalive"], threads=threads))
            else:
                loads.append(harness(addr, "concurrent", each(spec["connections"]), threads, each(spec["rate"]),
                                     spec["seconds"]))
    # Past the harness's connection phase and its unmeasured first second.
    time.sleep(3.5 if spec["generator"] == "harness" else 0.5)
    span = max(1.0, spec["seconds"] - (3 if spec["generator"] == "harness" else 1))
    server_cores, load_cores, idle, kernel = sample([p.pid for p, _ in started], [p.pid for p in loads], span)
    rows = [(oha_row if spec["generator"] == "oha" else harness_row)(load) for load in loads]
    for process in noise:
        process.kill()
        process.wait()
    stopped = [stop(process) for process, _ in started]
    served = sum(int(server.get("served", 0)) for server in stopped)
    done = counts(stopped)
    failed = sum(int(row["failures"]) for row in rows)
    reasons = [f"failures {failed}"] if failed else []
    if spec["generator"] == "oha":
        # oha's replies are all it read, so the server's count has to be theirs and the checks'.
        passed = sum(row["passed"] for row in rows) + len(started)
        reasons += filter(None, [verify.unplanned(sum(row["aborted"] for row in rows), 0)])
        reasons += verify.agreed(done, seen_by(passed, sum(row["aborted"] for row in rows)))
    elif done["refused"]:
        reasons.append(f"refused {done['refused']}")
    per_s = sum(float(row["per_s"]) for row in rows)
    return {
        "per_s": round(per_s),
        "server_cores": round(server_cores, 2), "load_cores": round(load_cores, 2),
        "server_us_per_op": round(server_cores / per_s * 1e6, 2) if per_s else "-",
        "load_us_per_op": round(load_cores / per_s * 1e6, 2) if per_s else "-",
        "idle_pct": idle, "kernel_task_pct": kernel,
        "p50_us": max(int(row["p50_us"]) for row in rows), "p99_us": max(int(row["p99_us"]) for row in rows),
        "p999_us": max(int(row["p999_us"]) for row in rows),
        "failures": sum(int(row["failures"]) for row in rows),
        "served": served, "answered": sum(row.get("answered", 0) for row in rows) or "-",
        "errors": ",".join(row.get("errors", "-") for row in rows),
        **judged(reasons),
    }


def counters(addr):
    with urllib.request.urlopen(f"http://{addr}/stats", timeout=10) as answer:
        return [int(n) for n in answer.read().split()]


def stats(addr):
    """(monotonic µs, CPU µs, requests served) of the server, as it counts them."""
    return tuple(counters(addr)[4:7])


def fixed(name, rate, scratch):
    drain()
    process, addr = serve(name, scratch, 0)
    record = os.path.join(scratch, "echo.db")
    load = oha(addr, 1000, rate, DURATION, record=record)
    # The connections are open and the warm-up is over; the window ends before the load does.
    time.sleep(WARM)
    before, sched_before = stats(addr), scheduling(process.pid)
    time.sleep(DURATION - WARM - 0.5)
    after, sched_after = stats(addr), scheduling(process.pid)
    row = oha_row(load)
    row.update(run_p99_us=row["p99_us"], **steady(record, load.reply_bytes))
    stopped = stop(process)
    served_life = int(stopped.get("served", 0))
    reasons = [f"failures {row['failures']}"] if row["failures"] else []
    reasons += filter(None, [verify.unplanned(row["aborted"], 0)])
    if row["wrong_lengths"]:
        reasons.append(f"wrong lengths {row['wrong_lengths']}")
    # Every reply oha read, and the check's.
    reasons += verify.agreed(counts([stopped]), seen_by(row["passed"] + 1, row["aborted"]))
    elapsed, cpu, served = (b - a for a, b in zip(before, after))
    return {
        "workload": "echo", "load": "offered" if rate else "closed", "offered_per_s": rate, "active": 1000,
        "per_s": round(served / elapsed * 1e6), "cpu_us_per_op": round(cpu / served, 3),
        "cores": round(cpu / elapsed, 3), "window_s": round(elapsed / 1e6, 3),
        "p50_us": row["p50_us"], "p99_us": row["p99_us"], "p999_us": row["p999_us"],
        "run_p99_us": row["run_p99_us"],
        "failures": row["failures"], "aborted": row["aborted"], "answered": row["answered"],
        "served_life": served_life, "errors": row["errors"], **scheduling_row(sched_before, sched_after),
        **judged(reasons),
    }


# Rounds of the `work` method's loop, at about a nanosecond each, how many such requests arrive a second, and the rounds
# between two yields (0: none).
MIXED = {"none": (0, 0, 0), "long2ms": (2_000_000, 500, 0), "long10ms": (10_000_000, 150, 0),
         "long40ms": (40_000_000, 40, 0), "overload": (10_000_000, 600, 0)}
MIXED.update({name.replace("long", "yield"): (rounds, rate, 100_000)
              for name, (rounds, rate, _) in MIXED.items() if name.startswith("long")})
SHORT_RATE, CONTROL_RATE = 30_000, 100
# Streams of 16 frames started a second, below what either backend can carry, so that both send the same events. The
# cancelled requests are held to a rate by the harness itself.
TICK_RATE = 3_000
LONG_AT, LONG_FOR, RUN_FOR = 2, 4, 10


def seconds_of(record, length):
    """For each whole second of a run, the sorted latencies in microseconds of the requests answered 200 that were
    scheduled in it, and how many of those replies do not have the checked length."""
    by_second = {}
    with sqlite3.connect(record) as rows:
        for start, took in rows.execute(
                "SELECT COALESCE(start_latency_correction, start), duration FROM oha WHERE status = 200"):
            by_second.setdefault(int(start), []).append(took * 1e6)
        wrong = wrong_lengths(rows, length, "200")
    os.remove(record)
    return {second: sorted(values) for second, values in by_second.items()}, wrong


def at(values, fraction):
    return round(values[min(len(values) - 1, int(len(values) * fraction))]) if values else "-"


def mixed(name, spec, scratch):
    rounds, rate, slice_rounds = spec
    drain()
    process, addr = serve(name, scratch, 0)
    # How long one long call computes on this machine with nothing else to do.
    computes = []
    for _ in range(5 if rounds else 0):
        began = time.monotonic()
        post(addr, message("work", {"rounds": rounds, "slice": slice_rounds}))
        computes.append(time.monotonic() - began)
    # The streams and cancellations run around the whole of the measured traffic.
    tick_samples, cancel_samples, control_record = (os.path.join(scratch, f) for f in ("ticks.txt", "cancel.txt", "control.db"))
    if os.path.exists(control_record):
        os.remove(control_record)
    # Every load is checked before anything runs: a check beside one would add a request and move its start.
    asked = [ECHO, ECHO.replace('"echo"', '"status"')]
    asked += [message("work", {"rounds": rounds, "slice": slice_rounds})] if rounds else []
    for body in asked:
        check_reply(addr, "/rpc", body)
    ticks = harness(addr, "ticks", 200, 2, TICK_RATE, seconds=RUN_FOR + 2, samples=tick_samples)
    cancel = harness(addr, "cancel", 100, 2, seconds=RUN_FOR + 2, samples=cancel_samples)
    time.sleep(2)
    control = oha(addr, 4, CONTROL_RATE, RUN_FOR, body=ECHO.replace('"echo"', '"status"'), threads=1,
                  record=control_record)
    # The short requests' seconds are counted from here, and so are every other stream's.
    began_ns = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
    short_record = os.path.join(scratch, "short.db")
    if os.path.exists(short_record):
        os.remove(short_record)
    short = oha(addr, 256, SHORT_RATE, RUN_FOR, wait=False, record=short_record)
    # CPU is sampled where the burst starts and ends, where the last of its calls is answered, and where the run ends.
    time.sleep(LONG_AT)
    before = stats(addr)
    long = None
    if rounds:
        body = message("work", {"rounds": rounds, "slice": slice_rounds})
        long = oha(addr, 64, rate, LONG_FOR, body=body, threads=2)
    time.sleep(1.5)
    idle, kernel = machine()
    time.sleep(LONG_FOR - 2.5)
    offered_end = stats(addr)
    long_row = oha_row(long) if long else None
    answered = stats(addr)
    short_row = oha_row(short)
    last = stats(addr)
    windows, wrong = seconds_of(short_record, short.reply_bytes)
    short_failures = short_row["failures"] + wrong
    control_row = oha_row(control)
    ticks_row, cancel_row = harness_row(ticks), harness_row(cancel)
    done = counts([stop(process)])
    # What the burst left to be answered after it ended, in seconds; recovery begins with the second after that.
    backlog = (answered[0] - offered_end[0]) / 1e6
    during = sorted(v for s in range(LONG_AT, LONG_AT + LONG_FOR) for v in windows.get(s, []))
    recovered = LONG_AT + LONG_FOR + int(backlog) + 1
    after = sorted(v for s in range(recovered, RUN_FOR) for v in windows.get(s, []))
    with sqlite3.connect(control_record) as rows:
        controls = [(began_ns + int(start * 1e9), took * 1e6) for start, took in rows.execute(
            "SELECT COALESCE(start_latency_correction, start), duration FROM oha WHERE status = 200")]
    taken = {"control": controls}
    for label, path in (("tick", tick_samples), ("cancel", cancel_samples)):
        for kind, samples in driver_samples(path).items():
            stream = label if kind == "op" else f"{label}_delivery" if kind == "delivery" else "release"
            taken.setdefault(stream, []).extend(samples)
    windows_s = {"during": (LONG_AT, LONG_AT + LONG_FOR), "after": (recovered, RUN_FOR)}
    cut = {}
    for stream, samples in taken.items():
        for label, (start, end) in windows_s.items():
            values = sorted(v for t, v in samples if start <= (t - began_ns) / 1e9 < end)
            cut.update({f"{stream}_{label}_p50_us": at(values, 0.5), f"{stream}_{label}_p99_us": at(values, 0.99)})
    def cores(start, end):
        return round((end[1] - start[1]) / (end[0] - start[0]), 2) if end[0] - start[0] > 500_000 else "-"
    row = {
        "workload": "mixed", "load": "mixed", "offered_per_s": SHORT_RATE, "active": 256,
        "server_cores": cores(before, offered_end), "recovery_cores": cores(answered, last), "idle_pct": idle, "kernel_task_pct": kernel,
        "long_compute_ms": round(sorted(computes)[2] * 1e3, 2) if computes else "-", "backlog_s": round(backlog, 2),
        # All the server's CPU from the burst's start until its last call was answered.
        "burst_cpu_s": round((answered[1] - before[1]) / 1e6, 2),
        "short_answered": sum(map(len, windows.values())), "short_failures": short_failures,
    }
    for label, values in (("during", during), ("after", after)):
        row.update({f"short_{label}_p50_us": at(values, 0.5), f"short_{label}_p99_us": at(values, 0.99),
                    f"short_{label}_p999_us": at(values, 0.999)})
    row["short_p99_by_second"] = ",".join(str(at(windows[s], 0.99)) for s in sorted(windows))
    if long_row:
        row.update(long_answered=long_row["answered"], long_per_s=round(long_row["per_s"]), long_p50_us=long_row["p50_us"],
                   long_p99_us=long_row["p99_us"], long_failures=long_row["failures"], long_aborted=long_row["aborted"])
    # Of the drivers' operations, those that began while the short requests were offered.
    loaded = lambda stream: round(at(verify.within(taken.get(stream, []), began_ns, began_ns + RUN_FOR * 10**9), 0.99))
    for label, seen in (("tick", ticks_row), ("cancel", cancel_row)):
        row.update({f"{label}_per_s": seen["per_s"], f"{label}_p99_us": loaded(label),
                    f"{label}_failures": seen["failures"]})
    row.update(tick_errors=ticks_row.get("failure_classes", "-"), cancel_errors=cancel_row.get("failure_classes", "-"))
    row.update(control_p50_us=control_row["p50_us"], control_p99_us=control_row["p99_us"],
               control_p999_us=control_row["p999_us"], control_failures=control_row["failures"])
    row["failures"] = sum(int(v) for k, v in row.items() if k.endswith("_failures"))
    row.update(tick_delivery_p99_us=loaded("tick_delivery"), release_p99_us=loaded("release"))
    # The figures above this line that are not the short requests' span the whole run; these are cut as theirs are.
    row.update(cut)
    # The load driver's streams add to what the server did, so what oha saw answered is only a floor for it.
    replied = short_row["passed"] + control_row["passed"] + (long_row["passed"] if long_row else 0)
    reasons = [f"failures {row['failures']}"] if row["failures"] else []
    if done["refused"]:
        reasons.append(f"refused {done['refused']}")
    if done["results"] < replied:
        reasons.append(f"results {done['results']} for {replied} replies")
    # The short requests are cut off at their deadline, over 256 connections; the other loads wait for their replies.
    reasons += filter(None, [verify.unplanned(short_row["aborted"], 256),
                             verify.unplanned(control_row["aborted"] + (long_row["aborted"] if long_row else 0), 0)])
    row.update(judged(reasons))
    return row


def driver_samples(path):
    """A load driver's samples by kind, each the time its operation began and its microseconds."""
    kinds = {}
    with open(path, encoding="ascii") as lines:
        for kind, at_ns, micros in (line.split() for line in lines):
            kinds.setdefault(kind, []).append((int(at_ns), float(micros)))
    return kinds


def post(addr, body):
    """One request, waited for."""
    urllib.request.urlopen(urllib.request.Request(f"http://{addr}/rpc", body.encode(),
                                                  {"content-type": "application/json"}), timeout=60).read()


def message(method, params):
    return json.dumps({"jsonrpc": "2.0", "id": 1, "method": method, "params": params}, separators=(",", ":"))


def work(rounds, slice_rounds=100_000):
    return message("work", {"rounds": rounds, "slice": slice_rounds})


def load(rate, connections, body, path="/rpc", ok="200"):
    return dict(rate=rate, connections=connections, body=body, path=path, ok=ok)


LIST = message("echo", {"tools": [{"name": f"tool-{n}", "description": "Look up one record by its identifier.",
                                   "inputSchema": {"type": "object", "properties": {"id": {"type": "string"}},
                                                   "required": ["id"]}} for n in range(24)]})
# A run's p99 rests on a hundredth of its control requests: CONTROL_RATE offers more of them where that decides.
# A request for a stream: the method decides how its frames come to the server's producer, and every one of them sends
# the same sixteen events.
STREAM = ECHO.replace('"echo"', '"stream"')
CONTROL = load(int(os.environ.get("CONTROL_RATE", "100")), 4, message("status", {}))
# No notification from the client: MCP 2026-07-28 has none over Streamable HTTP.
MCP = {"call": load(6200, 160, work(50_000)), "list": load(6200, 80, LIST),
       "progress": load(1600, 80, STREAM, path="/rpc/stream"), "control": CONTROL}
AGENT = {
    "a2a": {"send": load(20_000, 128, ECHO), "stream": load(2000, 64, STREAM, path="/rpc/stream"),
            "poll": load(10_000, 64, message("echo", {"id": "task-0001", "historyLength": 0})),
            "tool": load(500, 32, work(2_000_000)), "control": CONTROL},
    "mcp": MCP,
    "mcp-busy": {**MCP, "tool": load(120, 64, work(10_000_000))},
    # Handlers that compute without yielding, taking about one and three of the four workers.
    "mcp-long": {**MCP, "tool": load(100, 64, work(10_000_000, 0))},
    "mcp-heavy": {**MCP, "tool": load(300, 64, work(10_000_000, 0))},
}
CONNECTIONS, CANCELLING = 1000, 100
# The version of the loads above. Raise it whenever a request or a mix changes: rows of two versions are not compared.
# 1 is every `agent` row without it, whose `stream` and `progress` loads were answered with an error. 2 is those
# whose cancel times ran on for seconds after the loads had ended. 3 is those whose `mcp` shapes sent notifications.
WORKLOAD_VERSION = 4


def combined(total):
    """The a2a and mcp-long shapes offered to one server together, half of what grows with the rate to each, their
    computing calls at half their own rates and one control load."""
    families = [{k: v for k, v in AGENT[shape].items() if k not in ("control", "tool")} for shape in ("a2a", "mcp-long")]
    fixed_loads = {"control": CONTROL,
                   "tool": {**AGENT["a2a"]["tool"], "rate": 250, "connections": 16},
                   "busy": {**AGENT["mcp-long"]["tool"], "rate": 50, "connections": 32}}
    rate = (total - sum(v["rate"] for v in fixed_loads.values())) / 2
    free = CONNECTIONS - CANCELLING - sum(v["connections"] for v in fixed_loads.values())
    out = dict(fixed_loads)
    for index, family in enumerate(families):
        room = free // 2 + index * (free % 2)
        rates, connections = (sum(v[key] for v in family.values()) for key in ("rate", "connections"))
        for name, spec in family.items():
            out[name] = {**spec, "rate": round(spec["rate"] * rate / rates),
                         "connections": int(spec["connections"] * room / connections)}
        first = next(iter(family))
        out[first]["connections"] += room - sum(out[name]["connections"] for name in family)
    return out


def scaled(loads, total):
    """`loads` offered at `total` requests a second in all over CONNECTIONS connections, of which CANCELLING are the
    cancelling clients'. The control requests and the computing calls keep their rates and connections, so the computing
    stays what it was; the others grow in proportion."""
    kept = [k for k in ("control", "tool") if k in loads]
    grown = [k for k in loads if k not in kept]
    rate = (total - sum(loads[k]["rate"] for k in kept)) / sum(loads[k]["rate"] for k in grown)
    free = CONNECTIONS - CANCELLING - sum(loads[k]["connections"] for k in kept)
    share = free / sum(loads[k]["connections"] for k in grown)
    out = dict(loads)
    for k in grown:
        out[k] = {**loads[k], "rate": round(loads[k]["rate"] * rate), "connections": int(loads[k]["connections"] * share)}
    out[grown[0]]["connections"] += free - sum(out[k]["connections"] for k in grown)
    return out


AGENT.update({f"{shape}-{total // 1000}k": scaled(AGENT[shape], total)
              for shape in ("a2a", "mcp-long") for total in RATES if total})
# The streamed tool call alone, at the named thousands of them a second, beside the control requests.
for total in (18_600, 27_800):
    AGENT[f"mcp-stream-{round(total / 1000)}k"] = scaled({k: MCP[k] for k in ("progress", "control")},
                                                         total + CONTROL["rate"])
# Streams held open for the whole run, beside the connections of the load, for the cases that have them.
LIVE_STREAMS = 1000
for total in (t for t in RATES if t):
    AGENT[f"a2a-live-{total // 1000}k"] = AGENT[f"a2a-{total // 1000}k"]
    AGENT[f"combined-{total // 1000}k"] = combined(total)
    # The same load with its streams' frames all there when asked for, or handed over by another task, in place of the
    # producer waking itself before each.
    base = AGENT[f"a2a-live-{total // 1000}k"]
    for pace in ("ready", "woken"):
        body = base["stream"]["body"].replace('"stream"', f'"stream-{pace}"')
        AGENT[f"a2a-live-{total // 1000}k-{pace}"] = {**base, "stream": {**base["stream"], "body": body}}


# How often the strict check asks each load, and over how many connections.
STRICT, STRICT_CONNECTIONS = int(os.environ.get("STRICT", "200")), 8


def check(name, loads, scratch, live_case=False):
    """Every load of a case asked STRICT times, apart from any measurement: every reply read whole and held to the one
    correct answer, beside the cancelling clients and the held streams, and the server's counts equal to the clients'."""
    drain()
    process, addr = serve(name, scratch, 0)
    cancel = harness(addr, "cancel", CANCELLING, 2)
    live = None
    if live_case:
        live = subprocess.Popen(pinned(LOAD_CPUS, [load_binary, "live", addr, str(DURATION), str(LIVE_STREAMS), str(WARM)]),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment("tokio"))
        started.append(live)
    asked = [part for spec in loads.values() for part in (spec["path"], spec["body"])]
    strict = subprocess.Popen(
        pinned(LOAD_CPUS, [load_binary, "strict", addr, str(STRICT), str(STRICT_CONNECTIONS), *asked]),
        stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment("tokio"))
    started.append(strict)
    replied, cancelled = harness_row(strict), harness_row(cancel)
    streamed = harness_row(live) if live else None
    time.sleep(0.5)
    in_flight, entered, released = counters(addr)[:3]
    done = stop(process)
    passed = {kind: int(replied[kind]) for kind in ("unary", "notifications", "streams")}
    passed.update(events=int(streamed["events"]) if streamed else 0, aborted=0)
    reasons = [driver["errors"] for driver in (replied, cancelled, streamed) if driver and "errors" in driver]
    reasons += verify.agreed(
        {key: int(done[f"done_{key}"]) for key in
         ("results", "refused", "notified", "streams", "frames", "finals", "live_events")}, passed)
    if in_flight or entered != released:
        reasons.append(f"stranded {in_flight} leaked {entered - released}")
    unyielding = STRICT * sum('"slice":0' in spec["body"] for spec in loads.values())
    reasons += filter(None, [verify.handed_on(configuration[name]["given"], int(done["done_in_place"]), unyielding)])
    return {"done_in_place": int(done["done_in_place"]), "asked": STRICT * len(loads),
            **{f"passed_{kind}": passed[kind] for kind in ("unary", "notifications", "streams")},
            "live_events": passed["events"], "cancel_failures": cancelled["failures"], **judged(reasons)}


def agent(name, loads, scratch, live_case=False):
    drain()
    process, addr = serve(name, scratch, 0)
    events = {label: check_reply(addr, spec["path"], spec["body"])["events"] for label, spec in loads.items()}
    released_at = os.path.join(scratch, "cancel.txt")
    cancel = harness(addr, "cancel", CANCELLING, 2, seconds=DURATION + 1, samples=released_at)
    live_streams = LIVE_STREAMS if live_case else 0
    live = None
    if live_streams:
        live = subprocess.Popen(pinned(LOAD_CPUS, [load_binary, "live", addr, str(DURATION - 0.5), str(live_streams), str(WARM)]),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment("tokio"))
        started.append(live)
    records = {label: os.path.join(scratch, f"{label}.db") for label in loads}
    running = {label: oha(addr, spec["connections"], spec["rate"], DURATION, body=spec["body"], path=spec["path"],
                          threads=min(8, max(2, spec["rate"] // 8000)), record=records[label])
               for label, spec in loads.items()}
    asked = [part for spec in loads.values() for part in (spec["path"], spec["body"])]
    probe = subprocess.Popen(pinned(LOAD_CPUS, [load_binary, "probe", addr, str(DURATION), *asked]),
                             stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment("tokio"))
    started.append(probe)
    time.sleep(WARM)
    window_from = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
    before, sched_before = stats(addr), scheduling(process.pid)
    began = time.monotonic()
    idle, _ = machine()
    time.sleep(max(0.0, DURATION - WARM - 0.5 - (time.monotonic() - began)))
    after, sched_after = stats(addr), scheduling(process.pid)
    window_to = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
    seen = {label: oha_row(running[label], loads[label]["ok"]) for label in loads}
    for label, got in seen.items():
        got.update(run_p99_us=got["p99_us"], **steady(records[label], running[label].reply_bytes, loads[label]["ok"]))
    cancelled = harness_row(cancel)
    streamed = harness_row(live) if live else None
    probed = harness_row(probe)
    # Nothing is offered now: what is still running or was never released has been left behind.
    time.sleep(0.5)
    in_flight, entered, released = counters(addr)[:3]
    done = stop(process)
    elapsed, cpu, served = (b - a for a, b in zip(before, after))
    row = {"load": "agent", "offered_per_s": sum(spec["rate"] for spec in loads.values()) + verify.OWN_RATE,
           "active": CANCELLING + sum(spec["connections"] for spec in loads.values()),
           "server_cores": round(cpu / elapsed, 3), "cpu_us_per_op": round(cpu / served, 3), "idle_pct": idle,
           "per_s": round(served / elapsed * 1e6), "aborted": sum(got["aborted"] for got in seen.values()),
           "rate_ratio": round(min(seen[k]["per_s"] / loads[k]["rate"] for k in loads), 3)}
    for label, got in seen.items():
        if events[label]:
            row[f"{label}_events"] = events[label]
        row.update({f"{label}_samples": got["samples"], f"{label}_p50_us": got["p50_us"], f"{label}_p99_us": got["p99_us"],
                    f"{label}_p999_us": got["p999_us"], f"{label}_run_p99_us": got["run_p99_us"],
                    f"{label}_failures": got["failures"]})
    if streamed:
        row.update(live_streams=live_streams, live_per_s=streamed["per_s"], live_p50_us=streamed["delivery_p50_us"],
                   live_p99_us=streamed["delivery_p99_us"], live_late_p50_us=streamed["late_p50_us"],
                   live_late_p99_us=streamed["late_p99_us"], live_due_p50_us=streamed["due_p50_us"],
                   live_due_p99_us=streamed["due_p99_us"], live_events=streamed["events"],
                   live_outstanding=streamed["outstanding"],
                   # A stream that never sent all that was due has events in no other figure.
                   live_failures=int(streamed["failures"]) + int(streamed["unfinished"]))
    releases = verify.within(driver_samples(released_at).get("release", []), window_from, window_to)
    row.update(release_p50_us=at(releases, 0.5), release_samples=len(releases),
               cancel_unstarted=cancelled.get("unstarted", "-"))
    row.update(release_p99_us=at(releases, 0.99), cancel_failures=cancelled["failures"],
               cancel_errors=cancelled.get("failure_classes", "-"),
               errors=",".join(f"{k}:{v['errors']}" for k, v in seen.items() if v["errors"] != "-") or "-")
    row["failures"] = sum(int(v) for k, v in row.items() if k.endswith("_failures"))
    row.update(stranded=in_flight, leaked=entered - released, **scheduling_row(sched_before, sched_after))
    # What passed, by kind: the loads', the probe's and the checks'.
    passed = {kind: int(probed[kind]) for kind in ("unary", "notifications", "streams")}
    for label, got in seen.items():
        passed["streams" if events[label] else "notifications" if loads[label]["ok"] == "202" else "unary"] += got["passed"]
    for reply in checked.values():
        passed["streams" if reply["events"] else "unary" if reply["bytes"] else "notifications"] += 1
    passed.update(events=int(streamed["events"]) if streamed else 0, aborted=row["aborted"])
    in_place = int(done["done_in_place"])
    done = {key: int(done[f"done_{key}"]) for key in
            ("results", "refused", "notified", "streams", "frames", "finals", "live_events")}
    invalid = [f"failures {row['failures']}"] if row["failures"] else []
    invalid += filter(None, [verify.overanswered(row["per_s"], row["offered_per_s"])])
    invalid += [driver["errors"] for driver in (cancelled, streamed) if driver and "errors" in driver]
    if int(probed["failures"]):
        invalid.append(f"probe {probed['failures']}")
    invalid += verify.agreed(done, passed)
    unyielding = sum(got["passed"] for label, got in seen.items() if '"slice":0' in loads[label]["body"])
    invalid += filter(None, [verify.handed_on(configuration[name]["given"], in_place, unyielding)])
    if not releases:
        invalid.append("no cancellation in the window")
    invalid += filter(None, [verify.unplanned(row["aborted"], 0)])
    wrong = sum(got["wrong_lengths"] for got in seen.values())
    if wrong:
        invalid.append(f"wrong lengths {wrong}")
    if in_flight or entered != released:
        invalid.append(f"stranded {in_flight} leaked {entered - released}")
    row.update(done_in_place=in_place)
    row.update(probed=sum(int(probed[kind]) for kind in ("unary", "notifications", "streams", "failures")),
               **{f"done_{key}": value for key, value in done.items()},
               validated="no" if invalid else "yes", invalid=",".join(invalid) or "-")
    return row


cases, one = {"ceiling": (CEILING, ceiling), "fixed": ({str(r): r for r in RATES}, fixed),
              "mixed": (MIXED, mixed), "agent": (AGENT, agent),
              "check": (AGENT, check)}[study]
def williams(k):
    """Orders of 0..k-1 in which each comes in every place, and straight after every other, equally often: a Williams
    design, of k orders when k is even and 2k when it is odd. Runs take them in turn."""
    first = [(n + 1) // 2 if n % 2 else (k - n // 2) % k for n in range(k)]
    orders = [[(x + shift) % k for x in first] for shift in range(k)]
    return orders + [order[::-1] for order in orders] if k % 2 and k > 1 else orders


names = list(servers)
ORDERS = williams(len(names))
if RUNS % len(ORDERS):
    print(f"the order is balanced when RUNS is a multiple of {len(ORDERS)}; it is {RUNS}", file=sys.stderr)
with tempfile.TemporaryDirectory() as scratch, open(out, "a", encoding="utf-8") as rows:
    for run in range(1, RUNS + 1):
        # The servers of one case stay adjacent, in an order that changes from run to run.
        turns = [(case, position, names[index]) for case in cases if not ONLY or case in ONLY
                 for position, index in enumerate(ORDERS[(run - 1) % len(ORDERS)])]
        for name, position, server in turns:
            started.clear()
            try:
                live = {"live_case": True} if name.startswith(("a2a-live-", "combined-")) else {}
                result = one(server, cases[name], scratch, **live)
            except Exception as error:  # A case that cannot run is evidence, not the end of the study.
                result = {"error": repr(error)[:400]}
                for process in started:
                    if process.poll() is None:
                        process.kill()
            if study in ("mixed", "agent") and "error" not in result:
                result["workload"] = name  # What summary.py groups by.
            head = {"case": name, "server": server, "run": run, "position": position,
                    "workload_version": WORKLOAD_VERSION, **configuration.get(server, {})}
            line = "\t".join(f"{k}={v}" for k, v in {**head, **result}.items())
            print(line, file=rows, flush=True)
            print(line, flush=True)
