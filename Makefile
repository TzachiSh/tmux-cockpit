# tmux-cockpit
#
#   make test         run the suite
#   make test-par     the suite sharded (J=nproc; J=4 make test-par)
#   make check-par    lint beside a sharded suite: make -j2 check-par
#   make gate         the pre-commit gate; a stamp skips it when nothing changed
#   make test-changed only the blocks a change could have broken
#   make lint         run-lint (no payload piped into a program under test), then shellcheck
#                     every shell file (shellcheck skipped if not installed)
#   make check        lint + test, the merge gate
#   make tui-bin      build the required cockpit-tui into bin/ (the tests run it first)
#   make tui          the same, then print its version
#   make tui-test     its tests, fmt, clippy and rustdoc -D warnings, on CI's rust-version
#   make tui-test-clean  tui-test in a private TMPDIR and TMUX_TMPDIR; fails on a leftover
#   make tui-version  bump cockpit-tui's version: a patch, or LEVEL=minor|major|rc
#   make install      symlink the commands into ~/.local/bin
#   make uninstall    remove only the symlinks pointing back here
#   make bootstrap    full setup from nothing: packages, plugins, config, hooks
#
#   tests/par.sh --each   every block group alone: the audit for a block that
#                         only passes beside a neighbour whose variable it reads

SHELL := /bin/bash

