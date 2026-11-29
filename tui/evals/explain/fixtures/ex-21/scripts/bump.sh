#!/usr/bin/env bash
# Finish a version bump from a clean tree, so the lockfile and the build match
# what is committed.
# Usage: scripts/bump.sh <version>
set -euo pipefail

version="$1"

# Start from exactly what is committed: remove every untracked and ignored file.
git clean -fdx
npm ci

npm version "$version" --no-git-tag-version --allow-same-version
npm run build

git add package.json package-lock.json CHANGELOG.md
git commit -m "chore: bump to $version"
