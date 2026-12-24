#!/usr/bin/env bash
# Host and toolchain record, printed as TSV key/value. Every result file cites it.
set -euo pipefail
printf 'key\tvalue\n'
printf 'revision\t%s\n' "$(git -C "$(dirname "$0")" rev-parse HEAD)"
printf 'dirty_files\t%s\n' "$(git -C "$(dirname "$0")" status --porcelain | wc -l | tr -d ' ')"
# The runtime crates are built from the sibling checkout, which moves on its own.
runtime="$(dirname "$0")/../../turul-rt"
printf 'turul_rt_revision\t%s\n' "$(git -C "$runtime" rev-parse HEAD)"
printf 'turul_rt_dirty_files\t%s\n' "$(git -C "$runtime" status --porcelain | wc -l | tr -d ' ')"
printf 'kernel\t%s\n' "$(uname -srm)"
printf 'hostname\t%s\n' "$(hostname)"
if [ "$(uname -s)" = Darwin ]; then
    printf 'os\t%s %s\n' "$(sw_vers -productName)" "$(sw_vers -productVersion)"
    printf 'computer_name\t%s\n' "$(scutil --get ComputerName 2>/dev/null || echo n/a)"
    printf 'hw_model\t%s\n' "$(sysctl -n hw.model)"
    printf 'cpu\t%s\n' "$(sysctl -n machdep.cpu.brand_string 2>/dev/null || sysctl -n hw.model)"
    printf 'logical_cpus\t%s\n' "$(sysctl -n hw.logicalcpu)"
    printf 'performance_cores\t%s\n' "$(sysctl -n hw.perflevel0.logicalcpu 2>/dev/null || echo n/a)"
    printf 'memory_bytes\t%s\n' "$(sysctl -n hw.memsize)"
else
    printf 'os\t%s\n' "$(. /etc/os-release 2>/dev/null && echo "$PRETTY_NAME" || echo n/a)"
    printf 'cpu\t%s\n' "$(lscpu | sed -n 's/^Model name: *//p' | paste -sd' ' -)"
    printf 'logical_cpus\t%s\n' "$(nproc --all)"
    printf 'memory_bytes\t%s\n' "$(awk '/^MemTotal/ {print $2 * 1024}' /proc/meminfo)"
    printf 'governor\t%s\n' "$(cat /sys/devices/system/cpu/cpu*/cpufreq/scaling_governor 2>/dev/null | sort -u | paste -sd, - || true)"
    printf 'smt\t%s\n' "$(cat /sys/devices/system/cpu/smt/control 2>/dev/null || echo n/a)"
    printf 'somaxconn\t%s\n' "$(cat /proc/sys/net/core/somaxconn)"
fi
printf 'rustc_stable\t%s\n' "$(rustc +stable --version)"
printf 'rustc_nightly\t%s\n' "$(rustc +nightly --version 2>/dev/null || echo n/a)"
printf 'cargo_stable\t%s\n' "$(cargo +stable --version)"
