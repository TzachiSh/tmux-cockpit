#!/bin/sh
# Puts GitHub's generated release notes above the body of release $1, the
# download table dist wrote. The notes list the PRs merged since the nearest
# final cockpit-tui tag before $1 in history. An rc's tag (cockpit-tui-v0.8.2-rc.1)
# never starts the range, so an rc and its final both list every PR since the
# final before them (#1747). CI runs it after each release
# (.github/workflows/release-notes.yml); run it by hand, with a gh login, to
# fill in an older release.
set -eu

tag=${1:?usage: release-notes.sh <tag>}
prev=$(git describe --tags --abbrev=0 --match 'cockpit-tui-v*' \
    --exclude 'cockpit-tui-v*-*' "$tag^") || {
    echo "release-notes: no final cockpit-tui tag before $tag" >&2
    exit 1
}

body=$(gh release view "$tag" --json body --jq .body)
case $body in
*'**Full Changelog**'*)
    echo "release-notes: $tag already has notes"
    exit 0
    ;;
esac

notes=$(gh api -X POST 'repos/{owner}/{repo}/releases/generate-notes' \
    -f tag_name="$tag" -f previous_tag_name="$prev" --jq .body)

f=$(mktemp)
trap 'rm -f "$f"' EXIT
printf '%s\n\n%s\n' "$notes" "$body" > "$f"
gh release edit "$tag" --notes-file "$f"
echo "release-notes: $tag lists the changes since $prev"
