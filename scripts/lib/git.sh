#!/usr/bin/env bash
# Sourced, never run. Shadows git: an agent can write its repo's config, and
# fsmonitor, filters, textconv, external diff and hooks there run as the user.
# The lists are cockpit-tui's (tui/src/data/gitsafe.rs), copied so the worktree
# hook runs with no binary; tests/run.sh pins the copy to `cockpit-tui git-flags`.

# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# Every git git() runs, the filter-driver read before it too, stops at a bound: GIT_BOUND
# seconds, GIT_BOUND_TREE for the review's reads of the whole tree, and GIT_BOUND_WORKTREE for
# the worktree hooks' add and remove, which check a tree out or delete one. Past the bound git()
# says so on stderr and returns 124. With no timeout on PATH it runs no git, says BOUND_MISS and
# returns 125 (#2572).
GIT_BOUND=10
GIT_BOUND_TREE=60
GIT_BOUND_WORKTREE=300
# git_bound decides both how long and how: GIT_HOW, bound's arguments for that git. timeout(1)
# without --foreground puts git in a process group of its own and kills that group at the
# bound, but then a signal to the caller's group (a closed popup's HUP) no longer reaches git,
# and the caller's trap waits out the bound. With --foreground git stays in the caller's group,
# and "children of COMMAND will not be timed out" (timeout(1)). So every git that starts no
# child runs with --foreground, and those that do keep the group kill: worktree add and remove,
# and add, diff and diff-index, which start a "git status --porcelain=2" in each dirty
# submodule. Those five end at their own end or their bound, not at a HUP to the caller's group.
# GIT_TRACE=1 with git.sh's flags, git 2.53: worktree add starts 4 gits (git branch, git reset
# --hard ...), worktree remove 2, add -A, add -N, diff and diff-index 1 per dirty submodule, and
# list, prune, show-ref, check-ref-format, rev-parse, diff-tree, ls-files, write-tree, cat-file,
# update-index, config and branch -d none.
git_bound() {                  # <subcommand> [<its first argument>]: GIT_HOW
    case "$1 ${2-}" in
        "worktree add"|"worktree remove") GIT_HOW=("$GIT_BOUND_WORKTREE") ;;
        "add "*|"diff "*|"diff-index "*) GIT_HOW=("$GIT_BOUND_TREE") ;;
        "diff-tree "*|"ls-files "*|"write-tree "*|"cat-file "*|"update-index "*)
            GIT_HOW=(--foreground "$GIT_BOUND_TREE") ;;
        *) GIT_HOW=(--foreground "$GIT_BOUND") ;;
    esac
}
git_why() {                    # <rc> <subcommand> [<its first argument>]: REPLY, why a git() call
    local what=$2               # that ended <rc> ran past its bound (124) or not at all (125);
    case $1 in                  # 1 for any other rc, which is git's own
        124)
            case $2 in worktree) what="$2 ${3-}" ;; esac
            git_bound "${@:2}"
            REPLY="git $what timed out after ${GIT_HOW[${#GIT_HOW[@]}-1]} s" ;;
        125) REPLY=$BOUND_MISS ;;
        *) return 1 ;;
    esac
}

GIT_SAFE=(--no-optional-locks -c core.fsmonitor=false -c core.hooksPath=/dev/null -c core.pager=cat -c log.showSignature=false)
GIT_NOFETCH=(-c protocol.allow=never -c protocol.file.allow=never -c protocol.ssh.allow=never -c protocol.git.allow=never
    -c protocol.http.allow=never -c protocol.https.allow=never -c protocol.ext.allow=never)

