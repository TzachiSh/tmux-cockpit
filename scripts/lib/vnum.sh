#!/usr/bin/env bash
# Sourced, never run. A builtin only, but for running_tmux's tmux: install.sh's fail rows must
# still be right on a PATH with nothing on it.

# 0.74.3 -> 0074003, 3.7c -> 3007000, "1.85.0 (abc)" -> 1085000.
vnum() {
    local v=${1%% *}; v=${v#v}; local IFS=.
    # shellcheck disable=SC2086  # split on the dots is the point
    set -- $v
    local a=${1:-0} b=${2:-0} c=${3:-0}
    a=${a%%[!0-9]*}; b=${b%%[!0-9]*}; c=${c%%[!0-9]*}
    printf '%d%03d%03d\n' "${a:-0}" "${b:-0}" "${c:-0}"
}

# Is version <have> at least <floor>? The tmux floor's one grade (#545): a build
# from master says next-X.Y, X.Y being the release it leads to, so it is graded
# as X.Y. A word with no number left (master, openbsd-7.5, empty) passes: no
# floor can grade it, and refusing to load over it would lock a user out.
# next-<floor> passes on purpose: an early next-3.8 may lack a 3.8 feature, but
# refusing it would lock out the late master builds that have them all.
# A leading v (v3.7) is dropped first, so revdiff's v1.13.0-abc1234-date is graded by its x.y.z.
# A letter right after X.Y is a later release of it: 3.8 < 3.8a < 3.8b < 3.9. vnum drops the
# letter, so it decides only between two equal numbers (#2995).
vnum_ge() {                   # vnum_ge <have> <floor>
    case "${2-}" in [0-9]*) ;; *)
        printf "vnum_ge: <floor> is not a version: '%s'\n" "${2-}" >&2; return 2 ;;
    esac
    local v=${1-}; v=${v#v}; v=${v#next-}
    case "$v" in [0-9]*) ;; *) return 0 ;; esac
    local LC_ALL=C x y l='' m='' re='^[0-9]+\.[0-9]+([a-z])'
    x=$(vnum "$v") y=$(vnum "$2")
    [ "$x" -eq "$y" ] || { [ "$x" -gt "$y" ]; return; }
    [[ $v =~ $re ]] && l=${BASH_REMATCH[1]}
    [[ $2 =~ $re ]] && m=${BASH_REMATCH[1]}
    [[ ! $l < $m ]]
}

# running_tmux: REPLY is the version of the tmux server that runs, or of the installed tmux when
# none does, "" for no tmux. After an upgrade the old server runs on, and it is the one that has
# the old faults (#2995). A busy server can cut the answer to "" (docs/troubleshooting.md), so it
# is asked three times, and one that never says is "", which vnum_ge lets through.
running_tmux() {
    local i
    for i in 1 2 3; do
        REPLY=$(tmux display-message -p '#{version}' 2>/dev/null) || {
            REPLY=$(tmux -V 2>/dev/null); REPLY=${REPLY#tmux }; return 0; }
        [ -z "$REPLY" ] || return 0
    done
}

# Does cockpit-tui version <have> meet <want>? SemVer's order (#1747), where vnum alone drops a
# pre-release and grades 0.8.2-rc.1 as 0.8.2. The X.Y.Z core decides first. On an equal core a
# pre-release is below the release, and two pre-releases go by their dot-separated identifiers
# in turn: numbers by value and below any word, words in ASCII order, and a run that starts the
# other is below it (https://semver.org/#spec-item-11). Not for tmux, whose versions are not
# SemVer (3.7c, next-3.9): vnum_ge grades those.
semver_ge() {                 # semver_ge <have> <want>
    local h=$1 w=$2 hp='' wp='' x y xn yn i LC_ALL=C
    case $h in *-*) hp=${h#*-} h=${h%%-*} ;; esac
    case $w in *-*) wp=${w#*-} w=${w%%-*} ;; esac
    x=$(vnum "$h") y=$(vnum "$w")
    [ "$x" -eq "$y" ] || { [ "$x" -gt "$y" ]; return; }
    [ -n "$hp" ] || return 0
    [ -n "$wp" ] || return 1
    local IFS=.
    # shellcheck disable=SC2206  # the split on the dots is the point
    local -a hids=($hp) wids=($wp)
    for ((i = 0; i < ${#hids[@]} && i < ${#wids[@]}; i++)); do
        x=${hids[i]} y=${wids[i]}
        [ "$x" = "$y" ] && continue
        case $x in *[!0-9]*) xn=0 ;; *) xn=1 ;; esac
        case $y in *[!0-9]*) yn=0 ;; *) yn=1 ;; esac
        if [ "$xn$yn" = 11 ]; then [ "$x" -gt "$y" ]; return; fi
        if [ "$xn" != "$yn" ]; then [ "$yn" = 1 ]; return; fi
        [[ $x > $y ]]; return
    done
    [ "${#hids[@]}" -ge "${#wids[@]}" ]
}
