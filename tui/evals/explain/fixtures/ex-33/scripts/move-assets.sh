#!/usr/bin/env bash
# Move the static assets from one bucket to another, in five steps.
# Usage: scripts/move-assets.sh OLD NEW
set -euo pipefail
old=$1 new=$2

step() { printf '[%s/5] %s' "$1" "$2"; }

step 1 "snapshot $old ... "
snap=$(storectl snapshot "$old")
echo "done ($snap)"

step 2 "copy $(storectl count "$old") objects to $new ... "
took=$(storectl copy --from "$old" --to "$new")
echo "done in $took"

step 3 "verify checksums ... "
storectl verify "$old" "$new"

step 4 "switch web to $new"
echo
echo "      This sets ASSET_BUCKET=$new and restarts the web service."
# The restart drops the requests in flight: expect about 30 s of 502s from
# the web pool. Answer y outside the 08:00-20:00 peak only.
read -r -p "      Continue? [y/N] " ok
[ "$ok" = y ] || { echo "stopped before the switch; nothing changed"; exit 1; }
svcctl env web ASSET_BUCKET="$new"
svcctl restart web

step 5 "purge the CDN cache ... "
cdnctl purge --all
echo "done"
echo "$old is left as it was. After 7 days with no 404s, delete it by hand:"
echo "  scripts/drop-bucket.sh $old"
