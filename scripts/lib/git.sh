#!/usr/bin/env bash
# Sourced, never run. Shadows git: an agent can write its repo's config, and
# fsmonitor, filters, textconv, external diff and hooks there run as the user.
# The lists are cockpit-tui's (tui/src/data/gitsafe.rs), copied so the worktree
# hook runs with no binary; tests/run.sh pins the copy to `cockpit-tui git-flags`.

# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# Every git git() runs, the filter-driver read before it too, stops at a bound: GIT_BOUND
# seconds, and GIT_BOUND_WORKTREE for the worktree hooks' add and remove, which check a tree
# out or delete one. timeout(1) signals git's whole process group, so nothing it started stays.
# Past the bound git() says so on stderr and returns 124. With no timeout on PATH it runs no
# git, says BOUND_MISS and returns 125 (#2572).
GIT_BOUND=10
GIT_BOUND_WORKTREE=300
git_bound() {                  # <subcommand> [<its first argument>]: REPLY, git()'s bound in s
    case "$1 ${2-}" in
        "worktree add"|"worktree remove") REPLY=$GIT_BOUND_WORKTREE ;;
        *) REPLY=$GIT_BOUND ;;
    esac
}
git_why() {                    # <rc> <subcommand> [<its first argument>]: REPLY, why a git() call
    local what=$2               # that ended <rc> ran past its bound (124) or not at all (125);
    case $1 in                  # 1 for any other rc, which is git's own
        124)
            case $2 in worktree) what="$2 ${3-}" ;; esac
            git_bound "${@:2}"
            REPLY="git $what timed out after $REPLY s" ;;
        125) REPLY=$BOUND_MISS ;;
        *) return 1 ;;
    esac
}

GIT_SAFE=(--no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.pager=cat -c log.showSignature=false)
GIT_NOFETCH=(-c protocol.allow=never -c protocol.file.allow=never -c protocol.ssh.allow=never -c protocol.git.allow=never
    -c protocol.http.allow=never -c protocol.https.allow=never -c protocol.ext.allow=never)

