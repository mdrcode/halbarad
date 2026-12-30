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

if ! command -v cargo >/dev/null 2>&1; then
    echo "missing required command: cargo" >&2
    exit 1
fi

cargo build ${CARGO_FLAGS:+"$CARGO_FLAGS"} --quiet

echo "== synthetic ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_keypress_to_render_timing \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^pty_keypress_to_render:/p'

echo "== diagnostics ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_diagnostics_throughput \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^events:/p;/^enqueue:/p;/^drain:/p;/^total:/p;/^throughput:/p'

echo "== protocol event overhead ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_protocol_event_overhead \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^protocol_event_/p'

echo "== resize replay ($PROFILE) =="
# Keep the debug profile a short smoke; large retention cases run in release.
# The benchmark sets resize_replay_lines to each case's line count so it
# measures full replay scaling rather than the 5k-line production window.
if [ "$PROFILE" = debug ]; then
    RESIZE_LINES="0,100,1000,10000"
else
    RESIZE_LINES="0,100,1000,10000,50000,100000"
fi
HALBARAD_TEST_PERF_RESIZE_LINES="$RESIZE_LINES" \
    cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_resize_replay \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^renderer_resize_replay:/p'

echo "== resize storm ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_resize_storm \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^renderer_resize_storm:/p'

 echo "== transcript push ($PROFILE) =="
 cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_transcript_push \
     -- --ignored --nocapture 2>&1 \
     | sed -n '/^transcript_push:/p'

echo "== transcript retention truncation ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_transcript_retention_truncation \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^transcript_retention_truncation:/p'

echo "== server flood ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_keypress_to_render_under_server_flood \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^pty_keypress_to_render_load_/p'

echo "== trace ($PROFILE) =="
cargo test ${CARGO_FLAGS:+"$CARGO_FLAGS"} --test perf measures_trace_latency \
    -- --ignored --nocapture 2>&1 \
    | sed -n '/^shell_frame_render:/p;/^shell_server_event_to_render:/p;/^shell_submit_to_send:/p'