# The repo's drivers by name, read once per dir: GIT_DRV, the -c flags that blank each filter
# driver, and GIT_TCV, the diff drivers that set a textconv. 1, 124 or 125 when git() must refuse.
git_drivers() {                # <dir>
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
    local dir=$1
    GIT_DRV=() GIT_TCV=()
    if [ -z "$dir" ] || [ -d "$dir" ]; then
        # The cache key is set or not, apart from its value: an empty -C matches an
        # unset key read as "", which skipped the read and its flags (#2538).
        if [ -z "${_git_dir+set}" ] || [ "$_git_dir" != "$dir" ]; then
            _git_dir=$dir _git_drv=() _git_tcv=() _git_bad='' _git_rc=''
            local k n nl=$'\n' seen=$'\n'   # a config name holds no newline
            while IFS= read -r -d '' k; do
                case $k in
                    rc=*) _git_rc=${k#rc=}; continue ;;
                    # git_env's textconv drivers. Its pairs go through the environment, which
                    # splits at no `=`, so such a name needs no refusal.
                    diff.*.textconv)
                        n=${k#diff.}; n=${n%.textconv}
                        case $seen in *"${nl}d $n$nl"*) continue ;; esac
                        seen+="d $n$nl"; _git_tcv+=("$n"); continue ;;
                esac
                k=${k#filter.}
                case $k in *.*) n=${k%.*} ;; *) continue ;; esac
                case $n in *=*) _git_bad=1; continue ;; esac
                case $seen in *"${nl}f $n$nl"*) continue ;; esac
                seen+="f $n$nl"
                _git_drv+=(-c "filter.$n.clean=" -c "filter.$n.smudge=" -c "filter.$n.process=" -c "filter.$n.required=false")
            done < <(git_bound config
                     GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' bound "${GIT_HOW[@]}" git -C "$dir" "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" \
                         config -z --name-only --get-regexp '^filter\.|^diff\..*\.textconv$' 2>/dev/null </dev/null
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
        GIT_DRV=(${_git_drv[@]+"${_git_drv[@]}"}) GIT_TCV=(${_git_tcv[@]+"${_git_tcv[@]}"})
    fi
}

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
    local drv=() sub=${!i-} j=$((i + 1)) arg how rc
    arg=${!j-}
    git_bound "$sub" "$arg"; how=("${GIT_HOW[@]}")
    case ${!i-} in
        # These never read the worktree, so they cannot reach a filter. `worktree add`
        # checks out and so runs the repo's filters: accepted, since only claude's own hook calls it
        # and neutralising would leave LFS pointer files in the tree.
        rev-parse|symbolic-ref|for-each-ref|show-ref|config|log|show|cat-file|merge-base|rev-list|ls-tree|describe|name-rev|update-ref|branch|worktree) ;;
        # Anything else might; the repo names the driver, so neutralise it by name.
        *)
            git_drivers "$dir" || return
            drv=(${GIT_DRV[@]+"${GIT_DRV[@]}"}) ;;
    esac
    case ${!i-} in
        diff|log|show) set -- "${@:1:i}" --no-ext-diff --no-textconv "${@:i+1}" ;;
    esac
    case ${!i-} in
        # A lazy fetch runs the remote the repo names. GIT_ALLOW_PROTOCOL= refuses every transport,
        # a remote helper too, on git < 2.44. Only the worktree hook's add may fetch.
        worktree) bound "${how[@]}" git "${GIT_SAFE[@]}" ${drv[@]+"${drv[@]}"} "$@" ;;
        *) GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' bound "${how[@]}" git "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" ${drv[@]+"${drv[@]}"} "$@" ;;
    esac
    rc=$?
    git_why "$rc" "$sub" "$arg" && echo "git.sh: $REPLY" >&2
    return "$rc"
}

# revdiff runs its own git, with our environment and none of git()'s flags: git_env gives that git
# the same guards. GIT_CONFIG_COUNT, GIT_CONFIG_KEY_<n> and GIT_CONFIG_VALUE_<n> override the config
# files as -c does (git 2.31, git-config(1) ENVIRONMENT); GIT_OPTIONAL_LOCKS=0 is --no-optional-locks.
git_env() {                    # <dir>: GIT_ENV, NAME=value words for env(1); git_drivers' refusal
    local i=0 n
    git_drivers "$1" || return
    GIT_ENV=(GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL= GIT_PAGER=cat)
    set -- "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" ${GIT_DRV[@]+"${GIT_DRV[@]}"} -c core.attributesFile=/dev/null
    while [ $# -gt 0 ]; do
        case $1 in
            --no-optional-locks) GIT_ENV+=(GIT_OPTIONAL_LOCKS=0) ;;
            -c) GIT_ENV+=("GIT_CONFIG_KEY_$i=${2%%=*}" "GIT_CONFIG_VALUE_$i=${2#*=}")
                i=$((i + 1)); shift ;;
            *) echo "git.sh: git_env has no environment for $1" >&2; return 1 ;;
        esac
        shift
    done
    # revdiff's diff passes no --no-textconv, and an empty textconv is still a set one that git
    # fails to run (userdiff.c): cat gives the raw text.
    for n in ${GIT_TCV[@]+"${GIT_TCV[@]}"}; do
        GIT_ENV+=("GIT_CONFIG_KEY_$i=diff.$n.textconv" "GIT_CONFIG_VALUE_$i=cat"); i=$((i + 1))
    done
    GIT_ENV+=("GIT_CONFIG_COUNT=$i")
}

# git() on an index copy, GIT_INDEX_FILE=<copy>, with the copy written whole. A copy git splits
# (core.splitIndex in the repo's config, or an index split already) gets its shared part, a new
# sharedindex.<sha>, written into the repo's git dir, not beside the copy (#2439). A sparse index
# copy is written full (git-config(1), index.sparse), since add -N in git before 2.56 can crash
# collapsing an intent-to-add entry in a sparse folder (#2412). The real index never gets these
# flags, so a write leaves a user's split index split and a sparse index sparse. cockpit-tui's half of this
# rule is command() in tui/src/data/gitsafe.rs (#2388).
copy_git() {                   # <index copy> <git args...>
    local idx=$1
    shift
    GIT_INDEX_FILE=$idx git -c core.splitIndex=false -c index.sparse=false "$@"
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
