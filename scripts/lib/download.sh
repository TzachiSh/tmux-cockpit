#!/usr/bin/env bash
# fetch_url <max-time> <file> <url>: the one way bootstrap.sh, scripts/tui-fetch and CI's
# .github/download.sh download a file (#1836). Sourced, never run.
#
# Each try is curl -fsSL --max-time <max-time> -o <file> <url>. -f makes an HTTP error a failure,
# curl's exit 22 (https://curl.se/docs/manpage.html#-f). A failure of any kind is tried again:
# github.com has answered release downloads with HTTP 618 (#1803), and curl's own --retry retries
# only "a timeout, an FTP 4xx response code or an HTTP 408, 429, 500, 502, 503, 504, 522 or 524
# response code" (https://curl.se/docs/manpage.html#--retry). --retry-all-errors would retry the
# rest, but it came in curl 7.71.0 (https://curl.se/docs/manpage.html#--retry-all-errors).
# Ubuntu 20.04 ships curl 7.68.0 and RHEL 8 ships 7.61.1, and a curl that does not know an option
# exits 2, so with it every download there would fail.
# curl writes <file> anew on each try that gets data, so a cut try's bytes never mix into a later
# whole one. <max-time> bounds each try: a download that keeps failing ends after
# tries x <max-time> + (tries - 1) x pause seconds at most. Returns curl's last status.
fetch_url() {                 # <max-time> <file> <url>
    local tries=3 pause=2 n=1 rc
    while :; do
        curl -fsSL --max-time "$1" -o "$2" "$3" && return 0
        rc=$?
        [ "$n" -lt "$tries" ] || return "$rc"
        n=$((n + 1))
        sleep "$pause"
    done
}
