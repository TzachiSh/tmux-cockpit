#!/usr/bin/env bash
# Run tests/run.sh's blocks across J parallel shards.  make test-par [J=12]
#
#   tests/par.sh            every block, J shards at a time
#   tests/par.sh --each     the audit: every GROUP alone, one run apiece
#
# Reuses tests/only.sh's extraction -- prelude, every top-level function, the
# chosen blocks -- but selects blocks by ORDINAL instead of by title pattern,
# so a title carrying regex metacharacters cannot pick up the wrong block.
#
# Isolation comes free: the prelude already derives every socket, state dir
# and temp registry from $$ (SUITE_SOCK=cockpit-suite-$$, cockpit-rv-$$,
# STATE=$(mktemp -d), TMPS=$(mktemp)), so N processes each running the
# prelude are already N private tmux servers and N private state trees.
#
# Scheduling is xargs -P: one script per group, a worker pulls the next when
# it finishes.  No cost table to keep in sync and no static split to unbalance.
set -u

EACH=""
case "${1:-}" in
    "")     ;;
    --each) EACH=1 ;;
    *)      echo "usage: tests/par.sh [--each]" >&2; exit 2 ;;
esac
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
J="${J:-$(nproc 2>/dev/null || echo 4)}"
WORK=$(mktemp -d) || exit 1
# Absolute: awk takes an operand shaped name=value as an assignment, not a file. Under a
# relative TMPDIR such as "a=b c", "$WORK/run.snap" was one, the grouping awk read no block and
# the run ended "no block found" (#1159). A path that starts with / is never one.
case $WORK in /*) ;; *) WORK=$PWD/$WORK ;; esac
# The shards themselves must sit directly under tests/, not in $WORK: the
# prelude computes DIR from its own BASH_SOURCE, so a shard anywhere else
# points $DIR at a temp dir and every assertion that reads the repo's config
# or scripts fails. tests/only.sh mktemps into tests/ for the same reason.
# Flat, not a subdirectory: dirname/.. has to land on the repo root exactly.
SH="$DIR/tests/.par.$$"
# HUP, INT and TERM are trapped by par.sh itself, and its exit trap ignores all three as its
# first step, as tests/run.sh's do (#1107). With no trap of its own on them, bash ends through
# its own handler, which runs the EXIT trap and kills the shell at once when a second such
# signal arrives while the first is handled. `timeout` sends its signal to the run and then to
# the run's process group, and a run that took the first before the second left its work
# folder and its shard files behind (#1127). par_sig ignores the three before it exits, for
# the step between its `exit` and the exit trap's first line, where no line runs.
# The cost: bash runs a trap once the command in the foreground is done, and here that is the
# xargs of every shard. A signal sent to par.sh's pid alone waits for every shard still to
# run, then exits 128 + its number with no totals. One sent to the group, as a Ctrl-C or a
# plain `timeout` sends it, ends xargs and its shards too, and the run at once.
par_clean() { trap '' HUP INT TERM; rm -rf -- "$WORK"; rm -f -- "$SH".*; }
par_sig() { trap '' HUP INT TERM; exit $((128 + $1)); }
trap par_clean EXIT
trap 'par_sig 1' HUP; trap 'par_sig 2' INT; trap 'par_sig 15' TERM
# Armed before any step after the mktemp that can end the run: with the trap below this mkdir,
# a mkdir that failed ended the run and left the work folder behind (#1175).
mkdir -p "$WORK/list" "$WORK/out" || exit 1

# Snapshot first: a concurrent editor saving tests/run.sh mid-run would
# otherwise hand half a file to a shard still being generated, which reads as
# a syntax error in code nobody touched.
cp "$DIR/tests/run.sh" "$WORK/run.snap" || exit 1

# Groups.  A block is its own group unless the line above its `echo "== "` is
# `# group: NAME`; blocks sharing a NAME run in one shard, in source order,
# because they read variables the first of them set.
# An awk that fails here writes nothing, and nothing read as "nothing to do": with a broken
# awk par.sh said "nothing selected" and ended 0 (#1017). Each awk below is asked how it
# ended, and a plan with no block in it is an error unless PAR_BLOCKS chose none.
awk_died() { echo "par.sh: awk failed $1 (status $2): no run" >&2; exit 2; }
awk '
    /^# group: / { g = $3; next }
    /^echo "== / { n++
                   if (g == "") g = "solo" n
                   if (!(g in first)) first[g] = n
                   printf "%04d\t%d\t%s\n", first[g], n, g
                   g = "" }
' "$WORK/run.snap" > "$WORK/groups.tsv" || awk_died "grouping the blocks" $?
[ -s "$WORK/groups.tsv" ] || { echo "par.sh: no block found in tests/run.sh: no run" >&2; exit 2; }

# PAR_BLOCKS restricts the run to a comma-separated set of ordinals (see
# tests/changed.sh). Whole GROUPS survive the filter: selecting block 96 without
# block 95 would drop the server and panes it reads, so if any member is wanted
# the group runs entire.
if [ -n "${PAR_BLOCKS:-}" ] && [ "${PAR_BLOCKS}" != ALL ]; then
    awk -F'\t' -v want=",${PAR_BLOCKS}," '
        { if (index(want, "," $2 ",")) keep[$1] = 1; row[NR] = $0 }
        END { for (i = 1; i <= NR; i++) { split(row[i], c, "\t"); if (c[1] in keep) print row[i] } }
    ' "$WORK/groups.tsv" > "$WORK/groups.sel" || awk_died "selecting PAR_BLOCKS" $?
    mv "$WORK/groups.sel" "$WORK/groups.tsv"
fi

# Each shard's titles, for its start line (#805): its blocks' titles joined by " | ", cut
# at 100 bytes (never inside a UTF-8 character) with "..." after, control bytes dropped.
# Titles only: no path or variable a log should not carry. Written once here, read once
# per shard, never per row.
mkdir -p "$WORK/title"
# The folder goes through the environment: awk -v unescapes backslashes, so a TMPDIR holding
# one sent every title to another name and the start lines came out empty (#1015).
PAR_TITLES="$WORK/title" LC_ALL=C awk -F'\t' '
    BEGIN { dir = ENVIRON["PAR_TITLES"] }
    NR == FNR { if (/^echo "== /) { n++; t = $0; sub(/^echo "== /, "", t); sub(/ =="$/, "", t)
                                    gsub(/[\001-\037\177]/, "", t); title[n] = t }
                next }
    # The test before the assignment: mawk makes s[$1] exist as it reads the left side.
    { if ($1 in s) s[$1] = s[$1] " | " title[$2]; else s[$1] = title[$2] }
    END { for (id in s) { t = s[id]
                          if (length(t) > 100) {
                              c = substr(t, 101, 1); t = substr(t, 1, 100)
                              # a cut inside a UTF-8 character drops that character
                              if (c ~ /[\200-\277]/) sub(/[\300-\377][\200-\277]*$/, "", t)
                              t = t "..." }
                          print t > (dir "/" id); close(dir "/" id) } }
' "$WORK/run.snap" "$WORK/groups.tsv" ||
    echo "par.sh: awk failed writing the shard titles (status $?): start lines carry no title" >&2
# Not fatal, unlike the others: a title is what a start line says, never what a shard runs.

while IFS=$'\t' read -r id n g; do
    printf '%s\n' "$n" >> "$WORK/list/$id"
    [ "$g" = serial ] && serial_ids=" $id${serial_ids:-}"
done < "$WORK/groups.tsv"

[ -s "$WORK/groups.tsv" ] || { echo "  nothing selected"; exit 0; }

# The audit. A block reading a variable a neighbour set passes under `make
# test-par`, whose shard carries that neighbour, and goes red alone (#120,
# #125). One run per GROUP: blocks sharing a `# group:` may share fixtures.
if [ -n "$EACH" ]; then
    each_red=""; each_n=0
    for f in "$WORK"/list/*; do
        sel=$(tr '\n' ',' < "$f"); sel=${sel%,}
        each_n=$((each_n + 1))
        PAR_BLOCKS="$sel" "$DIR/tests/par.sh" > "$WORK/each.log" 2>&1 && continue
        each_red="$each_red $sel"
        printf '== red alone: %s ==\n' "$sel"
        sed 's/^/  /' "$WORK/each.log"
    done
    printf '  %d groups run alone, red alone:%s\n' "$each_n" "${each_red:- none}"
    [ -z "$each_red" ] || exit 1
    exit 0
fi

# The plan is the list of shard files as each is written, kept here. Never a listing of the
# folder afterwards: a shard file gone by then would not be a shard, its blocks would not run,
# and the run would end 0 (#1013, #1017).
plan=()
for f in "$WORK"/list/*; do
    id=${f##*/}
    awk -v want=",$(tr '\n' ',' < "$f")" '
        /^echo "== / && !seen_block { seen_block = 1 }
        !seen_block { print; next }
        /^[A-Za-z_][A-Za-z_0-9]*\(\) *\{/ { infn = 1; depth = 0 }
        infn { print; o = $0; c = $0
               depth += gsub(/\{/, "", o) - gsub(/\}/, "", c)
               if (depth <= 0) infn = 0
               next }
        # run.sh prints its own totals and exits; the shard reports to the
        # merger instead, so drop them wherever the last block lands.
        /^flop_left$/ { next }             # the tail below calls it once
        /^feed_left$/ { next }             # and this one
        /^printf .  %d passed/ { next }
        /^\[ "\$fail" -eq 0 \]/ { next }
        /^echo "== / { n++; keep = (index(want, "," n ",") > 0); kept += keep }
        keep { print }
        END { if (!kept) exit 3            # a shard with no block in it: its list was not read
              print "flop_left"
              print "feed_left"
              print "printf %d,%d,%d\\\\n \"$pass\" \"$fail\" \"$skipped\" > \"$PAR_COUNT\""
              print "[ \"$fail\" -eq 0 ] || exit 1" }
    ' "$WORK/run.snap" > "$SH.$id" || {
        rc=$?
        # 3 is the awk's own: the shard's list of blocks came through empty (a failed tr), and
        # a shard of prelude alone would run, count 0,0,0 and pass (#1017).
        [ "$rc" -ne 3 ] || { echo "par.sh: shard $id would hold no block: no run" >&2; exit 2; }
        awk_died "writing shard $id" "$rc"
    }
    plan+=("$SH.$id")
    # A block whose `if`/`fi` straddles the next block's title does not stand
    # alone; name every one of them, not just the first, so one `# group:`
    # pass fixes them all. Not `bash -n | sed`: a pipeline reports sed's
    # status, so every shard would look valid.
    bash -n "$SH.$id" 2>"$WORK/nerr" && continue
    sed "s|^|par.sh: shard $id: |" "$WORK/nerr" >&2
    bad_shards="${bad_shards:-} $id"
