#!/usr/bin/env bash
# Run from a VT or SSH session that survives compositor exit.
set -euo pipefail

pid=${1:-}
seconds=${2:-300}
if [[ $# -gt 2 || ! $pid =~ ^[1-9][0-9]*$ || ! $seconds =~ ^[1-9][0-9]*$ ]]; then
    echo "Usage: $0 FRAME_PID [SECONDS]" >&2
    exit 2
fi
if [[ ! -r /proc/$pid/comm || $(<"/proc/$pid/comm") != tessera ]]; then
    echo "PID $pid is not a running tessera compositor" >&2
    exit 1
fi

# The task generating the signal can be outside the target process. Filter on
# the tracepoint's destination PID instead of perf's sampling process (-p).
filter="pid == $pid && (sig == $(kill -l XCPU) || sig == $(kill -l KILL))"
echo "Tracing frame PID $pid for $seconds seconds" >&2
perf record -a --no-buildid -g --kernel-callchains -o - \
    -e signal:signal_generate --filter "$filter" \
    -- sleep "$seconds" |
    perf script --ns -i -
