#!/usr/bin/env bash
# Run only disposable test windows. Keep portal activation off the desktop bus.
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ $# -gt 1 || ($# -eq 1 && $1 != --qt-only) ]]; then
    echo "usage: $0 [--qt-only]" >&2
    exit 2
fi
# Prepare once for the whole test, including the private D-Bus subprocess.
# CI already installed the pinned native release into its system prefix.
if [[ ${TESSERA_OPTICS_READY:-0} != 1 ]]; then
    exec ./scripts/with-optics.sh ./scripts/test-computer-use-apps.sh "$@"
fi
cargo build --locked -p tessera-mcp
cargo test --locked -p tessera-tests --test e2e --no-run
umask 077
runtime=$(mktemp -d)
trap 'rm -rf -- "$runtime"' EXIT
export XDG_RUNTIME_DIR="$runtime"
unset DISPLAY WAYLAND_DISPLAY WAYLAND_SOCKET DBUS_SESSION_BUS_ADDRESS
cat >"$runtime/session.conf" <<'BUS'
<busconfig>
  <type>session</type>
  <listen>unix:tmpdir=/tmp</listen>
  <auth>EXTERNAL</auth>
  <policy context="default">
    <allow send_destination="*"/>
    <allow receive_sender="*"/>
    <allow own="*"/>
  </policy>
</busconfig>
BUS
portal=$(command -v flatpak-portal || echo /usr/libexec/flatpak-portal)
dbus-run-session --config-file="$runtime/session.conf" -- bash -eu -s -- "$portal" "${1:-}" <<'TEST'
    set -o pipefail
    filter=()
    expected=3
    if [[ $2 == --qt-only ]]; then
        expected=2
        filter=(--skip chrome_activates_local_page_button)
    else
        "$1" &
        pid=$!
        trap "kill $pid 2>/dev/null || true" EXIT
        gdbus wait --session --timeout 5 org.freedesktop.portal.Flatpak
    fi
    timeout --kill-after=5s 180s cargo test --locked -p tessera-tests --test e2e \
        real_wayland_mcp -- --include-ignored --nocapture --test-threads=1 "${filter[@]}" | tee "$XDG_RUNTIME_DIR/tests.log"
    grep -Fq "test result: ok. $expected passed; 0 failed; 0 ignored;" "$XDG_RUNTIME_DIR/tests.log"
TEST
