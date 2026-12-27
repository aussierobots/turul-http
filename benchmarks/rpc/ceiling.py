#!/usr/bin/env python3
"""What limits request throughput on one machine, and what long computations do to short requests. macOS and Linux.

Usage: ceiling.py ceiling|fixed|mixed|agent OUT.tsv LOAD_BINARY NAME=SERVER_BINARY[:DRIVER][,KEY=VALUE]...

A server whose name starts with `tokio` runs on the tokio backend; any other on native worker-local-handoff with DRIVER
(reactor-home), or, with DRIVER `default`, on native with no setting at all, which is its default. Each KEY=VALUE sets TURUL_RT_TOKIO_KEY or TURUL_RT_NATIVE_KEY for that server (a KEY starting TURUL_ is
set as written, as TURUL_RPC_COMPUTE_WORKERS; TURUL_RPC_TASK_CLASSES=1 spawns `work` calls with the computing class and
TURUL_RPC_CONTROL_CLASS=1 the control probe's `status` calls with the control class, both off otherwise): `CANDIDATE=reference`,
`TURN=adaptive:1000`, `EVENT_INTERVAL=7` (which needs a tokio binary built with turul-rt-tokio's `tuning`).
LOAD_BINARY is this package built for tokio: it drives the harness loads, so they cost every server the same. `oha`, a
load generator that shares no code with these crates, must be on the path. RUNS (3), DURATION (6), CASES (a
comma-separated subset), WARM (2).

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
a control probe; `mcp` is tool calls, a large list reply, notifications, streamed progress and the probe; `mcp-busy`
adds 10 ms tool calls that yield, and `mcp-long` and
`mcp-heavy` ones that do not. Cancelling clients run beside each; `stranded` and `leaked` count what the server still
holds after the load. `cores` is the server's CPU over one window of its own
`/stats`; `rate_ratio` is the lowest of answered rate over offered among the loads. `a2a-50k`, `mcp-long-100k` and the
like are those shapes offered at RATES requests a second in all over 1,000 connections, the control requests and the
computing calls at their own rates.

Rows of each pair by run in `summary.py --base tokio`.

Cores. On Linux, SERVER_CPUS and LOAD_CPUS (`taskset` lists) pin the server and everything that loads it, and each
row of `fixed` or `agent` records them and the server's context switches a second; WORKERS (4) is its worker count.
SERVER_CPUS is a mask its threads may move within: WORKER_CPUS also gives each worker thread one processor of its own.
macOS cannot pin, so on a machine with two levels of core such a row says what share of the server's CPU time was on the
faster one, `server_fast_core_pct`.

Two machines (`fixed` only): REMOTE is a command prefix that runs a server elsewhere, such as "ssh user@host", BIND
the address it listens on there, and each SERVER_BINARY a path on that machine. The servers then accept connections
from the network: use a private one.
"""
import ctypes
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
DURATION = int(os.environ.get("DURATION", "6"))
WARM = float(os.environ.get("WARM", "2"))
ONLY = [c for c in os.environ.get("CASES", "").split(",") if c]
SERVER_WORKERS = os.environ.get("WORKERS", "4")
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


def time_wait():
    if LINUX:
        count = 0
        for table in ("/proc/net/tcp", "/proc/net/tcp6"):
            if os.path.exists(table):
                with open(table, encoding="ascii") as lines:
                    count += sum(line.split()[3] == "06" for line in list(lines)[1:])
        return count
    closing = subprocess.run("netstat -an -p tcp | grep -c TIME_WAIT", shell=True, capture_output=True, text=True)
    return int(closing.stdout.strip() or 0)


# Linux keeps a closed connection for a minute. Each run's server has a port of its own, so an earlier run's
# connections take no port from it, and runs back to back level off at about 20,000: a lower limit only adds a wait.
TIME_WAIT_LIMIT = 30_000 if LINUX else 500


def drain():
    for _ in range(90):
        if time_wait() < TIME_WAIT_LIMIT:
            return
        time.sleep(1)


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
    row = {"workers": SERVER_WORKERS}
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


