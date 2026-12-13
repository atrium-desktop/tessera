#!/bin/sh
# Launch an isolated drm session from this worktree.
set -eu
exec python3 -B "$(dirname -- "$0")/dev.py" drm "$@"
