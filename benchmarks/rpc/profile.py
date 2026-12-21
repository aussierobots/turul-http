#!/usr/bin/env python3
"""Shares of the on-CPU samples of an Instruments Time Profiler export, by kind of work.

Usage: profile.py EXPORT.xml [SYMBOLS]

EXPORT.xml is `xctrace export` of a trace's `time-profile` table. Prints `category<TAB>share` lines, largest first; with
SYMBOLS, instead that many of each category's commonest symbols as `category<TAB>share<TAB>symbol`, where the symbol is
the one at the top of the stack and, after ` < `, the first caller of it that is not the system's. A
sample counts once, by the first rule that its stack meets: what the thread is doing at the top of the stack if that is
a system call or memory work, and otherwise the nearest caller that belongs to a known layer.
"""
import subprocess
import sys
import xml.etree.ElementTree as ElementTree
from collections import Counter

WRITE = {"write", "__write_nocancel", "writev", "__writev_nocancel", "send", "sendto", "__sendto", "__sendto_nocancel",
         "sendmsg", "__sendmsg", "__sendmsg_nocancel"}
READ = {"read", "__read_nocancel", "readv", "recv", "recvfrom", "__recvfrom", "__recvfrom_nocancel", "recvmsg"}
CONNECTION = {"accept", "__accept", "close", "__close_nocancel", "connect", "__connect", "shutdown", "__shutdown",
              "socket", "__socket", "setsockopt", "__setsockopt", "fcntl", "__fcntl", "ioctl", "__ioctl"}
CLOCK = {"mach_absolute_time", "mach_continuous_time", "clock_gettime", "clock_gettime_nsec_np"}
POLL = {"kevent", "kevent64", "kevent_qos", "__kevent", "poll", "select"}
SIGNAL = ("__psynch_", "__ulock_", "swtch", "thread_switch", "semaphore_", "__semwait", "sched_yield", "_pthread_cond",
          "_pthread_mutex", "pthread_cond", "pthread_mutex", "os_unfair_lock", "_os_unfair_lock")
# A caller's symbol, by the layer it belongs to; the first that matches any frame, going outward from the top, wins.
LAYERS = [
    ("locks and wake-up", ("unpark", "Waker", "::wake", "notify", "Notifier")),
    ("reactor", ("polling::", "async_io::", "mio::", "tokio::runtime::io", "reactor", "Reactor")),
    ("JSON", ("serde_json", "serde::", "core::fmt", "itoa::", "ryu::", "zmij::", "alloc::fmt")),
    ("SSE", ("turul_sse",)),
    ("RPC dispatch", ("turul_rpc",)),
    ("HTTP protocol", ("hyper::", "httparse", "http::", "bytes::")),
    ("HTTP adapter", ("turul_http::", "<turul_http::")),
    ("handler and load", ("turul_http_rpc",)),
    ("scheduler", ("turul_rt", "async_task", "tokio::", "async_channel", "concurrent_queue", "event_listener")),
]


def category(frames):
    """The kind of work of one sample, from `(symbol, binary)` pairs with the top of the stack first."""
    name, binary = frames[0]
    if name in CLOCK:
        return "clock reads"
    if name in WRITE:
        return "socket write"
    if name in READ:
        return "socket read"
    if name in CONNECTION:
        return "connection setup"
    if binary == "libsystem_malloc.dylib" or name.startswith(("__rust_alloc", "__rust_dealloc", "__rust_realloc", "__rdl_")):
        return "allocation"
    if name.startswith(("_platform_mem", "memcpy", "memmove", "memset", "bzero", "memcmp")):
        return "copying and comparing"
    if name in POLL:
        # The same system call waits for events, registers interest and wakes another thread; only the frames just
        # above it say which, and those further out name wakers whatever the thread is doing.
        waking = any(s == "notify" or s.endswith(("::notify", "::wake")) for s, _ in frames[1:8])
        return "locks and wake-up" if waking else "reactor"
    if name.startswith(SIGNAL):
        return "locks and wake-up"
    for symbol, _ in frames:
        for layer, markers in LAYERS:
            if any(marker in symbol for marker in markers):
                return layer
    return "other"


def samples(path):
    root = ElementTree.parse(path).getroot()
    # An element that repeats is written once with an `id` and referred to by it afterwards.
    by_id = {element.get("id"): element for element in root.iter() if element.get("id") is not None}

    def resolved(element):
        return by_id[element.get("ref")] if element.get("ref") is not None else element

    for row in root.iter("row"):
        weight, stack = row.find("weight"), row.find("tagged-backtrace")
        if weight is None or stack is None:
            continue
        frames = []
        for frame in resolved(stack).iter("frame"):
            frame = resolved(frame)
            binary = frame.find("binary")
            frames.append((frame.get("name", ""), resolved(binary).get("name", "") if binary is not None else ""))
        if frames:
            yield int(resolved(weight).text), frames


def symbol(frames):
    """The top of the stack and, if that is the system's, the nearest caller that is not."""
    name, binary = frames[0]
    if not binary.startswith(("libsystem_", "dyld")):
        return name
    caller = next((frame for frame, owner in frames[1:] if not owner.startswith(("libsystem_", "dyld"))), "")
    return f"{name} < {caller}"


def demangled(stacks):
    """The stacks with Rust symbols readable, as the markers and the reader need them."""
    names = sorted({name for _, frames in stacks for name, _ in frames})
    out = subprocess.run(["xcrun", "llvm-cxxfilt"], input="\n".join(names), capture_output=True, text=True, check=True)
    readable = dict(zip(names, out.stdout.split("\n"), strict=False))
    return [(weight, [(readable[name], binary) for name, binary in frames]) for weight, frames in stacks]


def main():
    total, symbols = Counter(), Counter()
    for weight, frames in demangled(list(samples(sys.argv[1]))):
        kind = category(frames)
        total[kind] += weight
        symbols[kind, symbol(frames)] += weight
    everything = sum(total.values())
    if not everything:
        sys.exit("no samples in the export")
    wanted = int(sys.argv[2]) if len(sys.argv) > 2 else 0
    for name, weight in total.most_common():
        if not wanted:
            print(f"{name}\t{weight / everything:.4f}")
            continue
        for (_, top), count in Counter({key: n for key, n in symbols.items() if key[0] == name}).most_common(wanted):
            print(f"{name}\t{count / everything:.4f}\t{top}")


if __name__ == "__main__":
    main()
