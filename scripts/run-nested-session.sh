#!/bin/sh
# Launch an isolated nested session from this worktree.
set -eu
exec python3 -B "$(dirname -- "$0")/dev.py" nested "$@"
