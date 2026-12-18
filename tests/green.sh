#!/usr/bin/env bash
# The green stamp: don't re-run a gate that already passed on exactly this
# content.
#
#   tests/green.sh check    exit 0 if nothing has changed since the last stamp
#   tests/green.sh stamp    record the current content as green
#   tests/green.sh changed  list files that changed since the stamp (else vs HEAD)
#   tests/green.sh files    list the files the stamp covers
#
# The stamp is a MANIFEST -- one sha256 per file the tests run against, plus the
# versions of the tools the assertions observe. Not a git tree: it needs no git
# at all, it covers untracked and unstaged files with no extra step, and it
# hashes the bytes the tests actually read rather than a commit's idea of them.
# Per-file rather than one digest over the lot, because `changed` then falls out
# of a plain diff -- no second mechanism. A check that hits takes about 0.16 s,
# about 0.1 s of it the two cargo calls, timed for #1777.
set -u
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$DIR" || exit 1

# Per-worktree, outside the tree: two checkouts of this repo must not share a
# stamp, and the stamp must not need a .gitignore entry. A linked worktree's
# --git-dir is its own .git/worktrees/<name>.
# ponytail: a plain `cp -r` of a worktree inherits its .git file and so its
# stamp. Harmless -- a wrong key only costs a re-run -- but that is the ceiling.
gd=$(git rev-parse --git-dir 2>/dev/null)
STAMP="$gd/cockpit-green"
[ -n "$gd" ] && [ -d "$gd" ] || STAMP="$DIR/tests/.cache/green"

# The files the tests run against, one per line: the manifest's key set.
tracked() {
    # tests/fixtures is in the list because the tests READ it, review/ too:
    # mkfix.sh builds the repos the tree_diff and diffstat blocks run on.
    # Without it, editing a fixture left the stamp valid and `make gate`
    # answered "already green ... nothing changed since the last full gate"
    # on a suite that would now fail.
    #
    # Regular files only. tests/* globs the fixture DIRECTORIES too, and
    # sha256sum's "Is a directory" went into the manifest through the 2>&1 --
    # noise, and it also meant an unmatched glob would have entered as a
    # literal. The `case` keeps the old grep's job: a stamp must not depend on
    # tests/.par.* or tests/.cache, which only exist mid-run.
    local f
    # tui/ too, since the suite runs the binary built from it (#199). And every
    # other file a block reads by path: docs/tui.md, docs/board.md, docs/panel.md,
    # docs/layouts.md, docs/reference/options.md, docs/reference/cli.md, docs/install.md,
    # docs/troubleshooting.md, docs/how-it-works.md, docs/reference/states.md, docs/accounts.md,
    # docs/contributing/panel-evals.md, docs/contributing/tui-code.md,
    # the Makefile, all of tests/fixtures, skills/ (install.sh links it), and tests/freeze-rig:
    # the #1173 block
    # reads gate.sh and its helpers. The #1420 block reads the marketplace and the mod's
    # plugin.json, the #1423 block its tsconfig.json.
    # The msg unit tests read the agent-message schema (#1575), and the hook trace rows read the
    # trace-line schema and its examples (#2119). The release-notes
    # block runs .github/release-notes.sh, and the make tui-version block copies .gitignore.
    # The cargo-release action's block runs its check-homes.sh and reads its action.yml.
    # The download block runs .github/download.sh, CI's one release download, and reads the
    # three files whose download steps run it (#1803), and the Release workflow and
    # dist-workspace.toml for that workflow's trigger. The tmux-yank block checks that
    # examples/full.tmux.conf has the line docs/reference/options.md gives (#1814).
    # The #672 block in run.sh fails on one missing here.
    { for f in cockpit.tmux install.sh bootstrap.sh Makefile .gitignore dist-workspace.toml \
               docs/tui.md docs/board.md docs/panel.md docs/layouts.md \
               docs/reference/options.md docs/reference/cli.md docs/reference/states.md \
               docs/install.md docs/troubleshooting.md docs/how-it-works.md \
               docs/accounts.md docs/contributing/panel-evals.md docs/contributing/tui-code.md \
               .claude-plugin/marketplace.json mods/cockpit-events/.claude-plugin/plugin.json \
               mods/cockpit-events/tsconfig.json contracts/agent-message.schema.json \
               contracts/trace-line.schema.json contracts/examples/trace-line/* \
               .github/release-notes.sh .github/download.sh .github/actions/tmux/action.yml \
               .github/workflows/cockpit-tui-release.yml .github/workflows/shellcheck.yml \
               .github/actions/cargo-release/check-homes.sh \
               .github/actions/cargo-release/action.yml scripts/* scripts/lib/* tests/* \
               examples/*; do
          case $f in tests/.*) continue ;; esac
          [ -f "$f" ] && printf '%s\n' "$f"
      done
      find tests/fixtures tests/freeze-rig tests/adapters tui skills \
          -path tui/target -prune -o -type f -print
    } | sort
}

manifest() {
    # shellcheck disable=SC2046  # deliberate word splitting: one path per line
    sha256sum $(tracked) 2>&1
    # A tmux, fzf or git upgrade changes what the suite observes without
    # changing a byte of this repo, so a green stamp must not survive one. So does
    # a cargo or cargo-release upgrade: the make tui-version block runs both, and
    # cargo 1.97 turned a row red that 1.88 and 1.92 pass (#1754). A missing tool
    # keys on its error, which is stable: bash's "command not found" line for
    # cargo, cargo's "no such command" for cargo-release. So a box without
    # cargo-release hits on later runs, and misses once it is installed.
    printf 'tool %s\n' "$(tmux -V 2>&1)" "$(fzf --version 2>&1)" "$(git --version 2>&1)" \
        "$(cargo --version 2>&1)" "$(cargo release --version 2>&1)"
}

case "${1:-check}" in
check)
    [ -r "$STAMP" ] || exit 1
    manifest | diff -q - "$STAMP" >/dev/null || exit 1
    echo "already green at $(sha256sum < "$STAMP" | cut -c1-12) - nothing changed since the last full gate"
    ;;
stamp)
    mkdir -p "$(dirname "$STAMP")" && manifest > "$STAMP" \
        && echo "stamped green at $(sha256sum < "$STAMP" | cut -c1-12)"
    ;;
changed)
    # Files whose content differs from the stamp. With no stamp, fall back to
    # git: everything modified or untracked relative to HEAD.
    if [ -r "$STAMP" ]; then
        # No {64}: mawk has no interval expressions.
        manifest | diff - "$STAMP" | awk '/^[<>] [0-9a-f]+ /{print $3}' | sort -u
    else
        { git diff --name-only HEAD 2>/dev/null
          git ls-files -o --exclude-standard 2>/dev/null; } | sort -u
    fi
    ;;
files)
    tracked
    ;;
*)  echo "usage: tests/green.sh [check|stamp|changed|files]" >&2; exit 2 ;;
esac
