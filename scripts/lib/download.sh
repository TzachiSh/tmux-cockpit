#!/usr/bin/env bash
# fetch_url <max-time> <file> <url> [<wait>...]: the one way bootstrap.sh, scripts/tui-fetch and
# CI's .github/download.sh download a file (#1836). Sourced, never run.
#
# Each try is curl -fsSL --max-time <max-time> -o <file> <url>. -f makes an HTTP error a failure,
# curl's exit 22 (https://curl.se/docs/manpage.html#-f). A failure of any kind is tried again:
# github.com has answered release downloads with HTTP 618 and 403 (#1803), and curl's own --retry
# retries only "a timeout, an FTP 4xx response code or an HTTP 408, 429, 500, 502, 503, 504, 522 or
# 524 response code" (https://curl.se/docs/manpage.html#--retry). --retry-all-errors would retry
# the rest, but it came in curl 7.71.0 (https://curl.se/docs/manpage.html#--retry-all-errors).
# Ubuntu 20.04 ships curl 7.68.0 and RHEL 8 ships 7.61.1, and a curl that does not know an option
# exits 2, so with it every download there would fail.
# After the first try, one more follows each <wait> seconds. The caller picks the waits: a user's
# download (bootstrap.sh, tui-fetch) passes 2 2, three tries 2 s apart, so a wrong version or no
# network is said within seconds. CI's download.sh passes 2 8 30 60: GitHub answers a rate limit
# with 403 or 429 and asks a client with no retry-after to "wait for at least one minute before
# retrying" (https://docs.github.com/en/rest/using-the-rest-api/rate-limits-for-the-rest-api).
# curl writes <file> anew on each try that gets data, so a cut try's bytes never mix into a later
# whole one. <max-time> bounds each try. Returns curl's last status, its words on stderr.
fetch_url() {                 # <max-time> <file> <url> [<wait>...]
    local t=$1 f=$2 u=$3 rc
    shift 3
    while :; do
        curl -fsSL --max-time "$t" -o "$f" "$u" && return 0
        rc=$?
        [ "$#" -gt 0 ] || return "$rc"
        sleep "$1"
        shift
    done
}
