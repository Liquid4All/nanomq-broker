#!/usr/bin/env bash
# Starts the broker, simpub and micpub together; Ctrl-C stops all three.
#
#   liquid/run.sh                      # broker + simpub + micpub on the default microphone
#   liquid/run.sh --device "USB"       # micpub on the first input whose name contains "USB"
#   liquid/run.sh --no-mic             # broker + simpub only
#   liquid/run.sh --no-sim             # broker + micpub only
#
# Start BeamNG.drive and simd first (see liquid/README.md); simpub retries until simd answers.
set -euo pipefail

root="$(cd "$(dirname "$0")/.." && pwd)"
broker="$root/liquid/build/nanomq/nanomq"
bin="$root/liquid/target/release"

mic=1 sim=1 mic_args=()
while (($#)); do
    case "$1" in
        --no-mic) mic=0 ;;
        --no-sim) sim=0 ;;
        --device) mic_args+=(--device "$2"); shift ;;
        *) echo "usage: run.sh [--no-mic] [--no-sim] [--device NAME]" >&2; exit 2 ;;
    esac
    shift
done

for exe in "$broker" "$bin/simpub" "$bin/micpub"; do
    [[ -x "$exe" ]] || { echo "missing $exe; run liquid/build.sh first" >&2; exit 1; }
done

pids=()
trap 'kill "${pids[@]}" 2>/dev/null; wait' EXIT INT TERM

"$broker" start --conf "$root/liquid/broker.conf" & pids+=($!)
for _ in $(seq 50); do nc -z 127.0.0.1 1883 2>/dev/null && break; sleep 0.1; done
nc -z 127.0.0.1 1883 || { echo "the broker did not start" >&2; exit 1; }
echo "broker on 127.0.0.1:1883"

if ((sim)); then "$bin/simpub" & pids+=($!); fi
if ((mic)); then "$bin/micpub" ${mic_args[@]+"${mic_args[@]}"} & pids+=($!); fi

while for pid in "${pids[@]}"; do kill -0 "$pid" 2>/dev/null || exit 1; done; do sleep 1; done
