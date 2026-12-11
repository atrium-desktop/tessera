#!/bin/sh
# Point the current user's live `tessera.service` at this checkout's built
# binaries via a user-level systemd drop-in, without touching `/usr` or `/etc`
# and without `sudo`.
#
# Use this when you want to test workspace changes inside your real daily
# session (real `~/.config/tessera`, real D-Bus/portals, and the system-granted
# `LimitRTPRIO` / `LimitNICE` / `LimitMEMLOCK` / `LimitRTTIME` limits) and roll back cleanly
# afterwards.
#
# Usage:
#   ./scripts/use-dev-session.sh [--profile <NAME>] [--no-build] [--runtime]
#   ./scripts/use-dev-session.sh --status
#   ./scripts/use-dev-session.sh --revert
set -eu
umask 022
IFS=$(printf ' \t\nx')
IFS=${IFS%x}

DROPIN_NAME="99-tessera-dev.conf"

die() {
    printf 'use-dev-session: %s\n' "$*" >&2
    exit 1
}

usage() {
    cat <<'EOF'
Usage:
  use-dev-session.sh [--profile <NAME>] [--no-build] [--runtime]
  use-dev-session.sh --status
  use-dev-session.sh --revert

Point your user-level systemd `tessera.service` at this checkout's binaries
through a non-sudo user drop-in, or revert cleanly back to the system unit.

Options:
  --profile <NAME>  Cargo profile to build/use (default: release-fast;
                    also supports release or debug/dev)
  --no-build        Skip cargo build and point at the existing binary
  --runtime         Write the drop-in under $XDG_RUNTIME_DIR/systemd/user
                    (tmpfs; automatically cleared on reboot) instead of
                    ~/.config/systemd/user
  --status          Show active override, systemd ExecStart, and live process
  --revert          Remove any dev drop-in and reload systemd --user
  -h, --help        Show this help and exit

Aliases: --disable and --uninstall are accepted as aliases for --revert.
EOF
}

if [ "$(id -u)" -eq 0 ]; then
    die "do not run as root; this script manages only your user-level systemd override"
fi

mode="enable"
profile="release-fast"
no_build=0
runtime_only=0

while [ $# -gt 0 ]; do
    case "$1" in
        --profile)
            [ $# -ge 2 ] || die "--profile requires a value"
            profile=$2
            shift 2
            ;;
        --profile=*)
            profile=${1#--profile=}
            shift
            ;;
        --no-build)
            no_build=1
            shift
            ;;
        --runtime)
            runtime_only=1
            shift
            ;;
        --status)
            mode="status"
            shift
            ;;
        --revert|--disable|--uninstall)
            mode="revert"
            shift
            ;;
        -h|--help)
            usage
            exit 0
            ;;
        *)
            die "unknown option: $1 (use --help)"
            ;;
    esac
done

command -v systemctl >/dev/null 2>&1 || die "systemctl not found in PATH"

config_home="${XDG_CONFIG_HOME:-$HOME/.config}"
persistent_dir="$config_home/systemd/user/tessera.service.d"
persistent_file="$persistent_dir/$DROPIN_NAME"

runtime_dir=""
runtime_file=""
if [ -n "${XDG_RUNTIME_DIR:-}" ]; then
    runtime_dir="$XDG_RUNTIME_DIR/systemd/user/tessera.service.d"
    runtime_file="$runtime_dir/$DROPIN_NAME"
fi

# Extract the configured ExecStart path (POSIX basic regex, unquoting if quoted,
# unescaping systemd `%%` specifiers back to `%`).
extract_dropin_exec() {
    sed -n 's/^ExecStart=\(..*\)$/\1/p' "$1" \
        | tail -n 1 \
        | sed 's/^"//; s/"$//; s/%%/%/g'
}

