# Standard GNU / DESTDIR staging interface for distribution packagers (ADR-0311).
#
# Build default binaries first with Cargo (excludes optional Miracast):
#   cargo build --locked --release
#
# Then stage into a package root (DESTDIR is required; this Makefile never
# writes directly into `/` or `~/.local`):
#   make install DESTDIR="$$pkgdir" PREFIX=/usr SYSCONFDIR=/etc
#
# Stage only data files and LICENSE (no compiled binaries required):
#   make install-data DESTDIR="$$(mktemp -d)" PREFIX=/usr SYSCONFDIR=/etc
#
# Packager overrides:
#   CARGO_FLAGS="--locked --offline"  (e.g. offline distro build sandboxes)
#   CARGO_TARGET_DIR=/path/to/target  (honored automatically by default BIN_DIR)
#   COMPONENTS=core,agent             (default; pass casting or all to include optional Miracast)
#   DRY_RUN=1                         (print planned installs without writing)

CARGO ?= cargo
CARGO_FLAGS ?= --locked
DESTDIR ?=
PREFIX ?= /usr
BINDIR ?= $(PREFIX)/bin
DATADIR ?= $(PREFIX)/share
SYSCONFDIR ?= /etc
SYSTEMD_USER_UNIT_DIR ?= $(PREFIX)/lib/systemd/user
SYSTEMD_SYSTEM_UNIT_DIR ?= $(PREFIX)/lib/systemd/system
BIN_DIR ?= $(if $(CARGO_TARGET_DIR),$(CARGO_TARGET_DIR)/release,target/release)
COMPONENTS ?=
DRY_RUN ?=

INSTALL_FLAGS := \
	--destdir "$(DESTDIR)" \
	--prefix "$(PREFIX)" \
	--bindir "$(BINDIR)" \
	--datadir "$(DATADIR)" \
	--sysconfdir "$(SYSCONFDIR)" \
	--systemd-user-unit-dir "$(SYSTEMD_USER_UNIT_DIR)" \
	--systemd-system-unit-dir "$(SYSTEMD_SYSTEM_UNIT_DIR)" \
	--bin-dir "$(BIN_DIR)"

ifneq ($(strip $(COMPONENTS)),)
INSTALL_FLAGS += --component "$(COMPONENTS)"
endif

ifneq ($(strip $(DRY_RUN)),)
INSTALL_FLAGS += --dry-run
endif

.PHONY: help install install-data

help:
	@echo "Tessera distribution staging targets (ADR-0311):"
	@echo "  make install DESTDIR=<dir> [PREFIX=/usr] [SYSCONFDIR=/etc] [BIN_DIR=target/release] [COMPONENTS=core,agent,casting] [CARGO_FLAGS=--locked] [DRY_RUN=1]"
	@echo "  make install-data DESTDIR=<dir> [PREFIX=/usr] [SYSCONFDIR=/etc] [CARGO_FLAGS=--locked] [DRY_RUN=1]"

install:
	@if [ -z "$(DESTDIR)" ]; then \
		echo "error: DESTDIR is required (example: make install DESTDIR=\"\$$pkgdir\" PREFIX=/usr)" >&2; \
		exit 1; \
	fi
	$(CARGO) run $(CARGO_FLAGS) -p xtask -- install $(INSTALL_FLAGS)

install-data:
	@if [ -z "$(DESTDIR)" ]; then \
		echo "error: DESTDIR is required (example: make install-data DESTDIR=\"\$$(mktemp -d)\" PREFIX=/usr)" >&2; \
		exit 1; \
	fi
	$(CARGO) run $(CARGO_FLAGS) -p xtask -- install --data-only $(INSTALL_FLAGS)
