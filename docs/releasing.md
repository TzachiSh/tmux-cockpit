# Releasing cockpit-tui

cockpit-tui is released on its own tag, `cockpit-tui-v<version>`. The plugin carries no
version tag. Nothing is tagged or published without the owner's OK.

## The version

A release is a patch by default: X.Y.Z is followed by X.Y.(Z+1). A minor or major release is
made only when the owner names one.

`make tui-version` sets it. It runs cargo-release's `version` step alone, which writes the
new `[package]` version into `tui/Cargo.toml` and refreshes `tui/Cargo.lock`, and nothing
else: no commit, no tag. cargo-release runs only through this target. `[package.metadata.release]`
in `tui/Cargo.toml` turns off cargo-release's publish, push and tag steps as well.

    make tui-version               # X.Y.Z -> X.Y.(Z+1)
    make tui-version LEVEL=minor   # X.Y.Z -> X.(Y+1).0
    make tui-version LEVEL=major   # X.Y.Z -> (X+1).0.0
    make tui-version LEVEL=rc      # X.Y.Z -> X.Y.(Z+1)-rc.1, X.Y.Z-rc.N -> X.Y.Z-rc.(N+1)
    make tui-version               # X.Y.Z-rc.N -> X.Y.Z, the final

Any other `LEVEL` is refused. Only a `LEVEL` on the make command line counts, never an
exported one.

When the owner asks for release candidates, rc releases come before a patch's final. Only a
patch has them: `LEVEL=rc` on X.Y.Z always makes X.Y.(Z+1)-rc.1, so the target makes no rc of
a minor or major release. `LEVEL=minor` or `LEVEL=major` on an rc drops the rc, and its patch
never gets a final.

An rc goes through steps 1 to 4 below, never step 5, with a tag such as
`cockpit-tui-vX.Y.Z-rc.1`. dist publishes it on GitHub as a pre-release, not as the latest
release (https://axodotdev.github.io/cargo-dist/book/reference/config.html#force-latest).

The target runs only the cargo-release the Makefile pins as `CARGO_RELEASE_VERSION`, found
on PATH. Put that release's `x86_64-unknown-linux-musl` build from
https://github.com/crate-ci/cargo-release/releases first on PATH. CI installs the same
build through `.github/actions/cargo-release`, which checks it against its sha256: a new pin
changes `CARGO_RELEASE_VERSION` and that sha256 together.

## The steps

1. A release PR runs `make tui-version` and commits `tui/Cargo.toml` and `tui/Cargo.lock`.
2. Once the owner OKs the release and the PR is merged, master's tip gets an annotated tag,
   and the tag is pushed:

       git fetch origin master
       git tag -a cockpit-tui-v0.8.1 -m 'cockpit-tui 0.8.1: <what it brings>' origin/master
       git push origin cockpit-tui-v0.8.1

   Never tag a commit behind master. dist's host job creates the release on the tagged commit,
   and GitHub refuses that when the commit's `.github/workflows` differ from master's: the
   call then needs the Workflows permission, which the workflow's GITHUB_TOKEN cannot hold
   (https://docs.github.com/en/rest/releases/releases#create-a-release). v0.8.1, tagged on its
   PR's merge commit after master had changed its workflows, failed to publish that way.

3. The tag starts `.github/workflows/cockpit-tui-release.yml`: cargo-dist builds the binary
   and publishes the GitHub release. Its plan job refuses a tag whose version
   `tui/Cargo.toml` does not have. No pull request runs this workflow: dist-workspace.toml
   sets `pr-run-mode = "skip"` (#1803), because the plan job's dist download has no retry
   and github.com has answered it with HTTP 618. So a dist config error first shows at the
   next release tag: the rc's when the release has one, else the final's.
4. `.github/workflows/release-notes.yml` then runs `.github/release-notes.sh`, which puts the
   PRs merged since the previous final `cockpit-tui-v*` tag above dist's download table. An
   rc's tag never starts that range, so an rc and its final both list every PR since the final
   before them.
5. A PR moves `TUI_MIN` in `scripts/lib/tui.sh` to the new release (#1736 did it for
   0.8.0). `scripts/tui-fetch` fetches `cockpit-tui-v$TUI_MIN` unless
   `@cockpit_tui_version` pins another tag. `TUI_MIN` always names a final, never an rc.
