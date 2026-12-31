#!/usr/bin/env bash
# Sourced, never run.

# wait_end <pid>: waits for the one job this shell has, and END is its exit status. A signal with a trap
# ends bash's wait too, so it waits until nothing runs. A second signal some microseconds after the
# first, as when a terminal closes or on Ctrl-C twice, is kept and answers one later wait with 128 and
# its number. So one wait after the end is for that, and the next one has the status.
# With `cut` set by a trap it waits 10 s at most, and END is empty when the job still runs then.
# shellcheck disable=SC2034  # END is read by the callers
wait_end() {
    local i
    END=''
    while wait "$1"; [ -z "${cut-}" ] && [ -n "$(jobs -rp)" ]; do :; done
    for ((i = 0; i < 100; i++)); do
        [ -n "$(jobs -rp)" ] || break
        sleep 0.1
    done
    [ -z "$(jobs -rp)" ] || return 0
    wait "$1"
    wait "$1"; END=$?
}
