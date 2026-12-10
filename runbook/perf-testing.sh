#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

PROFILE=debug
CARGO_FLAGS=""
for arg in "$@"; do
    case "$arg" in
        --release)
            PROFILE=release
            CARGO_FLAGS="--release"
            ;;
        --debug)
            ;;
        *)
            echo "usage: $0 [--debug|--release]" >&2
            exit 2
            ;;
    esac
done

for command in cargo python3 tmux; do
    if ! command -v "$command" >/dev/null 2>&1; then
        echo "missing required command: $command" >&2
        exit 1
    fi
done

BIN="${HALBARAD_BIN:-$ROOT/target/$PROFILE/halbarad}"
LOG="${HALBARAD_PERF_LOG:-$(mktemp -t halbarad-perf.XXXXXX.log)}"
SOCK="halbarad-perf-$$"
SESSION="halbarad-perf"

cleanup() {
    tmux -L "$SOCK" kill-server 2>/dev/null || true
}
trap cleanup EXIT

cargo build ${CARGO_FLAGS:+"$CARGO_FLAGS"} --quiet

echo "== synthetic ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_keypress_to_render_timing \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^keypress_to_render:/p'

echo "== diagnostics ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_diagnostics_throughput \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^events:/p;/^enqueue:/p;/^drain:/p;/^total:/p;/^throughput:/p'

echo "== emission allocations ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_emission_allocations \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^emission_/p'

echo "== frame load ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_frame_timing_under_diagnostics_load \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^frame_timing_/p'

echo "== trace ($PROFILE) =="
rm -f "$LOG"
tmux -L "$SOCK" new-session -d -s "$SESSION" -x 100 -y 30 \
    "cd '$ROOT' && HALBARAD_LOG='$LOG' RUST_LOG=halbarad::latency=trace '$BIN'"

sleep 1
tmux -L "$SOCK" send-keys -t "$SESSION" 'hello' Enter
sleep 0.2
tmux -L "$SOCK" send-keys -t "$SESSION" 'look' Enter
sleep 0.2
tmux -L "$SOCK" send-keys -t "$SESSION" '/stream 40' Enter
sleep 0.5
tmux -L "$SOCK" send-keys -t "$SESSION" '/quit' Enter

for _ in $(seq 1 50); do
    tmux -L "$SOCK" has-session -t "$SESSION" 2>/dev/null || break
    sleep 0.1
done
tmux -L "$SOCK" kill-server 2>/dev/null || true

python3 - "$LOG" <<'PY'
import math
import re
import sys
from collections import defaultdict

path = sys.argv[1]
pattern = re.compile(r'metric="([^"]+)" duration_us=(\d+)(.*)')
groups = defaultdict(list)

with open(path, encoding="utf-8", errors="replace") as log:
    for line in log:
        match = pattern.search(line)
        if not match:
            continue
        metric, duration, rest = match.groups()
        key = metric
        if metric == "server_event_to_render":
            kind = re.search(r'event_kind="([^"]+)"', rest)
            key = f"{metric}:{kind.group(1) if kind else 'unknown'}"
        groups[key].append(int(duration))

if not groups:
    sys.exit(f"no latency metrics in {path}")


def percentile(samples, q):
    rank = max(0, min(len(samples) - 1, math.ceil(len(samples) * q) - 1))
    return samples[rank]


for key in sorted(groups):
    samples = sorted(groups[key])
    n = len(samples)
    print(
        f"{key}: n={n}"
        f" p50_duration_us={percentile(samples, 0.50)}"
        f" p95_duration_us={percentile(samples, 0.95)}"
        f" p99_duration_us={percentile(samples, 0.99)}"
        f" max_duration_us={samples[-1]}"
    )
PY

echo "trace_log=$LOG"
