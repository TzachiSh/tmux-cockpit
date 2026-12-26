#!/usr/bin/env bash
# Sourced, never run. Shadows git: an agent can write its repo's config, and
# fsmonitor, filters, textconv, external diff and hooks there run as the user.
# The lists are cockpit-tui's (tui/src/data/gitsafe.rs), copied so the worktree
# hook runs with no binary. No test compares the copy with `cockpit-tui git-flags`:
# change both together.

# shellcheck source=bound.sh
. "${BASH_SOURCE[0]%/*}/bound.sh" || return 1

# Every git git() runs, the config read before it too, stops at a bound: GIT_BOUND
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
# submodule (diff no longer does, as git() passes --ignore-submodules=dirty, and keeps the mode). Those five end at their own end or their bound, not at a HUP to the caller's group.
# GIT_TRACE=1 with git.sh's flags, git 2.53: worktree add starts 4 gits (git branch, git reset
# --hard ...), worktree remove 2, add -A, add -N and diff-index 1 per dirty submodule, and
# diff (its --ignore-submodules=dirty), list, prune, show-ref, check-ref-format, rev-parse, diff-tree, ls-files, write-tree, cat-file,
# update-index, config and branch -d none.
git_bound() {                  # <subcommand> [<its first argument>]: GIT_HOW
    case "$1 ${2-}" in
        "worktree add"|"worktree remove") GIT_HOW=("$GIT_BOUND_WORKTREE") ;;
        "add "*|"diff "*|"diff-index "*) GIT_HOW=("$GIT_BOUND_TREE") ;;
        "diff-tree "*|"ls-files "*|"write-tree "*|"cat-file "*|"update-index "*|"blame "*)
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

