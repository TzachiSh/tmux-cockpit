#!/usr/bin/env bash
# bound <secs> <cmd> [args...]: cmd under coreutils' timeout (#746). With no timeout on PATH it
# runs nothing and returns 125, and a caller that says why says BOUND_MISS, with BOUND_FIX where it
# gives a fix (#2154). 125 means only that: timeout passes on its command's own exit and gives 125
# when it fails itself, so a 125 from it comes back as 1, a call that failed. timeout is looked up
# at each call. Sourced, never run, and loads on builtins only.
# shellcheck disable=SC2034  # read by the callers
BOUND_MISS="no timeout on PATH"
# shellcheck disable=SC2034  # read by tui_refusal
BOUND_FIX="install coreutils, or put its timeout on PATH"
bound() {                     # <secs> <cmd> [args...]
    local rc
    command -v timeout >/dev/null 2>&1 || return 125
    timeout "$@"; rc=$?
    [ "$rc" != 125 ] || rc=1
    return "$rc"
}
