#!/usr/bin/env bash
# download.sh <file> <url>: CI's one way to fetch a release asset. Each download step in .github
# runs it, so how CI downloads is decided here once (#1803).
#
# --retry alone retries only what curl counts as transient: a timeout, or HTTP 408, 429, 500,
# 502, 503, 504, 522 or 524. github.com has answered a release download with 618, and that failed
# the job at once. --retry-all-errors retries any error, still at most 3 times (--retry), 2 s
# apart (--retry-delay). https://curl.se/docs/manpage.html#--retry-all-errors
set -eu
[ "$#" -eq 2 ] || { echo "usage: download.sh <file> <url>" >&2; exit 2; }
exec curl -fsSL --retry 3 --retry-all-errors --retry-delay 2 -o "$1" "$2"
