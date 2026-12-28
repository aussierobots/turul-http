#!/usr/bin/env python3
"""Server scaling: each server with 1 to 4 workers, and as several single-worker processes sharing the load, at a
constant number of connections and a constant offered load. macOS only (`ps -M`, `/usr/bin/time -l`).

Usage: scaling.py OUT.tsv LOAD_BINARY NAME=SERVER_BINARY[:DRIVER][,KEY=VALUE]...

A server whose name starts with `tokio` runs on the tokio backend; any other on native worker-local-handoff with DRIVER
(reactor-home). Each KEY=VALUE sets TURUL_RT_TOKIO_KEY or TURUL_RT_NATIVE_KEY for that server. LOAD_BINARY is this
package built for tokio: it drives every load, so a load is the same for every server. At an offered rate tokio's timer
probably releases arrivals in bursts, and latency is then mostly the load's. METER=1 counts socket calls and
connection moves, and its rows are not for comparing CPU. RUNS (3), DURATION (5), ACTIVE (1000), CONFIGS, LOADS
("0 75000"), LOAD_PROCESSES (one for each server process).

A config "NxW" is N server processes of W workers, sharing connections and load. LOAD_THREADS (8) is divided among
the load processes; load_cores is the CPU they used, to show when the load is the limit. rate_ratio is the requests
finished for each one offered.

Per-thread CPU is what each thread used between two samples inside the measured window, as system+user seconds, the
busiest first. per_worker counts the requests each serving thread answered over the server's life.
"""
import os
import re
import subprocess
import sys
import tempfile
import time

out, load_binary, *named = sys.argv[1:]
servers = {}
for item in named:
    name, _, path = item.partition("=")
    path, *settings = path.split(",")
    path, _, driver = path.partition(":")
    backend = "tokio" if name.startswith("tokio") else "native"
    chosen = {} if backend == "tokio" else {"CANDIDATE": "worker-local-handoff", "DRIVER": driver or "reactor-home"}
    chosen.update(setting.split("=", 1) for setting in settings)
    servers[name] = (path, backend, {f"TURUL_RT_{backend.upper()}_{k}": v for k, v in chosen.items()})
RUNS = int(os.environ.get("RUNS", "3"))
DURATION = int(os.environ.get("DURATION", "5"))
ACTIVE = int(os.environ.get("ACTIVE", "1000"))
CONFIGS = os.environ.get("CONFIGS", "1 2 3 4 4x1").split()
LOADS = [int(x) for x in os.environ.get("LOADS", "0 75000").split()]
CONNECT_MS = 2000
LOAD_THREADS = int(os.environ.get("LOAD_THREADS", "8"))
METER = bool(os.environ.get("METER"))
LOAD_PROCESSES = int(os.environ.get("LOAD_PROCESSES", "0"))


def environment(backend, settings):
    env = {k: v for k, v in os.environ.items() if not k.startswith(("TURUL_", "METER"))}
    env.update(TURUL_RPC_CONNECT_MS=str(CONNECT_MS), TURUL_BACKEND=backend, **settings)
    if METER:
        env["TURUL_RPC_METER_SOCKETS"] = "1"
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
    binary, backend, settings = servers[server]
    drain()
    started = []
    for i in range(count):
        report = os.path.join(scratch, f"time{i}")
        process = subprocess.Popen(["/usr/bin/time", "-l", "-o", report, binary, "serve", str(workers)],
                                   stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True, env=environment(backend, settings))
        # The server says how it was set up before it says where it listens.
        while (said := process.stdout.readline().split()) and said[0] != "listening":
            pass
        address = said[1]
        pid = int(subprocess.run(["pgrep", "-P", str(process.pid)], capture_output=True, text=True).stdout.split()[0])
        started.append((process, address, pid, report))
    load_env = environment("tokio", {})
    load_env.pop("TURUL_RPC_METER_SOCKETS", None)
    processes = LOAD_PROCESSES or count
    if processes % count:
        sys.exit(f"{processes} load processes cannot be shared among {count} servers")
    loads = []
    for index in range(processes):
        address = started[index % count][1]
        command = [load_binary, "load", address, "concurrent", str(DURATION), str(ACTIVE // processes),
                   str(max(1, LOAD_THREADS // processes))]
        if rate:
            command.append(str(rate // processes))
        loads.append(subprocess.Popen(command, stdout=subprocess.PIPE, text=True, env=load_env))
    time.sleep(CONNECT_MS / 1000 + 1.5)
    before = [threads(pid) for _, _, pid, _ in started]
    loading = [threads(load.pid) for load in loads]
    time.sleep(DURATION - 2)
    after = [threads(pid) for _, _, pid, _ in started]
    load_cores = sum(sum(a) - sum(b) for was, load in zip(loading, loads) for b, a in zip(was, threads(load.pid))) / (
        DURATION - 2)
    rows = [fields(load.communicate(timeout=120)[0].strip().splitlines()[-1]) for load in loads]
    stopped, reports = [], []
    for process, _, _, report in started:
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
        # Each load reads its whole server, so a server shared by several loads is counted that many times.
        "cores": round(sum(c / w for c, w in zip(number("window_cpu_s"), number("window_s"))) / (processes // count), 3),
        "rate_ratio": round(sum(number("per_s")) / rate, 4) if rate else "-",
        "p50_us": round(max(number("p50_us"))),
        "p99_us": round(max(number("p99_us"))),
        "failures": int(sum(number("failures"))),
        "errors": ",".join(sorted({row.get("failure_classes", "-") for row in rows} - {"-", ""})) or "-",
        "load_processes": processes,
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
    order = [(s, c, r) for r in LOADS for c in CONFIGS for s in servers]
    for run in range(1, RUNS + 1):
        for server, config, rate in order:
            row = one(server, config, rate, run, scratch)
            print(row, file=rows, flush=True)
            print(row, flush=True)
        order = order[1:] + order[:1]
