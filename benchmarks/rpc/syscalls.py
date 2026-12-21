"""Tallies the system calls in an Instruments System Trace export, by name, for each socket write.

Usage: syscalls.py SYSCALL.xml. Prints, tab-separated, a call's name, how many times it was made and how many times for
each `sendto`. A `kevent` is named by its change count: 0 waits for events, 1 wakes the poller, 2 changes interest.
"""
import collections
import sys
import xml.etree.ElementTree as ET

ids = {}
schema = None
counts = collections.Counter()


def resolve(element):
    return ids[element.get("ref")] if element.get("ref") is not None else element


def value(element):
    return (element.get("fmt") or element.text or "").strip()


for _, element in ET.iterparse(sys.argv[1]):
    if element.get("id") is not None:
        ids[element.get("id")] = element
    if element.tag == "schema":
        schema = [column.findtext("mnemonic") for column in element.findall("col")]
    elif element.tag == "row":
        row = {name: resolve(cell) for name, cell in zip(schema, list(element))}
        call = value(row["call"])
        if call == "kevent":
            counts[f"kevent nchanges={int(value(row['arg3']), 16)}"] += 1
        elif call in ("recvfrom", "sendto"):
            counts[f"{call} {'would block' if value(row['errno']) == '0x23' else 'ok'}"] += 1
        else:
            counts[call] += 1

writes = counts["sendto ok"]
if not writes:
    sys.exit("no socket writes in the trace")
for call, count in counts.most_common():
    if count / writes >= 0.005:
        print(f"{call}\t{count}\t{count / writes:.3f}")
