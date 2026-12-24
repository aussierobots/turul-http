#!/usr/bin/env python3
"""Where a server's thread samples fall (wall clock, not CPU time): self time of every frame in the output of macOS `sample`, grouped by owner.

Usage: samples.py SAMPLE_FILE

`kevent` is shown apart: a sample cannot tell a thread blocked in it from one polling. Other waits are `(blocked)`.
"""
import re, sys, collections
text = open(sys.argv[1]).read()
tree = text[text.index("Call graph:"):text.index("Total number in stack")]
nodes = []  # [depth, count, name, lib, children]
stack = []
self_ = collections.Counter()
def close(node): self_[(node[2], node[3])] += max(0, node[1] - node[4])
for line in tree.splitlines():
    m = re.match(r"^([\s+!:|]*)(\d+)\s+(.*?)(?:\s+\(in ([^)]+)\).*)?$", line)
    if not m: continue
    depth, n, name, lib = len(m.group(1)), int(m.group(2)), m.group(3), m.group(4) or "?"
    while stack and stack[-1][0] >= depth: close(stack.pop())
    if name.startswith("Thread_"): continue
    if stack: stack[-1][4] += n
    stack.append([depth, n, name, lib, 0])
while stack: close(stack.pop())
rows = [(n, l, v) for (n, l), v in self_.items() if v]
waits = ("__psynch_cvwait", "__semwait_signal", "semaphore_wait_trap", "read", "__psynch_mutexwait", "mach_msg2_trap")
groups = collections.Counter()
for name, lib, n in rows:
    if name in waits: groups["(blocked)"] += n; continue
    if name == "kevent": groups["(kevent: blocked or polling)"] += n; continue
    if "14turul_http_rpc" in name[:60] and "JsonRpcHandler" in name: g = "tool computation (the handler)"
    elif name in ("__sendto", "__recvfrom", "close", "writev", "__accept", "shutdown") or name.startswith("kevent"): g = "socket syscalls"
    elif "malloc" in lib or "malloc" in name or name.endswith("free"): g = "allocator"
    elif lib.startswith("libsystem_platform"): g = "memmove/memcmp"
    elif lib.startswith("libsystem"): g = "other system"
    else:
        first = re.search(r"\d+(turul_http_rpc|turul_rpc\w*|turul_http|turul_sse|turul_rt\w*|hyper|http_body\w*|http|serde_json|serde|async_task|concurrent_queue|bytes|httparse|alloc|core|std)", name)
        first = first.group(1) if first else "other"
        # A generic of a library instantiated here is counted for the library that defines it.
        g = {"alloc": "collections (BTreeMap, Vec)", "serde": "serde_json", "serde_json": "serde_json", "turul_rpc": "turul-rpc"}.get(first, "turul-rpc" if first.startswith("turul_rpc") else "runtime" if first.startswith(("turul_rt", "async_task", "concurrent_queue")) else first)
    groups[g] += n
busy = sum(v for k, v in groups.items() if not k.startswith("("))
rest = busy - groups["tool computation (the handler)"]
print(f"samples not in a known wait {busy}; without the computation {rest}")
for k, v in groups.most_common():
    share = "" if k.startswith("(") or k.startswith("tool") else f"  {100*v/rest:5.1f}% of the rest"
    print(f"  {v:6d}  {k}{share}")