# Format an absolute executable path safely for systemd's ExecStart= directive
# (escape `%` as `%%`, quote if whitespace is present, refuse newlines/quotes).
format_systemd_exec() {
    raw=$1
    nl=$(printf '\n_')
    nl=${nl%_}
    case "$raw" in
        *'"'*|*"'"*|*"\\"*|*"$nl"*)
            die "executable path contains unsupported quote, backslash, or newline: $raw"
            ;;
    esac
    escaped=$(printf '%s' "$raw" | sed 's/%/%%/g')
    case "$escaped" in
        *[[:space:]]*)
            printf '"%s"' "$escaped"
            ;;
        *)
            printf '%s' "$escaped"
            ;;
    esac
}

remove_dropin() {
    file=$1
    dir=$2
    if [ -f "$file" ]; then
        rm -f -- "$file"
        rmdir -- "$dir" 2>/dev/null || true
        printf 'Removed %s\n' "$file"
        return 0
    fi
    return 1
}

check_override_freshness() {
    override_bin=$1
    if [ -n "$override_bin" ] && [ ! -x "$override_bin" ]; then
        printf 'WARNING:  override target is missing or not executable: %s\n' "$override_bin" >&2
    elif [ -n "$override_bin" ] && [ -x /usr/bin/tessera ] && [ /usr/bin/tessera -nt "$override_bin" ]; then
        printf 'WARNING:  /usr/bin/tessera is newer than the dev override binary; run --revert to use the updated system package.\n' >&2
    fi
}

do_status() {
    has_runtime=0
    has_persistent=0
    if [ -n "$runtime_file" ] && [ -f "$runtime_file" ]; then
        has_runtime=1
    fi
    if [ -f "$persistent_file" ]; then
        has_persistent=1
    fi

    if [ "$has_runtime" -eq 0 ] && [ "$has_persistent" -eq 0 ]; then
        printf 'Override: inactive (using system tessera.service)\n'
    else
        if [ "$has_persistent" -eq 1 ]; then
            persistent_bin=$(extract_dropin_exec "$persistent_file")
            printf 'Override: ACTIVE (persistent): %s\n' "$persistent_file"
            printf 'Target:   %s\n' "${persistent_bin:-<unparsed>}"
            check_override_freshness "$persistent_bin"
        fi
        if [ "$has_runtime" -eq 1 ]; then
            runtime_bin=$(extract_dropin_exec "$runtime_file")
            if [ "$has_persistent" -eq 1 ]; then
                printf 'Shadowed: runtime drop-in also exists (persistent drop-in takes precedence): %s\n' "$runtime_file"
            else
                printf 'Override: ACTIVE (runtime, cleared on reboot): %s\n' "$runtime_file"
            fi
            printf 'Target:   %s\n' "${runtime_bin:-<unparsed>}"
            check_override_freshness "$runtime_bin"
        fi
    fi

    exec_line=$(systemctl --user show -p ExecStart --value tessera.service 2>/dev/null || true)
    if [ -n "$exec_line" ]; then
        printf 'Systemd:  %s\n' "$exec_line"
    else
        printf 'Systemd:  tessera.service not found in user manager\n'
    fi

    live_pid=$(pgrep -u "$(id -u)" -x tessera 2>/dev/null | head -n 1 || true)
    if [ -n "$live_pid" ]; then
        live_exe=$(readlink -f "/proc/$live_pid/exe" 2>/dev/null || printf '<unreadable>')
        printf 'Running:  pid %s (%s)\n' "$live_pid" "$live_exe"
    else
        printf 'Running:  not running\n'
    fi
}

do_revert() {
    removed=0
    if remove_dropin "$persistent_file" "$persistent_dir"; then
        removed=1
    fi
    if [ -n "$runtime_file" ] && remove_dropin "$runtime_file" "$runtime_dir"; then
        removed=1
    fi
    systemctl --user daemon-reload
    if [ "$removed" -eq 0 ]; then
        printf 'No dev override was active; systemd --user reloaded.\n'
    else
        printf 'Reverted tessera.service to its default unit. Log out and sign back in to apply.\n'
    fi
}

