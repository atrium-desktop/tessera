# Standard GNU / DESTDIR staging interface for distribution packagers (ADR-0311).
#
# Build default binaries first with Cargo (excludes optional Miracast):
#   cargo build --locked --release
#
# Stage into a package root (DESTDIR is required; never writes into `/` or `~/.local`):
#   make install DESTDIR="$$pkgdir" PREFIX=/usr SYSCONFDIR=/etc
#
# Stage only data files and LICENSE (no compiled binaries required):
#   make install-data DESTDIR="$$(mktemp -d)" PREFIX=/usr SYSCONFDIR=/etc
#
# Packager overrides:
#   CARGO_TARGET_DIR=/path/to/target  (honored automatically by default BIN_DIR)
#   COMPONENTS=core,agent             (default; pass casting or all to include Miracast)

DESTDIR ?=
PREFIX ?= /usr
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
SYSCONFDIR ?= /etc
SYSTEMD_USER_UNIT_DIR ?= $(PREFIX)/lib/systemd/user
SYSTEMD_SYSTEM_UNIT_DIR ?= $(PREFIX)/lib/systemd/system
BIN_DIR ?= $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR)/release,target/release)
COMPONENTS ?= core,agent

INSTALL ?= install

CORE_BINS := \
	tessera \
	tessera-idle \
	tessera-lock \
	tessera-settings \
	tessera-shell \
	tessera-networkd \
	tessera-bluetoothd

AGENT_BINS := \
	tessera-mcp \
	tessera-nora

CASTING_BINS := \
	tessera-cast \
	tessera-castd \
	tessera-cast-capture

comma := ,
SELECTED_COMPONENTS := $(subst $(comma), ,$(if $(filter all,$(subst $(comma), ,$(COMPONENTS))),core agent casting,$(COMPONENTS)))

.PHONY: help check-destdir check-components install install-data

help:
	@echo "Tessera distribution staging targets (ADR-0311):"
	@echo "  make install DESTDIR=<dir> [PREFIX=/usr] [SYSCONFDIR=/etc] [BIN_DIR=target/release] [COMPONENTS=core,agent,casting]"
	@echo "  make install-data DESTDIR=<dir> [PREFIX=/usr] [SYSCONFDIR=/etc]"

check-destdir:
	@if [ -z "$(DESTDIR)" ]; then \
		echo "error: DESTDIR is required (example: make install DESTDIR=\"\$$pkgdir\" PREFIX=/usr)" >&2; \
		exit 1; \
	fi
	@dest=$$(realpath -m -- "$(DESTDIR)"); \
	if [ "$$dest" = "/" ] || [ -n "$${HOME:-}" ] && { [ "$$dest" = "$$HOME" ] || [ "$$dest" = "$$HOME/.local" ] || case "$$dest" in "$$HOME/.local/"*) true;; *) false;; esac; }; then \
		echo "error: DESTDIR cannot target '/' or '~/.local' (got $$dest)" >&2; \
		exit 1; \
	fi

check-components:
	@for c in $(SELECTED_COMPONENTS); do \
		case "$$c" in \
			core|agent|casting) ;; \
			*) echo "error: unknown component '$$c' (expected core, agent, casting, or all)" >&2; exit 1 ;; \
		esac; \
	done

