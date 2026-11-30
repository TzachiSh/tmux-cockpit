#!/usr/bin/env bash
# The cargo-release action's home checks: action.yml's first step runs this before it reads the
# pin. The workflow names both homes, since under the suite's own HOME rustup finds no toolchain.
# An unset home and a home that holds nothing each say which it is (#1747).
set -eu
[ -x "${CARGO_HOME:?the workflow must set CARGO_HOME}/bin/cargo" ] ||
    { echo "CARGO_HOME=$CARGO_HOME holds no bin/cargo" >&2; exit 1; }
[ -d "${RUSTUP_HOME:?the workflow must set RUSTUP_HOME}/toolchains" ] ||
    { echo "RUSTUP_HOME=$RUSTUP_HOME holds no toolchains" >&2; exit 1; }