# <name>: "ok" for a name of printable ASCII or valid UTF-8, "bad" for one that is not UTF-8,
# "noiconv" for one past ASCII with no iconv to check it. The ASCII test runs under the C locale, so
# it reads bytes, and iconv starts only for a name past ASCII.
git_name_text() {
    local LC_ALL=C
    case $1 in *[!\ -~]*) ;; *) echo ok; return ;; esac
    command -v iconv >/dev/null 2>&1 || { echo noiconv; return; }
    if printf '%s' "$1" | iconv -f UTF-8 -t UTF-8 >/dev/null 2>&1; then echo ok; else echo bad; fi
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
    local drv=() hk=() sub=${!i-} j=$((i + 1)) arg how rc bad
    arg=${!j-}
    git_bound "$sub" "$arg"; how=("${GIT_HOW[@]}")
    case ${!i-} in
        # These never read the worktree, so they cannot reach a filter, and they write no ref and
        # no index, so they fire no hook.
        rev-parse|symbolic-ref|for-each-ref|show-ref|config|log|show|cat-file|merge-base|rev-list|ls-tree|describe|name-rev) ;;
        # Anything else might; the repo names the driver and the hook, so neutralise each by name.
        *)
            # Hooks: core.hooksPath=/dev/null covers only the hooks folder. From git 2.54 a repo's
            # config can name a hook too (hook.<name>.command and .event), and git has no one
            # switch for those, so each is switched off by name, hook.<name>.enabled=false, which
            # an older git ignores (#2895). On 2.54.0 such a hook fires on add, update-index and
            # write-tree (post-index-change), on update-ref and branch (reference-transaction) and
            # on worktree add (both, and post-checkout). update-ref, branch and worktree reach no
            # filter, so they take the hook flags alone and a filter name refuses none of them.
            # `worktree add` checks out and so runs the repo's filters: accepted, since only
            # claude's own hook calls it and neutralising would leave LFS pointer files in the tree.
            # git-flags --filters: every key of every driver blanked, and an empty
            # driver is no filter; required=false keeps that legal. A name with `=`
            # cannot be blanked (git splits -c at the first `=`), so it is refused.
            # Cached for the shell's lifetime per dir, which assumes a single -C. The read
            # lists every config name and keeps the filter and the hook ones, so git config
            # exits 0 with names or with none. A read by pattern exits 1 with none, and 1 is also
            # what bound gives when timeout itself failed, which then read as none (#2910).
            # Any end but 0, or no rc record (the substitution killed), leaves the drivers and
            # the hooks unknown, so it refuses (#2538). The rc rides in the stream, as bash 4 has no
            # wait for a process substitution.
            # A -C dir that is not empty and no directory holds no config to plant a driver, and
            # git fails on it before it reads one: nothing to blank, and the git below says why
            # (#2538). An empty -C is git's current dir (git.c chdirs only for a non-empty
            # path), so it is read. The loop reads to the end, the rc record too, also past a
            # refused name.
            if [ -z "$dir" ] || [ -d "$dir" ]; then
                # The cache key is set or not, apart from its value: an empty -C matches an
                # unset key read as "", which skipped the read and its flags (#2538).
                if [ -z "${_git_dir+set}" ] || [ "$_git_dir" != "$dir" ]; then
                    _git_dir=$dir _git_drv=() _git_hk=() _git_bad='' _git_hbad='' _git_rc=''
                    local k n what nl=$'\n' seen=$'\n'   # a config name holds no newline
                    while IFS= read -r -d '' k; do
                        case $k in rc=*) _git_rc=${k#rc=}; continue ;; esac
                        case $k in
                            filter.*.*) k=${k#filter.}; n=${k%.*} bad='' what=f ;;
                            hook.*.*) k=${k#hook.}; n=${k%.*} bad='' what=h ;;
                            *) continue ;;
                        esac
                        # A name that is not UTF-8 cannot pass as an argument everywhere: a timeout
                        # with a UTF-8 argument parser refuses it before git starts.
                        case $n in
                            *=*) bad='=' ;;
                            *) case $(git_name_text "$n") in bad) bad=utf8 ;; noiconv) bad=noiconv ;; esac ;;
                        esac
                        if [ -n "$bad" ]; then
                            case $what in f) _git_bad=$bad ;; h) _git_hbad=$bad ;; esac
                            continue
                        fi
                        case $seen in *"$nl$what$n$nl"*) continue ;; esac
                        seen+=$what$n$nl
                        case $what in
                            f) _git_drv+=(-c "filter.$n.clean=" -c "filter.$n.smudge=" -c "filter.$n.process=" -c "filter.$n.required=false") ;;
                            h) _git_hk+=(-c "hook.$n.enabled=false") ;;
                        esac
                    done < <(git_bound config
                             GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' LC_ALL=C bound "${GIT_HOW[@]}" git -C "$dir" "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" \
                                 config -z --name-only --list 2>/dev/null </dev/null
                                 printf 'rc=%d\0' "$?")
                fi
                case $sub in
                    update-ref|branch|worktree) bad='' ;;
                    *) bad=$_git_bad ;;
                esac
                if [ -n "$bad" ]; then
                    case $bad in
                        utf8) echo "git.sh: refusing: filter driver name is not valid UTF-8" >&2 ;;
                        noiconv) echo "git.sh: refusing: a filter driver name is not plain ASCII, and no iconv is on PATH to check it" >&2 ;;
                        *) echo "git.sh: refusing: filter driver name contains '='" >&2 ;;
                    esac
                    return 1
                fi
                if [ -n "$_git_hbad" ]; then
                    case $_git_hbad in
                        utf8) echo "git.sh: refusing: hook name is not valid UTF-8" >&2 ;;
                        noiconv) echo "git.sh: refusing: a hook name is not plain ASCII, and no iconv is on PATH to check it" >&2 ;;
                        *) echo "git.sh: refusing: hook name contains '='" >&2 ;;
                    esac
                    return 1
                fi
                case $_git_rc in
                    0) ;;
                    124|125)
                        unset _git_dir   # read again next time
                        git_why "$_git_rc" config
                        echo "git.sh: refusing: $REPLY, reading the repo's config" >&2
                        return "$_git_rc" ;;
                    *)
                        unset _git_dir   # read again next time, -C "" too
                        echo "git.sh: refusing: git config could not read the repo's config (rc ${_git_rc:-none})" >&2
                        return 1 ;;
                esac
                hk=(${_git_hk[@]+"${_git_hk[@]}"})
                case $sub in
                    update-ref|branch|worktree) ;;
                    *) drv=(${_git_drv[@]+"${_git_drv[@]}"}) ;;
                esac
            fi ;;
    esac
    # No external diff and no textconv: a textconv file shows as git's "Binary files differ" or
    # its plain text. A diff runs no git status in a submodule or an embedded repo, which would
    # run under that repo's own config, and no second diff inside one (diff.submodule=diff):
    # --ignore-submodules=dirty still shows a moved commit, --submodule=short as one line. A
    # caller's own --ignore-submodules comes later and wins. revdiff's git takes these too
    # (scripts/revdiff-git/git, #2887).
    case ${!i-} in
        diff) set -- "${@:1:i}" --no-ext-diff --no-textconv --ignore-submodules=dirty --submodule=short "${@:i+1}" ;;
        log|show) set -- "${@:1:i}" --no-ext-diff --no-textconv "${@:i+1}" ;;
        blame) set -- "${@:1:i}" --no-textconv "${@:i+1}" ;;
    esac
    case ${!i-} in
        # A lazy fetch runs the remote the repo names. GIT_ALLOW_PROTOCOL= refuses every transport,
        # a remote helper too, on git < 2.44. Only the worktree hook's add may fetch.
        worktree) bound "${how[@]}" git "${GIT_SAFE[@]}" ${hk[@]+"${hk[@]}"} "$@" ;;
        *) GIT_NO_LAZY_FETCH=1 GIT_ALLOW_PROTOCOL='' bound "${how[@]}" git "${GIT_SAFE[@]}" "${GIT_NOFETCH[@]}" ${drv[@]+"${drv[@]}"} ${hk[@]+"${hk[@]}"} "$@" ;;
    esac
    rc=$?
    git_why "$rc" "$sub" "$arg" && echo "git.sh: $REPLY" >&2
    return "$rc"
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
# same driver scan and fails the same way. It reads the drivers again each time, and git()
# keeps that read for the dir's later calls.
# shellcheck disable=SC2034  # read by the callers
GIT_REFUSAL_EQ="cockpit: refusing this repo: a git filter driver name contains '=' (see #331)"
GIT_REFUSAL=$GIT_REFUSAL_EQ
GIT_REFUSAL_UTF8="cockpit: refusing this repo: a git filter driver name is not valid UTF-8 (see #2887)"
GIT_REFUSAL_NOICONV="cockpit: refusing this repo: a git filter driver name is not plain ASCII, and no iconv is on PATH to check it (see #2887)"
GIT_REFUSAL_HOOK_EQ="cockpit: refusing this repo: a git hook name contains '=' (see #2895)"
GIT_REFUSAL_HOOK_UTF8="cockpit: refusing this repo: a git hook name is not valid UTF-8 (see #2895)"
GIT_REFUSAL_HOOK_NOICONV="cockpit: refusing this repo: a git hook name is not plain ASCII, and no iconv is on PATH to check it (see #2895)"
GIT_REFUSAL_READ="cockpit: refusing this repo: git config could not read its config (see #2910)"
git_refused() {                # <dir>: 0 when git() would refuse that dir, 1 when not, and
    local rc                    # git()'s 124 or 125 when the filter read could not tell
    unset _git_dir              # read the drivers now, not from an earlier review (#2887)
    git -C "$1" version >/dev/null 2>&1; rc=$?
    # shellcheck disable=SC2034  # GIT_REFUSAL is read by git_refused's callers
    case $rc in
        1) case ${_git_bad-}:${_git_hbad-} in                    # what callers say
               utf8:*) GIT_REFUSAL=$GIT_REFUSAL_UTF8 ;;
               noiconv:*) GIT_REFUSAL=$GIT_REFUSAL_NOICONV ;;
               ?*:*) GIT_REFUSAL=$GIT_REFUSAL_EQ ;;
               :utf8) GIT_REFUSAL=$GIT_REFUSAL_HOOK_UTF8 ;;
               :noiconv) GIT_REFUSAL=$GIT_REFUSAL_HOOK_NOICONV ;;
               :?*) GIT_REFUSAL=$GIT_REFUSAL_HOOK_EQ ;;
               *) GIT_REFUSAL=$GIT_REFUSAL_READ ;;               # no bad name: the read failed
           esac
           return 0 ;;
        124|125) return "$rc" ;;
        *) return 1 ;;          # 128 is a bad -C, not a refusal
    esac
}
