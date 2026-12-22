#!/usr/bin/env bash
# download.sh <file> <url>: CI's entry to fetch_url, for the download steps in .github, which run
# a command. How it downloads is scripts/lib/download.sh's (#1803, #1836). Each try gets 120 s,
# and the waits between them grow to the minute GitHub asks after a rate limit: 2 8 30 60.
set -eu
[ "$#" -eq 2 ] || { echo "usage: download.sh <file> <url>" >&2; exit 2; }
# shellcheck source=../scripts/lib/download.sh
. "$(dirname "${BASH_SOURCE[0]}")/../scripts/lib/download.sh"
fetch_url 120 "$1" "$2" 2 8 30 60
