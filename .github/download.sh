#!/usr/bin/env bash
# download.sh <file> <url>: CI's one way to fetch a release asset. Each download step in .github
# runs it, so how CI downloads is decided here once (#1803).
set -eu
[ "$#" -eq 2 ] || { echo "usage: download.sh <file> <url>" >&2; exit 2; }
exec curl -fsSL --retry 3 -o "$1" "$2"