def serve(name, scratch, index):
    path, backend, settings = servers[name]
    env = environment(backend, settings)
    command = [path, "serve", SERVER_WORKERS]
    if BIND:
        env["TURUL_RPC_BIND"] = BIND
    if REMOTE:
        # The environment does not travel with the command.
        command = REMOTE + ["env", *(f"{k}={v}" for k, v in env.items() if k.startswith("TURUL_")), *command]
    if not REMOTE:
        command = pinned(SERVER_CPUS, command)
    process = subprocess.Popen(command, stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=env)
    addr = process.stdout.readline().split()[1]
    if WORKER_CPUS:
        try:
            pin_workers(process.pid)
        except Exception:
            process.kill()
            raise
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
    return subprocess.Popen(pinned(LOAD_CPUS, command), stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)


def harness_row(process):
    said, _ = process.communicate(timeout=180)
    return dict(f.split("=", 1) for f in said.strip().splitlines()[-1].split("\t") if "=" in f)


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
    return subprocess.Popen(pinned(LOAD_CPUS, command + [f"http://{addr}{path}"]), stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True)


def oha_row(process, ok="200"):
    said, _ = process.communicate(timeout=180)
    report = json.loads(said)
    latency = report["latencyPercentiles"]
    statuses = report["statusCodeDistribution"]
    aborted = sum(v for k, v in report["errorDistribution"].items() if "deadline" in k)
    errors = {k: v for k, v in report["errorDistribution"].items() if "deadline" not in k}
    micros = lambda key: round(latency[key] * 1e6) if latency.get(key) is not None else 0
    refused = {f"status {k}": v for k, v in statuses.items() if k != ok}
    return {"per_s": report["summary"]["requestsPerSec"], "p50_us": micros("p50"), "p99_us": micros("p99"),
            "p999_us": micros("p99.9"), "answered": sum(statuses.values()),
            "failures": sum(errors.values()) + sum(refused.values()),
            "errors": ";".join(f"{k}:{v}" for k, v in {**errors, **refused}.items()) or "-", "aborted": aborted}


