# Releasing cockpit-tui

cockpit-tui is released on its own tag, `cockpit-tui-v<version>`. The plugin carries no
version tag. Nothing is tagged or published without the owner's OK.

## The version

The next release is a patch: 0.8.0 is followed by 0.8.1. A minor or major release is made
only when the owner names one.

`make tui-version` sets it. It runs cargo-release's `version` step alone, which writes the
new `[package]` version into `tui/Cargo.toml` and refreshes `tui/Cargo.lock`, and nothing
else: no commit, no tag. cargo-release runs only through this target. `[package.metadata.release]`
in `tui/Cargo.toml` turns off cargo-release's publish, push and tag steps as well.

    make tui-version               # 0.8.0 -> 0.8.1
    make tui-version LEVEL=minor   # 0.8.0 -> 0.9.0
    make tui-version LEVEL=major   # 0.8.0 -> 1.0.0

Any other `LEVEL` is refused. Only a `LEVEL` on the make command line counts, never an
exported one.

The target runs only the cargo-release the Makefile pins as `CARGO_RELEASE_VERSION`, found
on PATH. Put that release's `x86_64-unknown-linux-musl` build from
https://github.com/crate-ci/cargo-release/releases first on PATH. CI installs the same
build through `.github/actions/cargo-release`, which checks it against its sha256: a new pin
changes `CARGO_RELEASE_VERSION` and that sha256 together.

## The steps

1. A release PR runs `make tui-version` and commits `tui/Cargo.toml` and `tui/Cargo.lock`.
2. Once the owner OKs the release and the PR is merged, the merge commit gets an annotated
   tag, and the tag is pushed:

       git tag -a cockpit-tui-v0.8.1 -m 'cockpit-tui 0.8.1: <what it brings>' <merge sha>
       git push origin cockpit-tui-v0.8.1

3. The tag starts `.github/workflows/cockpit-tui-release.yml`: cargo-dist builds the binary
   and publishes the GitHub release. Its plan job refuses a tag whose version
   `tui/Cargo.toml` does not have.
4. `.github/workflows/release-notes.yml` then runs `.github/release-notes.sh`, which puts the
   PRs merged since the previous final `cockpit-tui-v*` tag above dist's download table. An
   rc's tag never starts that range, so an rc and its final both list every PR since the final
   before them.
5. A PR moves `TUI_MIN` in `scripts/lib/tui.sh` to the new release (#1736 did it for
   0.8.0). `scripts/tui-fetch` fetches `cockpit-tui-v$TUI_MIN` unless
   `@cockpit_tui_version` pins another tag.
