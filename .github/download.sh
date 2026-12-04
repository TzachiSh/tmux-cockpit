#!/usr/bin/env bash
# download.sh <file> <url>: CI's entry to fetch_url, for the download steps in .github, which run
# a command. How it downloads, the retries included, is scripts/lib/download.sh's (#1803, #1836).
# Each try gets 120 s.
set -eu
[ "$#" -eq 2 ] || { echo "usage: download.sh <file> <url>" >&2; exit 2; }
# shellcheck source=../scripts/lib/download.sh
. "$(dirname "${BASH_SOURCE[0]}")/../scripts/lib/download.sh"
fetch_url 120 "$1" "$2"
