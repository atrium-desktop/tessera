#!/bin/sh
# Run a command with the same native Optics environment as the launchers.
set -eu
if [ "$#" -eq 0 ] || [ "$1" = --help ]; then
    echo "Usage: with-optics.sh COMMAND [ARGS...]"
    echo "Example: ./scripts/with-optics.sh cargo check --locked --workspace"
    exit 0
fi
exec python3 -B "$(dirname -- "$0")/dev.py" exec "$@"
