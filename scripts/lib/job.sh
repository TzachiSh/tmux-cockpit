#!/usr/bin/env bash
# Sourced, never run. The job marker (#2255): the status line of an agent-view background worker
# prints an OSC 8 link to cockpit-job:<session id> on one "·", and the poller binds the pane whose
# screen shows it to the job with that sessionId. agent-context writes it through here, and the
# poller reads it (tui/src/poll/tick.rs, job_seen).

# A session id cockpit prints, records and binds by: it goes into a terminal and a path.
SID_RE='[A-Za-z0-9_-]{1,64}'

# job_mark <session id>: REPLY the marker. 1, REPLY empty, for an id that is not SID_RE whole.
# ST (ESC \) ends each sequence, as the OSC 8 spec asks
# (https://gist.github.com/egmontkob/eb114294efbcd5adb1944c9f3cb5feda, "The escape sequence").
job_mark() {
    local LC_ALL=C
    REPLY=""
    [[ $1 =~ ^$SID_RE$ ]] || return 1
    REPLY=$'\e]8;;cockpit-job:'"$1"$'\e\\\xc2\xb7\e]8;;\e\\'
}