do_enable() {
    if ! systemctl --user cat tessera.service >/dev/null 2>&1; then
        die "base tessera.service unit not found; install the Tessera package first (see docs/how-to/build-and-run.md)"
    fi

    repo_root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd -P)

    case "$profile" in
        debug|dev)
            cargo_profile_flag=""
            target_subdir="debug"
            ;;
        release)
            cargo_profile_flag="--release"
            target_subdir="release"
            ;;
        *)
            cargo_profile_flag="--profile=$profile"
            target_subdir="$profile"
            ;;
    esac

    if [ "$no_build" -eq 0 ]; then
        command -v cargo >/dev/null 2>&1 || die "cargo not found in PATH"
        local_optics_patch=0
        locked_flag="--locked"
        if [ -f "$repo_root/.cargo/config.toml" ] && \
            grep -Fqx '[patch."https://github.com/ming2k/optics"]' "$repo_root/.cargo/config.toml"; then
            local_optics_patch=1
            locked_flag=""
        fi

        # On a canonical checkout without system-installed Optics libraries,
        # automatically discover a sibling ../optics build tree (never overriding
        # caller-provided OPTICS_* variables or local .cargo/config.toml).
        if [ "$local_optics_patch" -eq 0 ] && \
            [ -z "${OPTICS_SOURCE_DIR:-}" ] && [ -z "${OPTICS_BUILD_DIR:-}" ] && \
            ! pkg-config --exists optics-gfx 2>/dev/null && \
            [ -f "$repo_root/../optics/meson.build" ]; then
            sibling_optics=$(CDPATH='' cd -- "$repo_root/../optics" && pwd -P)
            if [ "${OPTICS_DYNAMIC:-0}" != "1" ] && [ -d "$sibling_optics/build-static-release/meson-uninstalled" ]; then
                export OPTICS_SOURCE_DIR="$sibling_optics"
                export OPTICS_BUILD_DIR="$sibling_optics/build-static-release"
            elif [ -d "$sibling_optics/build/meson-uninstalled" ]; then
                export OPTICS_SOURCE_DIR="$sibling_optics"
                export OPTICS_BUILD_DIR="$sibling_optics/build"
            fi
        fi

        printf 'Building Tessera session binaries (profile: %s)...\n' "$profile"
        (
            cd -- "$repo_root"
            # shellcheck disable=SC2086
            cargo build $locked_flag $cargo_profile_flag \
                -p tessera \
                -p tessera-idle \
                -p tessera-lock \
                -p tessera-settings \
                -p tessera-shell-client \
                -p tessera-mcp \
                -p tessera-network-system \
                -p tessera-cast
        )
    fi

    target_root="${CARGO_TARGET_DIR:-$repo_root/target}"
    bin_path="$target_root/$target_subdir/tessera"
    [ -x "$bin_path" ] || die "built binary not found or not executable: $bin_path"
    formatted_exec=$(format_systemd_exec "$bin_path")

    if [ "$runtime_only" -eq 1 ]; then
        [ -n "$runtime_dir" ] || die "XDG_RUNTIME_DIR is unset; cannot write --runtime drop-in"
        target_dir="$runtime_dir"
        target_file="$runtime_file"
        remove_dropin "$persistent_file" "$persistent_dir" || true
    else
        target_dir="$persistent_dir"
        target_file="$persistent_file"
        if [ -n "$runtime_file" ]; then
            remove_dropin "$runtime_file" "$runtime_dir" || true
        fi
    fi

    mkdir -p -- "$target_dir"
    cat >"$target_file" <<EOF
# Managed by scripts/use-dev-session.sh — remove with --revert.
[Service]
ExecStart=
ExecStart=$formatted_exec
EOF

    systemctl --user daemon-reload
    need_reload=$(systemctl --user show -p NeedDaemonReload --value tessera.service 2>/dev/null || true)
    if [ "$need_reload" = "yes" ]; then
        die "systemd --user still reports NeedDaemonReload=yes for tessera.service"
    fi

    printf '\nEnabled dev session override: %s\n' "$target_file"
    printf 'ExecStart -> %s\n' "$bin_path"
    printf 'Log out and sign back in to run this build (do not restart tessera.service inside an active desktop).\n'
    printf 'Revert anytime with: %s/scripts/use-dev-session.sh --revert\n' "$repo_root"
}

case "$mode" in
    enable) do_enable ;;
    revert) do_revert ;;
    status) do_status ;;
esac
