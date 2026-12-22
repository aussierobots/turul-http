#!/usr/bin/env python3
"""Server scaling: each server with 1 to 4 workers, and as several single-worker processes sharing the load, at a
constant number of connections and a constant offered load. macOS only (`ps -M`, `/usr/bin/time -l`).

Usage: scaling.py OUT.tsv TOKIO_BINARY NAME=NATIVE_BINARY...

The tokio binary is also the load for saturated runs and the first native binary for offered ones, as in run.sh. A
native server is worker-local-handoff, with the reactor-home driver unless its NAME=BINARY:DRIVER says otherwise. METER=1 counts socket calls and connection moves,
and its rows are not for comparing CPU. RUNS (3), DURATION (5), ACTIVE (1000), CONFIGS, LOADS ("0 75000").

A config "NxW" is N server processes of W workers, sharing connections and load. LOAD_THREADS (8) is divided among
the load processes, one a server; load_cores is the CPU they used, to show when the load is the limit.

Per-thread CPU is what each thread used between two samples inside the measured window, as system+user seconds, the
busiest first. per_worker counts the requests each serving thread answered over the server's life.
"""
import os
import re
import subprocess
import sys
import tempfile
import time

out, tokio, *natives = sys.argv[1:]
natives = dict(n.split("=", 1) for n in natives)
# NAME=BINARY:DRIVER names a native driver other than reactor-home.
drivers = {name: path.partition(":")[2] or "reactor-home" for name, path in natives.items()}
natives = {name: path.partition(":")[0] for name, path in natives.items()}
RUNS = int(os.environ.get("RUNS", "3"))
DURATION = int(os.environ.get("DURATION", "5"))
ACTIVE = int(os.environ.get("ACTIVE", "1000"))
CONFIGS = os.environ.get("CONFIGS", "1 2 3 4 4x1").split()
LOADS = [int(x) for x in os.environ.get("LOADS", "0 75000").split()]
CONNECT_MS = 2000
LOAD_THREADS = int(os.environ.get("LOAD_THREADS", "8"))
METER = bool(os.environ.get("METER"))


def environment(server):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TURUL_", "METER"))}
    env["TURUL_RPC_CONNECT_MS"] = str(CONNECT_MS)
    if METER:
        env["TURUL_RPC_METER_SOCKETS"] = "1"
    if server == "tokio":
        env["TURUL_BACKEND"] = "tokio"
    else:
        env.update(TURUL_BACKEND="native", TURUL_RT_NATIVE_CANDIDATE="worker-local-handoff",
                   TURUL_RT_NATIVE_DRIVER=drivers.get(server, "reactor-home"))
    return env


def drain():
    for _ in range(90):
        closing = subprocess.run("netstat -an -p tcp | grep -c TIME_WAIT", shell=True, capture_output=True, text=True)
        if int(closing.stdout.strip() or 0) < 8000:
            return
        time.sleep(1)


def seconds(clock):
    minutes, rest = clock.split(":")
    return int(minutes) * 60 + float(rest)


def threads(pid):
    """(system, user) seconds of each thread, in the order ps lists them."""
    listing = subprocess.run(["ps", "-M", str(pid)], capture_output=True, text=True).stdout.splitlines()[1:]
    rows = []
    for line in listing:
        times = re.findall(r"(?<![\d:.])(\d+:\d\d\.\d\d)", line)
        if len(times) >= 2:
            rows.append((seconds(times[0]), seconds(times[1])))
    return rows


def fields(line):
    return dict(f.split("=", 1) for f in line.rstrip("\n").split("\t") if "=" in f)


def counted(text, what):
    return int(re.search(r"(\d+)\s+" + what, text).group(1))


