#!/usr/bin/env python3
"""What limits request throughput on one machine, and what long computations do to short requests. macOS only.

Usage: ceiling.py ceiling|mixed OUT.tsv LOAD_BINARY NAME=SERVER_BINARY[:DRIVER]...

A server named `tokio` runs on the tokio backend; any other on native worker-local-handoff with DRIVER (reactor-home).
LOAD_BINARY is this package built for tokio: it drives the harness loads, so they cost every server the same. `oha`, a
load generator that shares no code with these crates, must be on the path. RUNS (3), DURATION (6), CASES (a
comma-separated subset).

`ceiling` varies, one at a time, the connections, the load processes, the offered rate, keep-alive and the number of
independent server and load pairs, and adds two processes beside the load that either only compute (`spin`) or send
loopback datagrams nothing reads (`udp`): a limit in the shared loopback path falls to the second and not the first.
`server_cores` and `load_cores` are CPU used by each side between two samples,
`kernel_task` and `idle` the machine's; `served` is what the servers counted over their lives and `answered` what oha
counted, which agree when the reported rate is real.

`mixed` runs short requests, ticking streams, cancellations and long computing requests against one server at once.
The short requests come from oha at a fixed rate, and their latency is reported for each second of the run.
"""
import json
import os
import re
import subprocess
import sys
import tempfile
import time

study, out, load_binary, *named = sys.argv[1:]
servers = {}
for item in named:
    name, _, path = item.partition("=")
    path, _, driver = path.partition(":")
    servers[name] = (path, driver or "reactor-home")
RUNS = int(os.environ.get("RUNS", "3"))
DURATION = int(os.environ.get("DURATION", "6"))
ONLY = [c for c in os.environ.get("CASES", "").split(",") if c]
SERVER_WORKERS = "4"
ECHO = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "echo", "params": {
    "tenant": "acme", "message": {"role": "user", "messageId": "m-0001", "parts": [
        {"kind": "text", "text": "Summarise the quarterly report and list the three largest risks."}]},
    "configuration": {"acceptedOutputModes": ["text/plain", "application/json"], "historyLength": 10}}},
    separators=(",", ":"))


def environment(backend, driver=None):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TURUL_", "METER"))}
    env["TURUL_BACKEND"] = backend
    if driver:
        env.update(TURUL_RT_NATIVE_CANDIDATE="worker-local-handoff", TURUL_RT_NATIVE_DRIVER=driver)
    return env


def drain():
    for _ in range(90):
        closing = subprocess.run("netstat -an -p tcp | grep -c TIME_WAIT", shell=True, capture_output=True, text=True)
        if int(closing.stdout.strip() or 0) < 500:
            return
        time.sleep(1)


def serve(name, scratch, index):
    path, driver = servers[name]
    env = environment("tokio") if name == "tokio" else environment("native", driver)
    process = subprocess.Popen([path, "serve", SERVER_WORKERS], stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                               text=True, env=env)
    return process, process.stdout.readline().split()[1]


def stop(process):
    said, _ = process.communicate("\n", timeout=60)
    return dict(f.split("=", 1) for f in said.strip().splitlines()[-1].split("\t") if "=" in f)


def cpu_seconds(pid):
    clock = subprocess.run(["ps", "-o", "time=", "-p", str(pid)], capture_output=True, text=True).stdout.strip()
    if not clock:
        return 0.0
    total = 0.0
    for part in clock.split(":"):
        total = total * 60 + float(part)
    return total


def machine():
    """(idle %, kernel_task %) over one second."""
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


def harness(addr, workload, active, threads, rate=0, seconds=DURATION, long_env=None):
    env = environment("tokio")
    env["TURUL_RPC_CONNECT_MS"] = "1500"
    command = [load_binary, "load", addr, workload, str(seconds), str(active), str(threads)]
    if rate:
        command.append(str(rate))
    return subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.PIPE, text=True, env=env)


def harness_row(process):
    said, _ = process.communicate(timeout=180)
    return dict(f.split("=", 1) for f in said.strip().splitlines()[-1].split("\t") if "=" in f)


def oha(addr, connections, rate=0, seconds=DURATION, keepalive=True, body=ECHO, threads=8, output="json"):
    command = ["oha", "--no-tui", "-z", f"{seconds}s", "-c", str(connections), "-m", "POST", "-d", body,
               "-H", "content-type: application/json", "-t", "10s", "--worker-threads", str(threads),
               "--output-format", output]
    if rate:
        command += ["-q", str(rate), "--latency-correction"]
    if not keepalive:
        command.append("--disable-keepalive")
    return subprocess.Popen(command + [f"http://{addr}/rpc"], stdout=subprocess.PIPE, stderr=subprocess.PIPE,
                            text=True)