def steady(record, ok="200"):
    """p50, p99 and p99.9 in µs of the requests in `record` scheduled within the window CPU is sampled over: after the
    first WARM seconds, and before the last half second. Only replies with the status `ok` count: a refusal is quick."""
    with sqlite3.connect(record) as rows:
        took = sorted(d for (d,) in rows.execute(
            "SELECT duration FROM oha WHERE COALESCE(start_latency_correction, start) >= ?"
            " AND COALESCE(start_latency_correction, start) < ? AND status = ?", (WARM, DURATION - 0.5, int(ok))))
    os.remove(record)
    micros = [d * 1e6 for d in took]
    return {key: at(micros, fraction) for key, fraction in (("p50_us", 0.5), ("p99_us", 0.99), ("p999_us", 0.999))}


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
    served = sum(int(stop(process).get("served", 0)) for process, _ in started)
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
    row.update(run_p99_us=row["p99_us"], **steady(record))
    served_life = int(stop(process).get("served", 0))
    elapsed, cpu, served = (b - a for a, b in zip(before, after))
    return {
        "workload": "echo", "load": "offered" if rate else "closed", "offered_per_s": rate, "active": 1000,
        "per_s": round(served / elapsed * 1e6), "cpu_us_per_op": round(cpu / served, 3),
        "cores": round(cpu / elapsed, 3), "window_s": round(elapsed / 1e6, 3),
        "p50_us": row["p50_us"], "p99_us": row["p99_us"], "p999_us": row["p999_us"],
        "run_p99_us": row["run_p99_us"],
        "failures": row["failures"], "aborted": row["aborted"], "answered": row["answered"],
        "served_life": served_life, "errors": row["errors"], **scheduling_row(sched_before, sched_after),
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


def seconds_of(csv_text):
    """For each whole second of a run, the sorted latencies in microseconds of the requests that started in it, and how
    many were not answered 200."""
    header, *lines = csv_text.strip().splitlines()
    names = header.split(",")
    start, total = names.index("request-start"), names.index("request-duration")
    status = names.index("status")
    by_second, refused = {}, 0
    for line in lines:
        fields = line.split(",")
        refused += fields[status] != "200"
        by_second.setdefault(int(float(fields[start])), []).append(float(fields[total]) * 1e6)
    return {second: sorted(values) for second, values in by_second.items()}, refused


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
    ticks = harness(addr, "ticks", 200, 2, TICK_RATE, seconds=RUN_FOR + 2, samples=tick_samples)
    cancel = harness(addr, "cancel", 100, 2, seconds=RUN_FOR + 2, samples=cancel_samples)
    time.sleep(2)
    control = oha(addr, 4, CONTROL_RATE, RUN_FOR, body=ECHO.replace('"echo"', '"status"'), threads=1,
                  record=control_record)
    # The short requests' seconds are counted from here, and so are every other stream's.
    began_ns = time.clock_gettime_ns(time.CLOCK_MONOTONIC)
    short = oha(addr, 256, SHORT_RATE, RUN_FOR, output="csv", wait=False)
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
    said, _ = short.communicate(timeout=180)
    last = stats(addr)
    windows, short_failures = seconds_of(said)
    control_row = oha_row(control)
    ticks_row, cancel_row = harness_row(ticks), harness_row(cancel)
    stop(process)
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
        with open(path, encoding="ascii") as lines:
            for kind, at_ns, micros in (line.split() for line in lines):
                stream = label if kind == "op" else f"{label}_delivery" if kind == "delivery" else "release"
                taken.setdefault(stream, []).append((int(at_ns), float(micros)))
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
    for label, seen in (("tick", ticks_row), ("cancel", cancel_row)):
        row.update({f"{label}_per_s": seen["per_s"], f"{label}_p99_us": seen["p99_us"],
                    f"{label}_failures": seen["failures"]})
    row.update(tick_errors=ticks_row.get("failure_classes", "-"), cancel_errors=cancel_row.get("failure_classes", "-"))
    row.update(control_p50_us=control_row["p50_us"], control_p99_us=control_row["p99_us"],
               control_p999_us=control_row["p999_us"], control_failures=control_row["failures"])
    row["failures"] = sum(int(v) for k, v in row.items() if k.endswith("_failures"))
    row.update(tick_delivery_p99_us=ticks_row["delivery_p99_us"], release_p99_us=cancel_row["release_p99_us"])
    # The figures above this line that are not the short requests' span the whole run; these are cut as theirs are.
    row.update(cut)
    return row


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
NOTIFY = json.dumps({"jsonrpc": "2.0", "method": "notify", "params": {"progressToken": "p-1", "progress": 1}})
# A run's p99 rests on a hundredth of its control requests: CONTROL_RATE offers more of them where that decides.
CONTROL = load(int(os.environ.get("CONTROL_RATE", "100")), 4, message("status", {}))
MCP = {"call": load(4000, 128, work(50_000)), "list": load(4000, 64, LIST),
       "notify": load(5000, 64, NOTIFY, ok="202"), "progress": load(1000, 64, ECHO, path="/rpc/stream"),
       "control": CONTROL}
AGENT = {
    "a2a": {"send": load(20_000, 128, ECHO), "stream": load(2000, 64, ECHO, path="/rpc/stream"),
            "poll": load(10_000, 64, message("echo", {"id": "task-0001", "historyLength": 0})),
            "tool": load(500, 32, work(2_000_000)), "control": CONTROL},
    "mcp": MCP,
    "mcp-busy": {**MCP, "tool": load(120, 64, work(10_000_000))},
    # Handlers that compute without yielding, taking about one and three of the four workers.
    "mcp-long": {**MCP, "tool": load(100, 64, work(10_000_000, 0))},
    "mcp-heavy": {**MCP, "tool": load(300, 64, work(10_000_000, 0))},
}
CONNECTIONS, CANCELLING = 1000, 100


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
# Streams held open for the whole run, beside the connections of the load, for the cases that have them.
LIVE_STREAMS = 1000
for total in (t for t in RATES if t):
    AGENT[f"a2a-live-{total // 1000}k"] = AGENT[f"a2a-{total // 1000}k"]
    AGENT[f"combined-{total // 1000}k"] = combined(total)


def agent(name, loads, scratch, live_case=False):
    drain()
    process, addr = serve(name, scratch, 0)
    cancel = harness(addr, "cancel", CANCELLING, 2, seconds=DURATION + 1)
    live_streams = LIVE_STREAMS if live_case else 0
    live = None
    if live_streams:
        live = subprocess.Popen(pinned(LOAD_CPUS, [load_binary, "live", addr, str(DURATION), str(live_streams)]),
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=environment("tokio"))
    records = {label: os.path.join(scratch, f"{label}.db") for label in loads}
    running = {label: oha(addr, spec["connections"], spec["rate"], DURATION, body=spec["body"], path=spec["path"],
                          threads=min(8, max(2, spec["rate"] // 8000)), record=records[label])
               for label, spec in loads.items()}
    time.sleep(WARM)
    before, sched_before = stats(addr), scheduling(process.pid)
    began = time.monotonic()
    idle, _ = machine()
    time.sleep(max(0.0, DURATION - WARM - 0.5 - (time.monotonic() - began)))
    after, sched_after = stats(addr), scheduling(process.pid)
    seen = {label: oha_row(running[label], loads[label]["ok"]) for label in loads}
    for label, got in seen.items():
        got.update(run_p99_us=got["p99_us"], **steady(records[label], loads[label]["ok"]))
    cancelled = harness_row(cancel)
    streamed = harness_row(live) if live else None
    # Nothing is offered now: what is still running or was never released has been left behind.
    time.sleep(0.5)
    in_flight, entered, released = counters(addr)[:3]
    stop(process)
    elapsed, cpu, served = (b - a for a, b in zip(before, after))
    row = {"load": "agent", "offered_per_s": sum(spec["rate"] for spec in loads.values()),
           "active": CANCELLING + sum(spec["connections"] for spec in loads.values()),
           "server_cores": round(cpu / elapsed, 3), "cpu_us_per_op": round(cpu / served, 3), "idle_pct": idle,
           "per_s": round(served / elapsed * 1e6), "aborted": sum(got["aborted"] for got in seen.values()),
           "rate_ratio": round(min(seen[k]["per_s"] / loads[k]["rate"] for k in loads), 3)}
    for label, got in seen.items():
        row.update({f"{label}_p50_us": got["p50_us"], f"{label}_p99_us": got["p99_us"],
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
    row.update(release_p50_us=cancelled["release_p50_us"])
    row.update(release_p99_us=cancelled["release_p99_us"], cancel_failures=cancelled["failures"],
               cancel_errors=cancelled.get("failure_classes", "-"),
               errors=",".join(f"{k}:{v['errors']}" for k, v in seen.items() if v["errors"] != "-") or "-")
    row["failures"] = sum(int(v) for k, v in row.items() if k.endswith("_failures"))
    row.update(stranded=in_flight, leaked=entered - released, **scheduling_row(sched_before, sched_after))
    return row


cases, one = {"ceiling": (CEILING, ceiling), "fixed": ({str(r): r for r in RATES}, fixed),
              "mixed": (MIXED, mixed), "agent": (AGENT, agent)}[study]
order = [(c, s) for c in cases if not ONLY or c in ONLY for s in servers]
with tempfile.TemporaryDirectory() as scratch, open(out, "a", encoding="utf-8") as rows:
    for run in range(1, RUNS + 1):
        for index, (name, server) in enumerate(order):
            # The servers of one case stay adjacent and swap places from run to run.
            if run % 2 == 0:
                name, server = order[index + len(servers) - 1 - 2 * (index % len(servers))]
            try:
                live = {"live_case": True} if name.startswith(("a2a-live-", "combined-")) else {}
                result = one(server, cases[name], scratch, **live)
            except Exception as error:  # A case that cannot run is evidence, not the end of the study.
                result = {"error": repr(error)[:300]}
            if study in ("mixed", "agent") and "error" not in result:
                result["workload"] = name  # What summary.py groups by.
            line = "\t".join(f"{k}={v}" for k, v in {"case": name, "server": server, "run": run, **result}.items())
            print(line, file=rows, flush=True)
            print(line, flush=True)
