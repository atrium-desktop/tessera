#!/usr/bin/env bash
# Run from the workspace root with dbus-run-session -- bash crates/tessera-audio/tests/playback.sh
set -euo pipefail
cargo build --locked -p tessera-audio --example probe
runtime=$(mktemp -d)
export XDG_RUNTIME_DIR="$runtime" PIPEWIRE_RUNTIME_DIR="$runtime"
export XDG_STATE_HOME="$runtime/state" XDG_CONFIG_HOME="$runtime/config"
unset PIPEWIRE_REMOTE PIPEWIRE_NODE PIPEWIRE_PROPS PIPEWIRE_CORE PIPEWIRE_CONFIG_DIR PIPEWIRE_CONFIG_NAME
mkdir -p "$XDG_CONFIG_HOME/wireplumber/wireplumber.conf.d"
echo 'wireplumber.profiles = { main = { monitor.alsa = disabled, monitor.bluez = disabled, monitor.v4l2 = disabled, monitor.libcamera = disabled } }' > "$XDG_CONFIG_HOME/wireplumber/wireplumber.conf.d/test.conf"
cleanup() {
    jobs -pr | xargs -r kill 2>/dev/null || true
    wait || true
    rm -rf "$runtime"
}
trap cleanup EXIT
wait_for() {
    for _ in {1..150}; do
        if "$@" 2>/dev/null; then return 0; fi
        sleep .05
    done
    echo "Timed out waiting for $*" >&2
    tail -n 20 "$runtime"/*.log >&2
    return 1
}
sink_ready() {
    wpctl inspect @DEFAULT_AUDIO_SINK@ | grep -q 'node.name = "test_sink"'
}
mkfifo "$runtime/control"
exec 3<>"$runtime/control"
"${CARGO_TARGET_DIR:-target}/debug/examples/probe" <&3 2>"$runtime/probe.log" & probe=$!
wait_for grep -q 'feedback audio unavailable:' "$runtime/probe.log"
pipewire >"$runtime/pw.log" 2>&1 &
wait_for test -S "$runtime/pipewire-0"
wireplumber >"$runtime/wp.log" 2>&1 &
pw-cli create-node adapter '{ factory.name=support.null-audio-sink node.name=test_sink media.class=Audio/Sink object.linger=true audio.position=[ FL FR ] }' >/dev/null
wait_for sink_ready
pw-record --raw --target test_sink --properties '{"stream.capture.sink":true}' --rate 48000 --channels 2 --format s16 - >"$runtime/capture" & rec=$!
wait_for test -s "$runtime/capture"
# The worker backs off for one second after the confirmed failed connection.
sleep 1.05
echo ready >&3
wait "$probe"
kill "$rec"
wait "$rec" || true
python3 - "$runtime/capture" <<'PY'
import array
import sys

samples = array.array('h', open(sys.argv[1], 'rb').read())[::2]
peaks = [max(map(abs, samples[i:i+4800])) for i in range(0, len(samples), 4800)]
starts = [i for i, peak in enumerate(peaks) if peak > 100 and (i == 0 or peaks[i-1] < 100)]
assert len(starts) == 3 and starts[1] - starts[0] >= 10, peaks
edges = [next(i for i in range(start*4800,len(samples)) if abs(samples[i]) > 100) for start in starts]
spacing = (edges[1] - edges[0]) / 48000
assert 1.26 <= spacing <= 1.40, spacing
scheduled = (edges[2] - edges[1]) / 48000
assert abs(scheduled-0.4) <= 0.032, scheduled
assert all(abs(peaks[i] - 2000) <= 5 for i in starts), peaks
print(f"Immediate and scheduled bursts separated by {spacing:.3f}s. Scheduled pair separated by {scheduled:.3f}s. Cancelled burst silent.")
print("Recovered after server absence and captured three bursts at half gain")
PY
