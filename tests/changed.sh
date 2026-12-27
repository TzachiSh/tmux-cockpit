#!/usr/bin/env bash
# Print the ordinals of the blocks a change could have broken, for PAR_BLOCKS.
# A DEVELOPER LOOP, not a gate -- the full parallel suite still runs at merge,
# and `make gate` runs it whenever the green stamp does not match.
#
# Which blocks exercise which script is DERIVED, not declared: each block's body
# is grepped for the scripts it runs, and top-level helpers are resolved first
# (a block that calls st() depends on whatever st()'s body names -- 9 of the 115
# blocks reach agent-state only that way), and so are the helpers a helper calls, to
# any depth (#838). Measured: deriving needs a marker on 5 blocks; mapping by block
# title would need one on 59.
#
# Prints "ALL" when it cannot be sure. Every unknown path takes that branch.
#
#   tests/changed.sh            the files tests/green.sh reports as changed
#   tests/changed.sh FILE...    these files instead, as paths from the repo root
#   tests/changed.sh --each FILE...   each file's own blocks, one line per file
set -u
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
RUN="$DIR/tests/run.sh"
cd "$DIR" || exit 1
TBL=$(mktemp) || exit 1
# HUP, INT and TERM are trapped here, and the exit trap ignores all three first, as par.sh
# does (#1127, #1171): with no trap of its own, a second such signal during the first's
# handling kills bash before the table is removed.
chg_clean() { trap '' HUP INT TERM; rm -f -- "$TBL"; }
chg_sig() { trap '' HUP INT TERM; exit $((128 + $1)); }
trap chg_clean EXIT
trap 'chg_sig 1' HUP; trap 'chg_sig 2' INT; trap 'chg_sig 15' TERM

SCRIPTS='agent-context agent-state cockpit-board cockpit-info cockpit-panel key-popup review-gate tm tmux-branch tmux-jump tmux-move tmux-open-path tmux-review tmux-where tui-fetch worktree-create worktree-remove'