install-data: check-destdir check-components
	@if echo " $(SELECTED_COMPONENTS) " | grep -q " core "; then \
		$(INSTALL) -Dm755 data/bin/tessera-session "$(DESTDIR)$(BINDIR)/tessera-session"; \
		tmp=$$(mktemp); \
		trap 'rm -f "$$tmp"' EXIT; \
		sed \
			-e 's|@prefix@|$(PREFIX)|g' \
			-e 's|@bindir@|$(BINDIR)|g' \
			-e 's|@datadir@|$(DATADIR)|g' \
			-e 's|@sysconfdir@|$(SYSCONFDIR)|g' \
			-e 's|@systemduserunitdir@|$(SYSTEMD_USER_UNIT_DIR)|g' \
			-e 's|@systemdsystemunitdir@|$(SYSTEMD_SYSTEM_UNIT_DIR)|g' \
			data/systemd/user/tessera.service.in > "$$tmp"; \
		$(INSTALL) -Dm644 "$$tmp" "$(DESTDIR)$(SYSTEMD_USER_UNIT_DIR)/tessera.service"; \
		$(INSTALL) -Dm644 data/systemd/user/tessera-shutdown.target "$(DESTDIR)$(SYSTEMD_USER_UNIT_DIR)/tessera-shutdown.target"; \
		$(INSTALL) -Dm644 data/systemd/user/session.slice.d/50-tessera-compositor.conf "$(DESTDIR)$(SYSTEMD_USER_UNIT_DIR)/session.slice.d/50-tessera-compositor.conf"; \
		$(INSTALL) -Dm644 data/systemd/system/user.slice.d/50-tessera-compositor-memory.conf "$(DESTDIR)$(SYSTEMD_SYSTEM_UNIT_DIR)/user.slice.d/50-tessera-compositor-memory.conf"; \
		$(INSTALL) -Dm644 data/systemd/system/user-.slice.d/50-tessera-compositor-memory.conf "$(DESTDIR)$(SYSTEMD_SYSTEM_UNIT_DIR)/user-.slice.d/50-tessera-compositor-memory.conf"; \
		$(INSTALL) -Dm644 data/systemd/system/user@.service.d/50-tessera-compositor-limits.conf "$(DESTDIR)$(SYSTEMD_SYSTEM_UNIT_DIR)/user@.service.d/50-tessera-compositor-limits.conf"; \
		$(INSTALL) -Dm644 data/applications/com.hihusky.Tessera.Settings.desktop "$(DESTDIR)$(DATADIR)/applications/com.hihusky.Tessera.Settings.desktop"; \
		$(INSTALL) -Dm644 data/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg "$(DESTDIR)$(DATADIR)/icons/hicolor/scalable/apps/com.hihusky.Tessera.Settings.svg"; \
		$(INSTALL) -Dm644 data/pam/tessera-lock "$(DESTDIR)$(SYSCONFDIR)/pam.d/tessera-lock"; \
		$(INSTALL) -Dm644 LICENSE "$(DESTDIR)$(DATADIR)/licenses/tessera/LICENSE"; \
		$(INSTALL) -Dm644 data/avatars/default/NOTICE "$(DESTDIR)$(DATADIR)/tessera/avatars/default/NOTICE"; \
		$(INSTALL) -Dm644 data/avatars/default/avatar.vrm "$(DESTDIR)$(DATADIR)/tessera/avatars/default/avatar.vrm"; \
		$(INSTALL) -Dm644 data/avatars/default/motions/actions/greeting.vrma "$(DESTDIR)$(DATADIR)/tessera/avatars/default/motions/actions/greeting.vrma"; \
		$(INSTALL) -Dm644 data/avatars/default/motions/idle/breathe.vrma "$(DESTDIR)$(DATADIR)/tessera/avatars/default/motions/idle/breathe.vrma"; \
	fi

install: install-data
	@set -e; \
	bins=""; \
	for c in $(SELECTED_COMPONENTS); do \
		case "$$c" in \
			core) bins="$$bins $(CORE_BINS)" ;; \
			agent) bins="$$bins $(AGENT_BINS)" ;; \
			casting) bins="$$bins $(CASTING_BINS)" ;; \
		esac; \
	done; \
	for bin in $$bins; do \
		src="$(BIN_DIR)/$$bin"; \
		if [ ! -f "$$src" ]; then \
			echo "error: missing binary $$src (build with cargo build --locked --release)" >&2; \
			exit 1; \
		fi; \
		$(INSTALL) -Dm755 "$$src" "$(DESTDIR)$(BINDIR)/$$bin"; \
	done