def oha_row(process):
    said, _ = process.communicate(timeout=180)
    report = json.loads(said)
    latency = report["latencyPercentiles"]
    statuses = report["statusCodeDistribution"]
    errors = {k: v for k, v in report["errorDistribution"].items() if "deadline" not in k}
    micros = lambda key: round(latency[key] * 1e6) if latency.get(key) is not None else 0
    return {"per_s": report["summary"]["requestsPerSec"], "p50_us": micros("p50"), "p99_us": micros("p99"),
            "p999_us": micros("p99.9"), "answered": sum(statuses.values()),
            "failures": sum(errors.values()) + sum(v for k, v in statuses.items() if k != "200"),
            "errors": ";".join(f"{k}:{v}" for k, v in errors.items()) or "-"}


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


# Rounds of the `work` method's loop, at about a nanosecond each, and how many such requests arrive a second.
MIXED = {"none": (0, 0), "long2ms": (2_000_000, 500), "long10ms": (10_000_000, 150),
         "long40ms": (40_000_000, 40), "overload": (10_000_000, 600)}
SHORT_RATE = 30_000
LONG_AT, LONG_FOR, RUN_FOR = 2, 4, 10


def seconds_of(csv_text):
    """For each whole second of a run, the sorted latencies in microseconds of the requests that started in it."""
    header, *lines = csv_text.strip().splitlines()
    names = header.split(",")
    start, total = names.index("request-start"), names.index("request-duration")
    by_second = {}
    for line in lines:
        fields = line.split(",")
        by_second.setdefault(int(float(fields[start])), []).append(float(fields[total]) * 1e6)
    return {second: sorted(values) for second, values in by_second.items()}


def at(values, fraction):
    return round(values[min(len(values) - 1, int(len(values) * fraction))]) if values else "-"


def mixed(name, spec, scratch):
    rounds, rate = spec
    drain()
    process, addr = serve(name, scratch, 0)
    # The streams and cancellations run around the whole of the measured traffic.
    ticks = harness(addr, "ticks", 200, 2, seconds=RUN_FOR + 2)
    cancel = harness(addr, "cancel", 100, 2, seconds=RUN_FOR + 2)
    time.sleep(2)
    short = oha(addr, 256, SHORT_RATE, RUN_FOR, output="csv")
    long = None
    if rounds:
        time.sleep(LONG_AT)
        body = json.dumps({"jsonrpc": "2.0", "id": 1, "method": "work", "params": {"rounds": rounds}})
        long = oha(addr, 64, rate, LONG_FOR, body=body, threads=2)
    server_cores, _, idle, kernel = sample([process.pid], [], 3)
    said, _ = short.communicate(timeout=180)
    windows = seconds_of(said)
    long_row = oha_row(long) if long else None
    ticks_row, cancel_row = harness_row(ticks), harness_row(cancel)
    stop(process)
    during = sorted(v for s in range(LONG_AT, LONG_AT + LONG_FOR) for v in windows.get(s, []))
    after = sorted(v for s in range(LONG_AT + LONG_FOR + 1, RUN_FOR) for v in windows.get(s, []))
    row = {
        "server_cores": round(server_cores, 2), "idle_pct": idle, "kernel_task_pct": kernel,
        "short_answered": sum(map(len, windows.values())),
    }
    for label, values in (("during", during), ("after", after)):
        row.update({f"short_{label}_p50_us": at(values, 0.5), f"short_{label}_p99_us": at(values, 0.99),
                    f"short_{label}_p999_us": at(values, 0.999)})
    row["short_p99_by_second"] = ",".join(str(at(windows[s], 0.99)) for s in sorted(windows))
    if long_row:
        row.update(long_per_s=round(long_row["per_s"]), long_p50_us=long_row["p50_us"],
                   long_p99_us=long_row["p99_us"], long_failures=long_row["failures"])
    for label, seen in (("tick", ticks_row), ("cancel", cancel_row)):
        row.update({f"{label}_per_s": seen["per_s"], f"{label}_p99_us": seen["p99_us"],
                    f"{label}_failures": seen["failures"]})
    row.update(tick_errors=ticks_row.get("failure_classes", "-"), cancel_errors=cancel_row.get("failure_classes", "-"))
    row.update(tick_delivery_p99_us=ticks_row["delivery_p99_us"], release_p99_us=cancel_row["release_p99_us"])
    return row


cases, one = (CEILING, ceiling) if study == "ceiling" else (MIXED, mixed)
order = [(c, s) for c in cases if not ONLY or c in ONLY for s in servers]
with tempfile.TemporaryDirectory() as scratch, open(out, "a", encoding="utf-8") as rows:
    for run in range(1, RUNS + 1):
        for index, (name, server) in enumerate(order):
            # The servers of one case stay adjacent and swap places from run to run.
            if run % 2 == 0:
                name, server = order[index + len(servers) - 1 - 2 * (index % len(servers))]
            try:
                result = one(server, cases[name], scratch)
            except Exception as error:  # A case that cannot run is evidence, not the end of the study.
                result = {"error": repr(error)[:300]}
            line = "\t".join(f"{k}={v}" for k, v in {"case": name, "server": server, "run": run, **result}.items())
            print(line, file=rows, flush=True)
            print(line, flush=True)