done
[ -z "${bad_shards:-}" ] || { echo "par.sh: ungrouped shards:${bad_shards}" >&2; exit 2; }

# A shard's path starts with the checkout's own, and $WORK with TMPDIR: either may hold a
# space, a quote or a $. So the paths go to xargs NUL-separated, one whole path per worker
# (a newline list through -I{} split at quotes and backslashes), and $WORK reaches the worker
# through the environment, never pasted into its script (#1007).
run_shards() {                       # <parallelism> <shard file>...
    local p=$1; shift
    [ $# -gt 0 ] || return 0
    printf '%s\0' "$@" | PAR_WORK="$WORK" xargs -0 -P "$p" -n 1 sh -c '
        id=${1##*.}
        PAR_COUNT="$PAR_WORK/out/$id.n" export PAR_COUNT
        # Live, to the stderr of par.sh, one short line each (#805): a run cancelled mid-way
        # shows a start with no end for the shard that held it up.
        t=""; read -r t 2>/dev/null < "$PAR_WORK/title/$id"
        printf "par.sh: shard %s start: %s\n" "$id" "$t" >&2
        # SIGPIPE ignored, as on the GitHub runners: there a writer whose reader left says so
        # on stderr, and a local run must show the same line (#1137, #1153). An ignored signal
        # stays ignored in every process the shard starts.
        trap "" PIPE
        bash "$1" > "$PAR_WORK/out/$id.log" 2>&1; rc=$?
        [ "$rc" -eq 0 ] || : > "$PAR_WORK/out/$id.fail"
        printf "par.sh: shard %s end rc=%s\n" "$id" "$rc" >&2
        exit 0      # never the last printf: a closed stderr must not read as a failed worker
    ' _
}

# `# group: serial` blocks run against a clock or a large fixture, so they
# measure the box's spare CPU as much as the code. Measured on the ones there
# were: green at J=4, red at J=8 and J=12. They run first, alone, while nothing
# competes; the other blocks then take the machine. No block carries the mark
# today; the shard stays for the next one that needs it.
serial=(); rest=()
for f in "${plan[@]}"; do
    case " $(printf '%s' "${serial_ids:-}" | tr ' ' '\n' | sort -u | tr '\n' ' ') " in
        *" ${f##*.} "*) serial+=("$f") ;;
        *)              rest+=("$f") ;;
    esac
