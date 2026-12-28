#!/usr/bin/env bash
# Every Rust block in docs/workloads/ is a copy of a marked part of an example, which is compiled and run. A block is
# named by the comment before it, `<!-- snippet: PATH#NAME -->`, and the part by `// snippet:begin NAME` and
# `// snippet:end NAME` in PATH. `--write` copies the parts into the documents; without it a difference fails.
set -euo pipefail
cd "$(dirname "$0")/.."
python3 -I - "${1:-}" <<'PY'
import glob, re, sys, textwrap

write = sys.argv[1] == "--write"
block = re.compile(r"(<!-- snippet: (\S+)#(\S+) -->\n```rust\n)(.*?)(```\n)", re.S)
failed, checked = [], 0

def part(path, name):
    lines = open(path).read().splitlines()
    begin = [i for i, line in enumerate(lines) if line.strip() == f"// snippet:begin {name}"]
    end = [i for i, line in enumerate(lines) if line.strip() == f"// snippet:end {name}"]
    if len(begin) != 1 or len(end) != 1 or end[0] <= begin[0] + 1:
        sys.exit(f"FAIL: {path} does not mark one part named {name}")
    return textwrap.dedent("\n".join(lines[begin[0] + 1 : end[0]])) + "\n"

for doc in sorted(glob.glob("docs/workloads/*.md")):
    text = open(doc).read()
    named = list(block.finditer(text))
    if len(named) != len(re.findall(r"^```rust", text, re.M)):
        failed.append(f"{doc}: a Rust block names no snippet")
    checked += len(named)
    copied = block.sub(lambda m: m[1] + part(m[2], m[3]) + m[5], text)
    if copied != text:
        if write:
            open(doc, "w").write(copied)
        else:
            failed.append(f"{doc}: differs from its source; run scripts/check-snippets.sh --write")

if checked == 0:
    failed.append("no snippet was found")
for line in failed:
    print("FAIL:", line)
if not failed:
    print(f"ok: {checked} snippets match their source")
sys.exit(1 if failed else 0)
PY