git() {
    local i=1 n=$# dir=. a
    while [ "$i" -le "$n" ]; do
        a=${!i}
        case $a in
            -C) i=$((i + 1)); dir=${!i} ;;
            -c) i=$((i + 1)) ;;
            -*) ;;
            *) break ;;
        esac
        i=$((i + 1))
    done
    local drv=() sub=${!i-} j=$((i + 1)) arg secs rc
    arg=${!j-}
    git_bound "$sub" "$arg"; secs=$REPLY
    case ${!i-} in
        # These never read the worktree, so they cannot reach a filter. `worktree add`
        # checks out and so runs the repo's filters: accepted, since only claude's own hook calls it
        # and neutralising would leave LFS pointer files in the tree.
        rev-parse|symbolic-ref|for-each-ref|show-ref|config|log|show|cat-file|merge-base|rev-list|ls-tree|describe|name-rev|update-ref|branch|worktree) ;;
        # Anything else might; the repo names the driver, so neutralise it by name.
        *)
            # git-flags --filters: every key of every driver blanked, and an empty
            # driver is no filter; required=false keeps that legal. A name with `=`
            # cannot be blanked (git splits -c at the first `=`), so it is refused.
            # Cached for the shell's lifetime per dir, which assumes a single -C. git config
            # exits 0 with names or 1 with none; any other end, or no rc record (the
            # substitution killed), leaves the drivers unknown, so it refuses (#2538). The rc
            # rides in the stream, as bash 4 has no wait for a process substitution.
            # A -C dir that is not empty and no directory holds no config to plant a driver, and
            # git fails on it before it reads one: nothing to blank, and the git below says why
            # (#2538). An empty -C is git's current dir (git.c chdirs only for a non-empty
            # path), so it is read. The loop reads to the end, the rc record too, also past a
            # refused name.
            if [ -z "$dir" ] || [ -d "$dir" ]; then
                # The cache key is set or not, apart from its value: an empty -C matches an
                # unset key read as "", which skipped the read and its flags (#2538).
                if [ -z "${_git_dir+set}" ] || [ "$_git_dir" != "$dir" ]; then
                    _git_dir=$dir _git_drv=() _git_bad='' _git_rc=''
                    local k n nl=$'\n' seen=$'\n'   # a config name holds no newline
                    while IFS= read -r -d '' k; do
                        case $k in rc=*) _git_rc=${k#rc=}; continue ;; esac
                        k=${k#filter.}
                        case $k in *.*) n=${k%.*} ;; *) continue ;; esac
                        case $n in *=*) _git_bad=1; continue ;; esac
                        case $seen in *"$nl$n$nl"*) continue ;; esac
                        seen+=$n$nl
                        _git_drv+=(-c "filter.$n.clean=" -c "filter.$n.smudge=" -c "filter.$n.process=" -c "filter.$n.required=false")
                    done < <(GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' bound "$GIT_BOUND" git -C "$dir" "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" \
                                 config -z --name-only --get-regexp '^filter\.' 2>/dev/null </dev/null
                                 printf 'rc=%d\0' "$?")
                fi
                if [ -n "$_git_bad" ]; then
                    echo "git.sh: refusing: filter driver name contains '='" >&2
                    return 1
                fi
                case $_git_rc in
                    0|1) ;;
                    124|125)
                        unset _git_dir   # read again next time
                        git_why "$_git_rc" config
                        echo "git.sh: refusing: $REPLY, reading the filter drivers" >&2
                        return "$_git_rc" ;;
                    *)
                        unset _git_dir   # read again next time, -C "" too
                        echo "git.sh: refusing: git config could not read the filter drivers (rc ${_git_rc:-none})" >&2
                        return 1 ;;
                esac
                drv=(${_git_drv[@]+"${_git_drv[@]}"})
            fi ;;
    esac
    case ${!i-} in
        diff|log|show) set -- "${@:1:i}" --no-ext-diff --no-textconv "${@:i+1}" ;;
    esac
    case ${!i-} in
        # A lazy fetch runs the remote the repo names. GIT_ALLOW_PROTOCOL= refuses every transport,
        # a remote helper too, on git < 2.44. Only the worktree hook's add may fetch.
        worktree) bound "$secs" git "${GIT_SAFE[@]}" ${drv[@]+"${drv[@]}"} "$@" ;;
        *) GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' bound "$secs" git "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" ${drv[@]+"${drv[@]}"} "$@" ;;
    esac
    rc=$?
    git_why "$rc" "$sub" "$arg" && echo "git.sh: $REPLY" >&2
    return "$rc"
}

# git() on an index copy, GIT_INDEX_FILE=<copy>, with the copy written whole. A copy git splits
# (core.splitIndex in the repo's config, or an index split already) gets its shared part, a new
# sharedindex.<sha>, written into the repo's git dir, not beside the copy (#2439). The real index
# never gets the flag, so a write leaves a user's split index split. cockpit-tui's half of this
# rule is command() in tui/src/data/gitsafe.rs (#2388).
copy_git() {                   # <index copy> <git args...>
    local idx=$1
    shift
    GIT_INDEX_FILE=$idx git -c core.splitIndex=false "$@"
}

# One line for every caller that would otherwise show an empty or "no changes" result
# for a repo git() refuses. `version` is not on the allowlist above, so it takes the
# same driver scan and fails the same way; the scan is cached for the dir.
# shellcheck disable=SC2034  # read by the callers
GIT_REFUSAL="cockpit: refusing this repo: a git filter driver name contains '=' (see #331)"
git_refused() {                # <dir>: 0 when git() would refuse that dir, 1 when not, and
    local rc                    # git()'s 124 or 125 when the filter read could not tell
    git -C "$1" version >/dev/null 2>&1; rc=$?
    case $rc in
        1) return 0 ;;
        124|125) return "$rc" ;;
        *) return 1 ;;          # 128 is a bad -C, not a refusal
    esac
}