# Every executable shell file, whatever its extension. Listed once so a new
# script cannot be added to the repo and quietly skipped by the linter.
SOURCES := cockpit.tmux install.sh bootstrap.sh .github/release-notes.sh .github/download.sh .github/actions/cargo-release/check-homes.sh tests/run.sh tests/only.sh tests/par.sh tests/green.sh tests/changed.sh tests/clean-run.sh tests/tui-refusers.sh tests/fixtures/review/mkfix.sh tests/adapters/fake/adapter.sh tui/tests/claude-guard/runner tui/tests/claude-guard/claude $(filter-out scripts/lib scripts/revdiff-git,$(wildcard scripts/*)) $(wildcard scripts/lib/*) scripts/revdiff-git/git

.PHONY: all check test test-par check-par gate test-changed lint fmt tui tui-bin tui-test tui-test-clean tui-version install uninstall bootstrap help

all: help

help:
	@sed -n '2,20p' $(MAKEFILE_LIST) | sed 's/^# \{0,1\}//'

test: tui-bin
	@tests/run.sh

# One block group in seconds: make test-only PAT='tmux-review --attach'
test-only:
	@tests/only.sh '$(PAT)'

# The suite sharded over J private tmux servers (J=nproc; J=4 make test-par).
# make test above is untouched: one process, source order.
test-par: tui-bin
	@tests/par.sh

# Advisory: a missing linter must not stop the tests. Extended analysis takes
# 15+ GB on tests/run.sh and OOMs a CI runner, so it is off where supported.
lint:
	@tests/run-lint.sh
	@if command -v shellcheck >/dev/null 2>&1; then \
	    xa=; shellcheck --help 2>&1 | grep -q extended-analysis && xa=--extended-analysis=false; \
	    shellcheck $$xa $(SOURCES) && echo "shellcheck: clean"; \
	else \
	    echo "shellcheck not installed - skipping (apt install shellcheck)"; \
	fi

check: lint test

# The required binary (#199): every suite target builds it first.
# --locked everywhere: a build that silently updates Cargo.lock is not the
# build the crossterm "=0.29.0" pin was measured against. install, not cp:
# it replaces the file, where cp's write over a running board is ETXTBSY.
# The binary is the file cargo's build output names, wherever CARGO_TARGET_DIR,
# build.target-dir or build.target put it (#546, #591): scripts/lib/cargo-build.sh.
tui-bin:
	@exe=$$(. scripts/lib/cargo-build.sh && cargo_build_exe tui/Cargo.toml) && \
	mkdir -p bin && install -m 755 "$$exe" bin/cockpit-tui

tui: tui-bin
	@bin/cockpit-tui --version

# The release bump (docs/releasing.md): cargo-release's version step sets the [package]
# version in tui/Cargo.toml and refreshes tui/Cargo.lock. tui/Cargo.toml's
# [package.metadata.release] keeps the tool from publishing, pushing or tagging. A patch
# unless the owner names minor or major. LEVEL=rc makes the next patch's first rc, or an
# rc's next one, and the plain patch then makes that rc's final: cargo-release's patch
# level drops a pre-release (#1747). `LEVEL :=`, not `?=`: an exported LEVEL must not
# change a release. Only the pinned cargo-release runs: CI installs this version through
# .github/actions/cargo-release, and docs/releasing.md says how to get it.
CARGO_RELEASE_VERSION := 1.1.7
LEVEL := patch
tui-version:
	@case "$(LEVEL)" in patch|minor|major|rc) ;; *) \
	    echo "make tui-version: LEVEL=$(LEVEL) is none of patch, minor, major, rc" >&2; exit 1 ;; esac
	@v=$$(cargo release --version 2>/dev/null); [ "$${v##* }" = "$(CARGO_RELEASE_VERSION)" ] || { \
	    echo "make tui-version: needs cargo-release $(CARGO_RELEASE_VERSION) on PATH, found [$$v]:" \
	        "see docs/releasing.md" >&2; exit 1; }
	@cargo release version $(LEVEL) -x --no-confirm --manifest-path tui/Cargo.toml

# The checks run on the toolchain CI installs (tui/Cargo.toml's rust-version,
# #394): a newer local clippy lints less and lets code through that CI then
# rejects. Only through rustup, and only here: tui-bin and the installers keep
# the default toolchain, so offline and cargo-dist builds are untouched.
# `make tui-test TUI_TOOLCHAIN=` opts out; TUI_TOOLCHAIN=1.92 picks another.
TUI_TOOLCHAIN ?= $(if $(shell command -v rustup 2>/dev/null),$(shell sed -n 's/^rust-version *= *"\(.*\)".*/\1/p' tui/Cargo.toml))
TUI_ENV = $(if $(TUI_TOOLCHAIN),RUSTUP_TOOLCHAIN=$(TUI_TOOLCHAIN))

# COCKPIT_TEST_CLAUDE_GUARD=1: an exported 0 lifts the guard against a real
# claude for a cargo test by hand, never for this gate (#973).
tui-test:
	@$(TUI_ENV) COCKPIT_TEST_CLAUDE_GUARD=1 cargo test --locked --manifest-path tui/Cargo.toml
	@# --features hook-canary in clippy and rustdoc: the canary plugin's file is linted too.
	@$(TUI_ENV) cargo clippy --locked --manifest-path tui/Cargo.toml --all-targets \
		--features hook-canary -- -D warnings
	@$(TUI_ENV) tests/tui-clippy-canary.sh
	@# --all: tui/test-env is a path dependency, and fmt skips one without it (#1132).
	@$(TUI_ENV) cargo fmt --manifest-path tui/Cargo.toml --all --check
	@# Any rustdoc warning fails the target: a doc link to a name that does not
	@# resolve (#726), an unclosed HTML tag (#739).
	@$(TUI_ENV) RUSTDOCFLAGS='-D warnings' cargo doc -q --locked \
		--manifest-path tui/Cargo.toml --no-deps --document-private-items --features hook-canary
	@$(TUI_ENV) tests/tui-hook-canary.sh

# The lint refuses raw environment writes (#1132) and ratatui's restore, run and init calls (#2170).
SOURCES += tests/tui-clippy-canary.sh
.PHONY: tui-clippy-canary
tui-clippy-canary:
	@$(TUI_ENV) tests/tui-clippy-canary.sh

# The suite pipes no payload into a program under test (#1861): tests/run-lint.sh, in make lint.
SOURCES += tests/run-lint.sh
.PHONY: run-lint
run-lint:
	@tests/run-lint.sh

# A release build still catches a hook plugin's panic (#2119): tests/tui-hook-canary.sh.
SOURCES += tests/tui-hook-canary.sh
.PHONY: tui-hook-canary
tui-hook-canary:
	@$(TUI_ENV) tests/tui-hook-canary.sh

# tui-test with TMPDIR and TMUX_TMPDIR on private empty dirs, failing on any
# file, dir or socket a test left behind there (#400).
tui-test-clean:
	@tests/clean-run.sh $(MAKE) -s tui-test

# lint and test-par are independent, so `make -j2 check-par` runs them
# concurrently and the 17s of lint disappears into the tests' wall clock.
check-par: lint test-par

# Skip the gate entirely when nothing the tests read has changed since it
# last passed (tests/green.sh, a content-keyed manifest); otherwise run the
# full parallel gate and stamp on success.
gate: tui-bin
	@tests/green.sh check && exit 0; \
	$(MAKE) check-par && tests/green.sh stamp

# Only the blocks a changed file could have broken -- a developer loop, not a
# gate. make gate / make check still run the full suite at merge.
test-changed: tui-bin
	@PAR_BLOCKS="$$(tests/changed.sh)" tests/par.sh

install:
	@./install.sh

uninstall:
	@./install.sh --uninstall

bootstrap:
	@./bootstrap.sh
