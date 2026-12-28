#!/usr/bin/env python3
"""Summarises rows written by run.sh: each server's medians, and its ratios to a base server.

Usage: summary.py [--base SERVER] TSV...

Every percentile is in microseconds. `stream_*` and `progress_*` are requests answered with a stream; `event_*` are the
events of streams that are held open.

A ratio pairs the two servers' runs of the same number, which run.sh interleaves, so that drift of the machine falls on
both. It is the geometric mean of the pairs' ratios, with a 95% confidence interval from the t distribution.
"""
import collections
import math
import statistics
import sys

# Two-sided 95% points of the t distribution, by degrees of freedom.
T95 = [12.71, 4.30, 3.18, 2.78, 2.57, 2.45, 2.36, 2.31, 2.26, 2.23, 2.20, 2.18, 2.16, 2.14, 2.13, 2.12, 2.11, 2.10,
       2.09, 2.09]
COLUMNS = [("per_s", "per_s"), ("cpu_us_per_op", "cpu_us"), ("p99_us", "p99_us"), ("service_p99_us", "svc_p99"), ("kinstr_per_op", "kinstr"),
           ("p50_us", "p50_us"), ("p999_us", "p999_us"), ("short_during_p50_us", "short_p50"),
           ("short_during_p99_us", "short_p99"), ("short_during_p999_us", "short_p999"),
           ("control_p99_us", "control_p99"), ("tick_delivery_p99_us", "tick_p99"), ("release_p99_us", "release_p99"),
           ("server_cores", "cores"), ("rate_ratio", "rate"), ("server_switches_per_s", "switches"),
           ("control_p50_us", "control_p50"), ("control_samples", "control_n"), ("release_p50_us", "release_p50"),
           ("live_p50_us", "event_p50"), ("live_p99_us", "event_p99"), ("live_late_p99_us", "event_late_p99")] + [
    (f"{load}_{point}_us", f"{load}_{point}") for load in ("send", "stream", "poll", "tool", "call", "list", "notify",
                                                          "progress") for point in ("p50", "p99")]


def instructions_per_operation(row):
    """Thousands of instructions the serving process retired an operation, over its whole life: the warm-up second runs
    at the window's rate, and the start and the connections are the same for every server."""
    try:
        operations = float(row["per_s"]) * (float(row["window_s"]) + 1)
        row["kinstr_per_op"] = str(round(float(row["instructions"]) / operations / 1000, 3))
    except (KeyError, ValueError, ZeroDivisionError):
        pass


def number(row, name):
    try:
        return float(row[name])
    except (KeyError, ValueError):
        return None


def ratio(pairs):
    logs = [math.log(a / b) for a, b in pairs]
    mean = statistics.fmean(logs)
    if len(logs) < 2:
        return f"{math.exp(mean):.3f}"
    half = T95[min(len(logs) - 1, len(T95)) - 1] * statistics.stdev(logs) / math.sqrt(len(logs))
    return f"{math.exp(mean):.3f} [{math.exp(mean - half):.3f}, {math.exp(mean + half):.3f}]"


def main(arguments):
    base = "tokio"
    if arguments[:1] == ["--base"]:
        base, arguments = arguments[1], arguments[2:]
    if not arguments:
        sys.exit(__doc__)
    studies = collections.defaultdict(lambda: collections.defaultdict(dict))
    failures = collections.Counter()
    for path in arguments:
        with open(path, encoding="utf-8") as rows:
            for line in rows:
                row = dict(field.split("=", 1) for field in line.rstrip("\n").split("\t") if "=" in field)
                if "error" in row:  # A case that could not run has no figures.
                    print(f"error: {row.get('case')} {row.get('server')} run {row.get('run')}: {row['error']}")
                    continue
                # Version 1's `stream` and `progress` loads were answered with an error: their figures are of that.
                if "workload_version" not in row and row.get("load") == "agent":
                    row = {k: v for k, v in row.items() if not k.startswith(("stream_", "progress_"))}
                if "workload_version" in row and row.get("validated") != "yes":  # Nor has one whose work was not shown to be done.
                    print(f"invalid: {row.get('case')} {row.get('server')} run {row.get('run')}: {row.get('invalid')}")
                    continue
                instructions_per_operation(row)
                # Two versions of a load are never pooled.
                study = (row.get("workload_version", "1"), row["workload"], row["load"], row["offered_per_s"], row["active"])
                studies[study][row["server"]][int(row["run"])] = row
                failures[study, row["server"]] += int(row["failures"])
    for study, servers in sorted(studies.items()):
        print("workload_version={} workload={} load={} offered_per_s={} active={}".format(*study))
        for server, runs in servers.items():
            cells = [f"  {server:36} n={len(runs):2} failures={failures[study, server]}"]
            for name, label in COLUMNS:
                values = [v for v in (number(r, name) for r in runs.values()) if v is not None]
                if not values:
                    continue
                cell = f"{label}={statistics.median(values):g}"
                if server != base and base in servers:
                    pairs = [(number(runs[n], name), number(servers[base][n], name))
                             for n in runs if n in servers[base]]
                    pairs = [(a, b) for a, b in pairs if a and b]
                    if pairs:
                        cell += f" ({ratio(pairs)})"
                cells.append(cell)
            print("  ".join(cells))


if __name__ == "__main__":
    main(sys.argv[1:])