def one(server, config, rate, run, scratch):
    count, workers = map(int, config.split("x")) if "x" in config else (1, int(config))
    binary = tokio if server == "tokio" else natives[server]
    drain()
    servers = []
    for i in range(count):
        report = os.path.join(scratch, f"time{i}")
        process = subprocess.Popen(["/usr/bin/time", "-l", "-o", report, binary, "serve", str(workers)],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=environment(server))
        address = process.stdout.readline().split()[1]
        pid = int(subprocess.run(["pgrep", "-P", str(process.pid)], capture_output=True, text=True).stdout.split()[0])
        servers.append((process, address, pid, report))
    driver = "tokio" if rate == 0 else next(iter(natives))
    load_env = environment(driver)
    load_env.pop("TURUL_RPC_METER_SOCKETS", None)
    load_env.pop("TURUL_RT_NATIVE_DRIVER", None)
    if rate:
        load_env.pop("TURUL_RT_NATIVE_CANDIDATE", None)
    load_binary = tokio if rate == 0 else natives[driver]
    loads = []
    for _, address, _, _ in servers:
        command = [load_binary, "load", address, "concurrent", str(DURATION), str(ACTIVE // count), str(max(1, LOAD_THREADS // count))]
        if rate:
            command.append(str(rate // count))
        loads.append(subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=load_env))
    time.sleep(CONNECT_MS / 1000 + 1.5)
    before = [threads(pid) for _, _, pid, _ in servers]
    loading = [threads(load.pid) for load in loads]
    time.sleep(DURATION - 2)
    after = [threads(pid) for _, _, pid, _ in servers]
    load_cores = sum(sum(a) - sum(b) for was, load in zip(loading, loads) for b, a in zip(was, threads(load.pid))) / (
        DURATION - 2)
    rows = [fields(load.communicate(timeout=120)[0].strip().splitlines()[-1]) for load in loads]
    stopped, reports = [], []
    for process, _, _, report in servers:
        said, _ = process.communicate("\n", timeout=60)
        stopped.append(fields(said.strip().splitlines()[-1]))
        with open(report, encoding="utf-8") as text:
            reports.append(text.read())
    used = sorted(((a[0] - b[0], a[1] - b[1]) for was, now in zip(before, after) for b, a in zip(was, now)),
                  key=sum, reverse=True)
    number = lambda name: [float(row[name]) for row in rows]
    operations = sum(number("window_ops"))
    cpu = sum(number("window_cpu_s"))
    life = sum(p * (w + 1) for p, w in zip(number("per_s"), number("window_s")))
    result = {
        "server": server, "config": config, "offered_per_s": rate, "run": run, "meter": int(METER),
        "per_s": round(sum(number("per_s"))),
        "cpu_us_per_op": round(cpu / operations * 1e6, 3),
        "cores": round(sum(c / w for c, w in zip(number("window_cpu_s"), number("window_s"))), 3),
        "p50_us": round(max(number("p50_us"))),
        "p99_us": round(max(number("p99_us"))),
        "failures": int(sum(number("failures"))),
        "load_threads": LOAD_THREADS,
        "load_cores": round(load_cores, 2),
    }
    times = [re.search(r"([\d.]+) real\s+([\d.]+) user\s+([\d.]+) sys", text) for text in reports]
    result.update(
        user_s=round(sum(float(t.group(2)) for t in times), 2),
        sys_s=round(sum(float(t.group(3)) for t in times), 2),
        kinstr_per_op=round(sum(counted(t, "instructions retired") for t in reports) / life / 1000, 2),
        kcycles_per_op=round(sum(counted(t, "cycles elapsed") for t in reports) / life / 1000, 2),
        switches=sum(counted(t, "voluntary context switches") + counted(t, "involuntary context switches")
                     for t in reports),
        thread_sys_user=",".join(f"{s:.2f}+{u:.2f}" for s, u in used if s + u >= 0.01),
        per_worker="/".join(s.get("per_worker", "-") for s in stopped),
    )
    if METER:
        for name in ("writes", "reads", "pending", "connection_moves"):
            result[name] = int(sum(number(name)))
    return "\t".join(f"{k}={v}" for k, v in result.items())


with tempfile.TemporaryDirectory() as scratch, open(out, "w", encoding="utf-8") as rows:
    servers = ["tokio", *natives]
    order = [(s, c, r) for r in LOADS for c in CONFIGS for s in servers]
    for run in range(1, RUNS + 1):
        for server, config, rate in order:
            row = one(server, config, rate, run, scratch)
            print(row, file=rows, flush=True)
            print(row, flush=True)
        order = order[1:] + order[:1]