# ordinal <TAB> title <TAB> files-it-uses
awk -v scripts="$SCRIPTS" '
function note(arr, line,   i, n, S, s, p) {
    n = split(scripts, S, " ")
    # The trailing class matters: scripts/tm must not match scripts/tmux-where.
    for (i = 1; i <= n; i++) if (line ~ ("scripts/" S[i] "([^A-Za-z0-9_-]|$)")) arr["scripts/" S[i]] = 1
    if (line ~ /cockpit\.tmux/)  arr["cockpit.tmux"] = 1
    if (line ~ /install\.sh/)    arr["install.sh"] = 1
    if (line ~ /review-store/)   arr["scripts/lib/review-store.sh"] = 1
    # the libs tmux-review sources: run.sh greps some of them by path
    if (match(line, /scripts\/lib\/review-[a-z]+\.sh/)) arr[substr(line, RSTART, RLENGTH)] = 1
    if (line ~ /examples\//)     arr["examples"] = 1
    # Any file named from the repo root, "$DIR/docs/board.md" or "$DIR"/Makefile:
    # docs and the Makefile are read by blocks too, not only scripts (#672).
    s = line
    while (match(s, /[$][{]?DIR[}]?["]?\/[A-Za-z0-9_.\/-]+/)) {
        p = substr(s, RSTART, RLENGTH); sub(/^[^\/]*\//, "", p)
        sub(/(\/\.?)+$/, "", p); arr[p] = 1          # "scripts/" and "scripts/." are "scripts"
        s = substr(s, RSTART + RLENGTH)
    }
}
FNR == NR {                                       # pass 1: the top-level helpers
    if ($0 ~ /^[A-Za-z_][A-Za-z_0-9]*\(\) *\{/) { fn = $0; sub(/\(\).*/, "", fn); infn = 1; d = 0 }
    if (infn) {
        o = $0; c = $0; d += gsub(/\{/, "", o) - gsub(/\}/, "", c)
        delete h; note(h, $0); for (k in h) H[fn] = H[fn] " " k
        FN[fn] = 1; B[fn] = B[fn] "\n" $0
        if (d <= 0) infn = 0
    }
    next
}
# Between the passes: a helper inherits the files of every helper it calls, and theirs,
# to a fixed point (#838). av_bindrow names no script, but calls av_once, which runs
# the poller. Only a word in command position is a call -- after a newline, ; & | ( ` {
# and any then, do, else, if, while, until or ! -- so the `local st` in av_gone does not
# make it a caller of st().
FNR == 1 && !closed {
    closed = 1
    lead = "[\n;&|(`{][ \t]*((then|do|else|if|while|until)[ \t]+|![ \t]*)*"
    for (g in FN) {
        s = B[g]
        while (match(s, lead "[A-Za-z_][A-Za-z_0-9]*([ \t\n;)|&`<>]|$)")) {
            w = substr(s, RSTART, RLENGTH); s = substr(s, RSTART + RLENGTH - 1)
            sub(/[ \t\n;)|&`<>]$/, "", w); sub(/^.*[^A-Za-z_0-9]/, "", w)
            if ((w in FN) && w != g) CALL[g, w] = 1
        }
        m = split(H[g], P, " "); for (i = 1; i <= m; i++) if (P[i] != "") HAS[g, P[i]] = 1
    }
    # One level per pass, merged after it: an array grown while a for-in walks it is
    # walked in an order awk leaves undefined.
    do {
        grew = 0; delete ADD
        for (gc in CALL) {
            split(gc, GC, SUBSEP)
            for (hf in HAS) {
                split(hf, HF, SUBSEP)
                if (HF[1] == GC[2] && !((GC[1], HF[2]) in HAS)) ADD[GC[1], HF[2]] = 1
            }
        }
        for (a in ADD) { HAS[a] = 1; grew = 1 }
    } while (grew)
    for (g in FN) H[g] = ""
    for (hf in HAS) { split(hf, HF, SUBSEP); H[HF[1]] = H[HF[1]] " " HF[2] }
}

# A marker credits the block it is WRITTEN FOR, and all five in run.sh sit on
# the line above their block title -- where it reads naturally, and where the
# old rule (add to the current block, then `delete f` on the title) fed every
# one of them to the PREVIOUS block and then threw it away: blocks 4, 7, 13, 23
# and 107 came out with no dependencies at all, so `make test-changed` never
# selected them for the very scripts the marker names. So the files are held in
# pend[] and merged by whichever line comes next -- the title (the marker
# announces the block below it) or any other line (the marker is inside a block
# after all, the shape the file has always supported).
/^# tests: / { for (i = 3; i <= NF; i++) pend[$i] = 1; next }
/^echo "== / { if (t != "") emit(); n++; t = $0; sub(/^echo "== /, "", t); sub(/ =="$/, "", t)
               delete f; for (k in pend) f[k] = 1; delete pend; next }
t == "" { next }
{ for (k in pend) f[k] = 1; delete pend
  note(f, $0)
  # Each word of the line looked up in H, rather than every helper name tried
  # as a regex against the line: the same matches, without compiling hundreds of
  # regexes per line of run.sh.
  w = split($0, W, /[^A-Za-z_0-9]+/)
  for (j = 1; j <= w; j++) if ((W[j] in H) && !(W[j] in seen)) {
      seen[W[j]] = 1
      m = split(H[W[j]], P, " "); for (i = 1; i <= m; i++) if (P[i] != "") f[P[i]] = 1 }
  delete seen }
function emit(   k, s) { s = ""; for (k in f) s = s " " k; printf "%d\t%s\t%s\n", n, t, substr(s, 2) }
END { emit() }
' "$RUN" "$RUN" > "$TBL"

# A dependency may name a directory: "$DIR/scripts/lib" handed to a helper, or
# "$DIR"/scripts/lib/*.sh cut at the glob. It stands for every file under it (#688).
blocks_for() {
    awk -F'\t' -v f="$1" '{ n = split($3, D, " ")
        for (i = 1; i <= n; i++)
            if (D[i] == f || index(f, D[i] "/") == 1) { print $1; break } }' "$TBL"
}

# tests/run.sh: a hunk above the first block is the prelude or a helper and can
# affect anything. A hunk inside a block runs that block.
runsh_blocks() {
    local first ln out
    first=$(grep -n '^echo "== ' "$RUN" | head -1 | cut -d: -f1)
    out=$(git diff -U0 -- tests/run.sh 2>/dev/null |
        awk '/^@@/ { split($3, a, ","); sub(/^\+/, "", a[1]); print a[1] }' |
        while read -r ln; do
            if [ "${ln:-0}" -lt "$first" ]; then echo ALL; return; fi
            awk -v l="$ln" '/^echo "== /{ n++ } NR == l { print n; exit }' "$RUN"
        done)
    # `git diff` is the WORKING TREE against the index, but green.sh compares
    # against the stamp -- so a run.sh edit that has since been staged or
    # committed is still "changed" here and yields no hunk at all. No hunks is
    # not "no blocks": it is "this diff cannot tell", which is the ALL branch.
    [ -n "$out" ] || out=ALL
    printf '%s\n' "$out"
}

# naming FILE...: the FILEs that name a lib, by the names on stdin, one per line, matched as text. A
# comment line is no dependency (#2651), except shellcheck's source= line, which is one. Not only the
# lines that source: tmux-review loads most of its libs by a variable (need). A line of
# statusbar.conf that starts with a format, #{ or #(, is no comment.
naming() {
    awk 'FILENAME == "-" { if ($0 != "") N[$0]; next }
         /^[ \t]*#[^{(]/ && !/shellcheck source=/ { next }
         !(FILENAME in hit) { for (n in N) if (index($0, n)) { hit[FILENAME]; print FILENAME; break } }' - "$@"
}

# lib_users LIB: LIB and every lib that names it, directly or through another
# lib: review-revdiff.sh sources review-store.sh, workdir.sh sources tui.sh,
# which sources vnum.sh (#748). naming matches the names, as in pick. The set only
# grows and scripts/lib is finite, so it reaches a fixed point even on a cycle.
lib_users() {
    local set="$1" prev="" libs=(scripts/lib/*)
    while [ "$set" != "$prev" ]; do
        prev=$set
        set=$({ printf '%s\n' "$set"
                naming "${libs[@]}" <<< "${set//scripts\/lib\//}"; } | sort -u)
    done
    printf '%s\n' "$set"
}

# pick FILE: the ordinals of the blocks FILE could break, one per line, or ALL.
pick() {
    local s l users=(cockpit.tmux install.sh)
    for s in scripts/*; do [ ! -f "$s" ] || users+=("$s"); done
    case "$1" in
    tests/run.sh) runsh_blocks ;;
    # Not run by the suite, but a block may read one by path: the docs-options
    # block greps docs/board.md (#672). Only the blocks that name it.
    tests/only.sh|tests/par.sh|tests/green.sh|tests/changed.sh|Makefile|README.md|LICENSE|.*|docs/*)
        blocks_for "$1" ;;
    # Reaches every file that names it: the scripts, and the two entry points
    # that source libs too -- cockpit.tmux runs statusbar.conf, tui.sh and fmt.sh,
    # install.sh runs vnum.sh and tui.sh (#734). The same for each lib that
    # sources it, at any depth (#748).
    scripts/lib/*)
        while read -r l; do
            while read -r s; do blocks_for "$s"; done < <(naming "${users[@]}" <<< "${l##*/}")
            blocks_for "$l"
        done < <(lib_users "$1") ;;
    examples/*)  blocks_for examples ;;
    cockpit.tmux|install.sh|scripts/*)
        blocks_for "$1" ;;
    *)  echo ALL ;;                               # anything unrecognised
    esac
}

# --each FILE...: one line per file, "FILE<TAB>ordinals", without the syntax
# block every selection carries. The table is built once for all of them.
if [ "${1:-}" = --each ]; then
    shift
    for f in "$@"; do
        b=$(pick "$f")
        case "$b" in *ALL*) b=ALL ;; esac
        # shellcheck disable=SC2086  # deliberate word splitting: a list of ordinals
        printf '%s\t%s\n' "$f" "$(printf '%s\n' $b | sort -un | paste -sd,)"
    done
    exit 0
fi

# No arguments: ask the green stamp. Its paths hold no spaces (the repo has none).
# shellcheck disable=SC2046  # deliberate word splitting: one path per line
[ $# -gt 0 ] || set -- $(bash "$DIR/tests/green.sh" changed)
want=1                                            # the syntax block, always
for f in "$@"; do
    b=$(pick "$f")
    case "$b" in *ALL*) echo ALL; exit 0 ;; esac
    want="$want $b"
done
# shellcheck disable=SC2086  # deliberate word splitting: a list of ordinals
printf '%s\n' $want | sort -un | paste -sd,
