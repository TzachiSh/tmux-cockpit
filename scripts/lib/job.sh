#!/usr/bin/env bash
# Sourced, never run. The job marker (#2255): the status line of an agent-view background worker
# prints an OSC 8 link to cockpit-job:<session id> on one "·", and agent-poll binds the pane whose
# screen shows it to the job with that sessionId. agent-context writes it and agent-poll reads it,
# both through here, and agent-poll's jq takes SID_RE as an argument.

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

# job_seen <screen>: REPLY the session id of the last marker in a capture-pane -e of a pane, an
# OSC 8 link start (ESC ] 8 ; params ; cockpit-job:<id>). The bare text names nothing. 1, REPLY
# empty, with none.
job_seen() {
    local LC_ALL=C re=$'.*\e]8;[^\e]*;cockpit-job:('"$SID_RE"')([^A-Za-z0-9_-]|$)'
    REPLY=""
    [[ $1 =~ $re ]] || return 1
    REPLY=${BASH_REMATCH[1]}
}
