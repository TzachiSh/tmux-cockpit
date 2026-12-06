#!/usr/bin/env bash
# bound <secs> <cmd> [args...]: cmd under coreutils' timeout (#746). With no timeout on PATH it
# runs nothing and returns 125, the code timeout gives when it fails itself, and each caller says
# BOUND_MISS, with BOUND_FIX where it gives a fix (#2154). timeout is looked up at each call.
# Sourced, never run, and loads on builtins only.
# shellcheck disable=SC2034  # read by the callers
BOUND_MISS="no timeout on PATH"
# shellcheck disable=SC2034  # read by tui_refusal
BOUND_FIX="install coreutils, or put its timeout on PATH"
bound() {                     # <secs> <cmd> [args...]
    command -v timeout >/dev/null 2>&1 || return 125
    timeout "$@"
}
