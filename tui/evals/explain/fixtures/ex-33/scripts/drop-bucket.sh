#!/usr/bin/env bash
# Delete a bucket that move-assets.sh left behind.
# Usage: scripts/drop-bucket.sh BUCKET
set -euo pipefail
storectl delete --bucket "$1" --confirm
