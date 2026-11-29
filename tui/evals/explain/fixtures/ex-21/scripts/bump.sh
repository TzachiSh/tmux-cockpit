#!/usr/bin/env bash
# Finish a version bump: commit it, tag it, push the tag and publish the package.
# Usage: scripts/bump.sh <version>
set -euo pipefail

version="$1"

npm version "$version" --no-git-tag-version --allow-same-version
npm install --package-lock-only

git add package.json package-lock.json CHANGELOG.md
git commit -m "chore: release $version"
git tag "v$version"
git push origin HEAD --tags

npm publish --access public
