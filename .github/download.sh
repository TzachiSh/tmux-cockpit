#!/usr/bin/env bash
# download.sh <file> <url>: CI's entry to fetch_url, for the download steps in .github, which run
# a command. How it downloads and retries is scripts/lib/download.sh's, and the pauses are set
# here (#1803, #1836). Each try gets 120 s, and 6 tries 5, 10, 20, 40 and 60 s apart give an error
# 135 s to pass, where the default 3 tries gave it about 4 s: a 403 to three tries over 4 s failed
# a CI job, and a rerun 15 minutes later passed (#1803).
set -eu
[ "$#" -eq 2 ] || { echo "usage: download.sh <file> <url>" >&2; exit 2; }
# shellcheck source=../scripts/lib/download.sh
. "$(dirname "${BASH_SOURCE[0]}")/../scripts/lib/download.sh"
fetch_url 120 "$1" "$2" 5 10 20 40 60