done
# Arrays, one whole path each: joined into a string and split again, a path holding a space
# came apart, no shard ran, and bash was handed the path's first word to run (#1007).
# The status of xargs is kept: a worker's script always ends 0, so anything else is xargs
# itself (it could not start a worker, could not read its list, or a worker was killed), and
# the run was not whole.
xrc=0
[ ${#serial[@]} -eq 0 ] || run_shards 1 "${serial[@]}" || xrc=$?
[ ${#rest[@]} -eq 0 ] || run_shards "$J" "${rest[@]}" || xrc=$?

# Every shard planned must report its count. One that never started has no log, no count and
# no fail mark, so the total simply left it out: a run in which no worker started printed
# "0 passed, 0 failed" and ended 0, a gate that could not fail (#1013).
pass=0; fail=0; skip=0; red=0; planned=${#plan[@]}; reported=0
logs=()
for f in "${plan[@]}"; do
    id=${f##*.}
    [ ! -e "$WORK/out/$id.log" ] || { cat "$WORK/out/$id.log"; logs+=("$WORK/out/$id.log"); }
    if [ -s "$WORK/out/$id.n" ]; then
        IFS=, read -r p q s < "$WORK/out/$id.n"
        pass=$((pass + p)); fail=$((fail + q)); skip=$((skip + s)); reported=$((reported + 1))
        [ -e "$WORK/out/$id.fail" ] && red=1
        continue
    fi
    # A shard can die before it counts -- set -u on a variable a block in
    # another shard sets. That is a grouping bug, so say so, do not just
    # report a total that quietly does not add up.
    red=1
    if [ -e "$WORK/out/$id.log" ]; then echo "par.sh: shard $id died without reporting" >&2
    else echo "par.sh: shard $id left no log" >&2
    fi
done
# A shard prints titles, rows (a red row's want and got with each further line behind
# "     | ", as run.sh's bad writes them) and FATAL lines, nothing else. Any other line is a
# command's noise or an error no row read: one record each on stderr, and the run fails
# (#1153). Matched as the printers write them, colours included. Every log is read, a dead
# shard's too, so what it printed as it died is named.
# A want, a got and a "     | " line count only in a red row's place: st is 1 after a FAIL
# row, 2 in its want, 3 in its got. A want comes only at 1, a got only at 2, a further line
# only at 2 or 3; anywhere else each is named. A stray line leaves st as it was, so a line
# another writer put between a red row's lines is named alone, not the row's own lines.
if [ ${#logs[@]} -gt 0 ]; then
    LC_ALL=C awk '
        FNR == 1 { id = FILENAME; sub(/.*\//, "", id); sub(/\.log$/, "", id); blk = ""; st = 0 }
        /^== .* ==$/ { blk = substr($0, 4, length($0) - 6); gsub(/[\001-\037\177]/, "", blk)
                       st = 0; next }
        /^  \033\[32mPASS\033\[0m / || /^  \033\[33mSKIP\033\[0m / { st = 0; next }
        /^  \033\[31mFATAL\033\[0m / { st = 0; next }
        /^  \033\[31mFAIL\033\[0m / { st = 1; next }
        st == 1 && /^     want \[/ { st = 2; next }
        st == 2 && /^     got  \[/ { st = 3; next }
        st >= 2 && /^     \| / { next }
        { t = $0; gsub(/\033\[[0-9;]*m/, "", t); gsub(/[\001-\037\177]/, "", t)
          if (length(t) > 200) {
              c = substr(t, 201, 1); t = substr(t, 1, 200)
              # a cut inside a UTF-8 character drops that character
              if (c ~ /[\200-\277]/) sub(/[\300-\377][\200-\277]*$/, "", t)
              t = t "..." }
          printf "par.sh: stray line\tshard=%s\tline=%d\tblock=%s\ttext=%s\n", id, FNR, blk, t
          n++ }
        END { if (n) printf "par.sh: %d stray lines: not a title, a row or a FATAL\n", n
              exit (n > 0) }
    ' "${logs[@]}" >&2
    case $? in
        0) ;;
        1) red=1 ;;
        *) red=1; echo "par.sh: awk failed reading the shard logs: no line was checked" >&2 ;;
    esac
fi
[ "$xrc" -eq 0 ] || { red=1; echo "par.sh: xargs ended $xrc: the run was not whole" >&2; }
[ "$reported" -eq "$planned" ] || {
    red=1; echo "par.sh: $reported of $planned shards reported a count" >&2; }
printf '  %d passed, %d failed, %d skipped  (J=%s, %s shards)\n' \
    "$pass" "$fail" "$skip" "$J" "$planned"
[ "$red" -eq 0 ] || exit 1
