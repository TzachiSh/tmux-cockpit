# Releasing relay

Releases go out from main. Each step needs the one before it.

1. Move the Unreleased notes in CHANGELOG.md under a heading for the new
   version.
2. Set "version" in package.json to the new version.
3. Commit both files as `release: vX.Y.Z`.
4. Tag that commit with a signed tag: `git tag -s vX.Y.Z -m vX.Y.Z`. The
   publish workflow refuses an unsigned or lightweight tag.
5. Push the tag: `git push origin vX.Y.Z`. Pushing main alone publishes
   nothing; the workflow runs on tags only.
6. Wait for the publish workflow to go green on the tag, then post the
   CHANGELOG section in #releases.
