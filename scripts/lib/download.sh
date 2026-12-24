#!/usr/bin/env bash
# fetch_url <max-time> <file> <url> [<pause>...]: the one way bootstrap.sh, scripts/tui-fetch and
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
# Each <pause> is the whole seconds slept before the next try, so n pauses make n + 1 tries. With
# none the pauses are 2 2, 3 tries. A pause that is not digits is refused before any request:
# fetch_url says so and returns 2.
# curl writes <file> anew on each try that gets data, so a cut try's bytes never mix into a later
# whole one. <max-time> bounds each try: a download that keeps failing ends after
# tries x <max-time> seconds plus the pauses at most. Returns curl's last status.
fetch_url() {                 # <max-time> <file> <url> [<pause>...]
    local max=$1 file=$2 url=$3 p rc
    shift 3
    [ "$#" -gt 0 ] || set -- 2 2
    for p in "$@"; do
        case $p in
            ''|*[!0-9]*) echo "fetch_url: a pause is whole seconds, not [$p]" >&2; return 2 ;;
        esac
    done
    while :; do
        curl -fsSL --max-time "$max" -o "$file" "$url" && return 0
        rc=$?
        [ "$#" -gt 0 ] || return "$rc"
        sleep "$1"
        shift
    done
}
