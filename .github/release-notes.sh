#!/bin/sh
# Puts GitHub's generated release notes above the body of release $1, the
# download table dist wrote. The notes list the PRs merged since the nearest
# cockpit-tui tag before $1 in history. CI runs it after each release
# (.github/workflows/release-notes.yml); run it by hand, with a gh login, to
# fill in an older release.
set -eu

tag=${1:?usage: release-notes.sh <tag>}
prev=$(git describe --tags --abbrev=0 --match 'cockpit-tui-v*' "$tag^") || {
    echo "release-notes: no cockpit-tui tag before $tag" >&2
    exit 1
}

body=$(gh release view "$tag" --json body --jq .body)
case $body in
*'**Full Changelog**'*)
    echo "release-notes: $tag already has notes"
    exit 0
    ;;
esac

# target_commitish only matters when the tag is not on GitHub yet: a draft
# release, as in a dry run.
notes=$(gh api -X POST 'repos/{owner}/{repo}/releases/generate-notes' \
    -f tag_name="$tag" -f previous_tag_name="$prev" \
    -f target_commitish="$(git rev-parse "$tag^{commit}")" --jq .body)

f=$(mktemp)
trap 'rm -f "$f"' EXIT
printf '%s\n\n%s\n' "$notes" "$body" > "$f"
gh release edit "$tag" --notes-file "$f"
echo "release-notes: $tag lists the changes since $prev"
