#!/usr/bin/env bash
# tmux-review's review loop: revdiff reads and comments; this launches it,
# ingests what it wrote, and asks what next. Sourced by tmux-review. Bash 4+.
# Exit codes, the contract with review_pane and --request: 20 deliver,
# 21 approved, 124 no review opened (the reason in <session dir>/revdiff.err),
# 125 refused by git.sh (#330), 126 revdiff failed (stderr in
# <session dir>/revdiff.err), 127 no revdiff, anything else leave.

# The line as the tree (+, context) or the base rev (-) has it, control
# characters out, 1000 bytes at most.
read_line() {                 # <dir> <path> <line> <sign> [base-rev]
    local line
    case "$3" in ''|*[!0-9]*) return 0 ;; esac   # anything else is a sed script
    if [ "$4" = "-" ]; then
        # A failed git show is said in the quote, never an empty line that reads as a blank
        # one (#2572).
        line=$(git -C "$1" show "${5:-HEAD}:$2" 2>/dev/null | sed -n "${3}p"
               exit "${PIPESTATUS[0]}") || line='[cockpit: git could not read this line]'
    else
        line=$(sed -n "${3}p" -- "$1/$2" 2>/dev/null)
    fi
    line=${line//[$'\001'-$'\037'$'\177']/}
    printf '%s\n' "${line:0:1000}"
}

# rev-parse -q --verify HEAD: 0 a commit, 1 none yet (an unborn branch), 2 any other failure, a
# HEAD it cannot read (#2572).
head_state() {                # <dir>
    local rc=0
    git -C "$1" --no-optional-locks rev-parse -q --verify HEAD >/dev/null 2>&1 || rc=$?
    [ "$rc" -le 1 ] || return 2
    return "$rc"
}

# The scratch beside a store, by name: the dir may also hold a queued delivery.
drop_scratch() {
    [ -n "${1:-}" ] || return 0
    rm -f -- "$1.rdin" "$1.rdout"
}

# The comments in the history file that revdiff writes when a signal ends it, which it never does
# with its -o file (#3367): the part between two headings, in the form of that file. Its end is
# sure, as revdiff indents a line of a comment that starts with "## ". 1 with any other form.
history_comments() {          # <file>
    LC_ALL=C awk '
        !on { if ($0 == "## Annotations") on = NR; next }
        NR == on + 1 { if ($0 != "") { bad = 1; exit } next }
        $0 == "## Diff" { if (l[n] != "" || l[n-1] != "---" || l[n-2] != "") bad = 1; n -= 3; exit }
        { l[++n] = $0 }
        END { if (bad || n < 2 || l[1] !~ /^## /) exit 1
              for (i = 1; i <= n; i++) print l[i] }' "$1"
}

# A history file that is there when a review opens is from one that ended before its comments
# could be taken in. It is not read: it goes under a name that nothing deletes, and is named.
name_history() {              # <store>
    local f
    while IFS= read -r -d '' f; do
        keep_answer "$f" "$1"
    done < <(find "${1%/*}/history" -type f -name '*.md' -print0 2>/dev/null)
    find "${1%/*}/history" -depth -type d -empty -delete 2>/dev/null
    return 0
}

drop_store() {
    [ -n "${1:-}" ] || return 0
    drop_scratch "$1"
    rm -f -- "$1" "$1.base"
}

# cockpit's colours for revdiff, in COLOURS as NAME=value: the light set or the dark one, as
# tmux draws the client (@cockpit_light). They go in as revdiff's environment, which its own config file
# and theme win over, and one that is set there already stays. The diff's own colours are revdiff's: its
# default ones on a dark terminal, and on a light one those of its light theme, catppuccin-latte, as
# revdiff 1.13.0 prints them with --dump-theme.
revdiff_colours() {
    local light='#{E:@cockpit_light}'
    local pair name fmt="#{?$light,1,0} " got
    local -a names=() values
    COLOURS=()
    for pair in ACCENT:accent BORDER:faint NORMAL:fg MUTED:dim SELECTED_FG:bg SELECTED_BG:accent \
                CURSOR_FG:accent STATUS_FG:fg STATUS_BG:surface; do
        name=REVDIFF_COLOR_${pair%%:*}
        [ -z "${!name:-}" ] || continue
        names+=("$name")
        fmt+="#{?$light,#{@thm_${pair#*:}_light},#{@thm_${pair#*:}}} "
    done
    got=$(tmux display-message -p ${REVIEW_CLIENT:+-c "$REVIEW_CLIENT"} "$fmt") || return 0
    read -ra values <<< "$got"
    if [ "${values[0]:-}" = 1 ]; then
        for pair in CHROMA_STYLE:catppuccin-latte COLOR_ADD_FG:#40a02b COLOR_ADD_BG:#d4edda \
                    COLOR_REMOVE_FG:#d20f39 COLOR_REMOVE_BG:#f5d5d9 COLOR_MODIFY_FG:#fe640b \
                    COLOR_MODIFY_BG:#fde5d0 COLOR_ANNOTATION:#df8e1d COLOR_SEARCH_FG:#4c4f69 \
                    COLOR_SEARCH_BG:#ffeeba; do
            name=REVDIFF_${pair%%:*}
            [ -n "${!name:-}" ] || COLOURS+=("$name=${pair#*:}")
        done
    fi
    values=(${values[@]+"${values[@]:1}"})
    [ "${#values[@]}" -eq "${#names[@]}" ] || return 0
    local i
    for i in "${!names[@]}"; do
        [[ ${values[i]} =~ ^#[0-9A-Fa-f]{6}$ ]] && COLOURS+=("${names[i]}=${values[i]}")
    done
    return 0
}

# Which of the store's comments revdiff could not show, as it loads one only on a line that is in
# the diff (#3363): HID_AT has the place of each and HID_N their number. It names each on stderr.
# A line there that is none of those (another version's words), or a store that revdiff did not
# get, leaves open which they are: HID_ALL is then 1, and a comment that did not come back is kept.
hidden_comments() {           # <store> <revdiff's stderr> <1 when revdiff got the store>
    local i q line
    declare -A STORE=() said=(); STORE_N=0
    HID_AT=(); HID_N=0; HID_ALL=
    [ "$3" = 1 ] || HID_ALL=1
    parse_store "$1"
    while IFS= read -r line || [ -n "$line" ]; do
        [ -z "$line" ] || said["$line"]=1
    done 2>/dev/null < "$2"
    local -A known=()
    for ((i = 0; i < STORE_N; i++)); do
        q=${STORE[$i.path]//\\/\\\\}; q=${q//\"/\\\"}
        for line in "warning: --annotations: file \"$q\" not in diff, dropping annotation" \
            "warning: --annotations: ${STORE[$i.path]}:${STORE[$i.line]:-} (${STORE[$i.side]}) not in diff, dropping"; do
            [ -n "${said[$line]+x}" ] || continue
            known["$line"]=1
            HID_AT["${STORE[$i.path]}:${STORE[$i.line]:-}:${STORE[$i.side]}"]=1; HID_N=$((HID_N+1))
            break
        done
    done
    [ "${#known[@]}" -eq "${#said[@]}" ] || HID_ALL=1
    [ -z "$HID_ALL" ] || HID_N=$STORE_N
}

# revdiff's output into the store, with the comments hidden_comments says it could not show; HID_N
# is then how many of those there are. revdiff's records carry no fragment: each keeps the quote
# the store had for that anchor, else the line as it is now. A file that does not parse, or a store
# that cannot be written, changes nothing, and the output stays under a name of its own.
ingest_revdiff() {            # <dir> <store> <revdiff-output> <base-rev>
    local dir=$1 store=$2 out=$3 rev=$4 i j k f frag
    declare -A STORE=() OLDF=() OLD=() BACK=(); STORE_N=0
    parse_store "$store"
    local oldn=$STORE_N
    for ((i = 0; i < STORE_N; i++)); do
        for f in path line end side frag body; do
            [ -z "${STORE[$i.$f]+x}" ] || OLD[$i.$f]=${STORE[$i.$f]}
        done
        [ -n "${STORE[$i.frag]+x}" ] || continue
        OLDF["${STORE[$i.path]}:${STORE[$i.line]:-}:${STORE[$i.side]}"]=${STORE[$i.frag]}
    done
    STORE=(); STORE_N=0
    parse_store_revdiff "$out"
    if [ -n "$STORE_BAK" ]; then
        keep_answer "$STORE_BAK" "$store"
        return 1
    fi
    for ((i = 0; i < STORE_N; i++)); do
        k="${STORE[$i.path]}:${STORE[$i.line]:-}:${STORE[$i.side]}"
        BACK["$k"]=1
        [ "${STORE[$i.side]}" != file-level ] || continue
        if [ -n "${OLDF[$k]+x}" ]; then frag=${OLDF[$k]}
        else frag=$(read_line "$dir" "${STORE[$i.path]}" "${STORE[$i.line]}" \
                              "${STORE[$i.side]}" "$rev")
        fi
        STORE[$i.frag]=$frag
    done
    HID_N=0
    for ((j = 0; j < oldn; j++)); do
        k="${OLD[$j.path]}:${OLD[$j.line]:-}:${OLD[$j.side]}"
        [ -z "${BACK[$k]+x}" ] && [ -n "$HID_ALL${HID_AT[$k]+x}" ] || continue
        for f in path line end side frag body; do
            [ -z "${OLD[$j.$f]+x}" ] || STORE[$STORE_N.$f]=${OLD[$j.$f]}
        done
        STORE_N=$((STORE_N+1)); HID_N=$((HID_N+1))
    done
    if [ -L "$store" ]; then
        keep_answer "$out" "$store"; return 1
    fi
    format_store "$store" || {
        keep_answer "$out" "$store"; return 1; }
}

# revdiff's output that did not get into the store, which may be the only copy of what was typed:
# out of the scratch's name, which the next revdiff takes, and named to the client.
keep_answer() {               # <file> <store>
    local i=1 to
    [ -s "$1" ] || return 0
    while to="$2.unsaved.$i"; [ -e "$to" ] || [ -L "$to" ]; do i=$((i+1)); done
    mv -- "$1" "$to" 2>/dev/null || to=$1
    UNSAVED=$to
    home_path "$to"
    say_to -e "$REVIEW_CLIENT" "cockpit: your comments are kept in another file: $REPLY"
}

# The store as revdiff's --annotations wants it: the same records, no quote
# lines (revdiff would keep them as comment text and hand them back).
write_preload() {             # <store> <preload-file>
    local i
    declare -A STORE=(); STORE_N=0
    parse_store "$1"
    for ((i = 0; i < STORE_N; i++)); do unset "STORE[$i.frag]"; done
    rm -f -- "$2"
    (umask 077; set -C; : > "$2") 2>/dev/null || return 1
    format_store "$2"
}

some_comments() { if [ "$1" = 1 ]; then printf '1 comment'; else printf '%s comments' "$1"; fi; }

# The key of the row the human chose, from cockpit-tui's choose (#3238). With no answer, as when
# the terminal is gone, it is the first row's, which changes nothing, and the client is told.
ask_key() {                   # <title> <kind> <fact> <question> <lost> <word for esc> <key> <answer> <note>...
    local k rc=0
    k=$("$COCKPIT_TUI_BIN" choose "$@") || rc=$?
    if [ "$rc" -ne 0 ]; then
        k=$7
        say_to -e "$REVIEW_CLIENT" "cockpit: the review is kept, but the next question didn't open. Review again to go on"
    fi
    printf '%s' "$k"
}

review_loop() {
    local dir=$1 store=$2
    [ -n "$dir" ] && [ -n "$store" ] || { usage; exit 2; }
    command -v revdiff >/dev/null 2>&1 || {
        # display-message too: under display-popup -E, stderr of a command that
        # exits at once reaches nobody.
        # With no client say_to would print on stderr too, beside the line below: once is enough.
        [ -z "$REVIEW_CLIENT" ] ||
            say_to -e "$REVIEW_CLIENT" "cockpit: a review needs revdiff. Install it: github.com/umputun/revdiff"
        printf 'revdiff not found: install it, see #233\n' >&2
        exit 127
    }
    # shellcheck source=lib/review-store.sh
    . "$LIBDIR/review-store.sh" || exit 3      # 3: could not load, never a verdict (#959)

    # 125: refused, so --request can tell it from "reviewed, no comments" (0). The comments kept stay.
    # A filter read past its bound, or none run for want of timeout, is no review opened (124),
    # said as that (#2572). Each review, r and b too, reads the drivers again (#2887).
    # what git said goes to revdiff.err, for --request
    git_failed() { home_word "$dir"; say_to -e "$REVIEW_CLIENT" "cockpit: no review, git failed in $REPLY. Run git status there to see why"; }
    check_drivers() {
        local frc=0
        git_refused "$dir" || frc=$?
        if [ "$frc" -eq 0 ]; then
            [ -z "$REVIEW_CLIENT" ] || say_to -e "$REVIEW_CLIENT" "cockpit: no review here: $GIT_REFUSAL"   # stderr has it below
            printf 'cockpit: no review here: %s\n' "$GIT_REFUSAL" >&2
            printf 'cockpit: no review here: %s\n' "$GIT_REFUSAL" > "${store%/*}/revdiff.err"   # --request prints it
            [ -s "$store" ] || drop_store "$store"
            exit 125
        fi
        if git_why "$frc" config; then
            printf "%s, reading the repo's config in %s\\n" "$REPLY" "$dir" > "${store%/*}/revdiff.err"
            git_failed
            [ -s "$store" ] || drop_store "$store"
            exit 124
        fi
    }
    # The round of a review that was just cut off takes its comments in (below): a wait of 12 s at
    # most, longer than that takes, and a mark still there then is one whose script was killed.
    local i
    [ ! -e "$store.cut" ] || echo "Waiting for the review that was cut off to save its comments, 12 s at most."
    for ((i = 0; i < 120; i++)); do [ -e "$store.cut" ] || break; sleep 0.1; done
    rm -f -- "$store.cut"
    check_drivers

    # The base chosen with b, kept beside the store so a resumed review keeps it.
    local base_line label mode nxt rev
    COCKPIT_REVIEW_BASE=$(cat -- "$store.base" 2>/dev/null); export COCKPIT_REVIEW_BASE
    # head_state's 1, no HEAD yet, is uncommitted. Its 2, or a review_base or next_base that
    # fails, is a base it cannot tell: no review opened, said as a diff it cannot read is below
    # (#2572).
    set_base_line() {
        local hrc=0
        head_state "$dir" || hrc=$?
        if [ "$hrc" -eq 1 ]; then
            label=uncommitted; mode=uncommitted; rev=HEAD; nxt=""
            return 0
        fi
        if [ "$hrc" -eq 0 ] && base_line=$(review_base "$dir" "${COCKPIT_REVIEW_BASE:-auto}"); then
            label=$(cut -f2 <<<"$base_line"); mode=$(cut -f3 <<<"$base_line")
            rev=${base_line%%$'\t'*}
            # With one base holding, next_base wraps back to this mode.
            if nxt=$(next_base "$dir" "$mode"); then
                [ "$nxt" = "$mode" ] && nxt=""
                return 0
            fi
        fi
        git_failed
        printf 'could not read the review base in %s\n' "$dir" > "${store%/*}/revdiff.err"
        exit 124
    }
    set_base_line

    # Status, not output: a tree_diff that fails prints nothing too, and is no clean tree
    # (#944). Its store stays: the kept comments are not the failure's to drop. 124 with
    # the reason in revdiff.err is the loop's "no review opened", which --request reports
    # as a failure: the agent must not read it as a review with no comments.
    local tdo
    if ! tdo=$(tree_diff "$dir" --numstat); then
        git_failed
        printf 'could not read the diff in %s\n' "$dir" > "${store%/*}/revdiff.err"
        exit 124
    fi
    if [ -z "$tdo" ] && [ ! -s "$store" ]; then
        say_to "$REVIEW_CLIENT" "cockpit: no uncommitted changes in $dir"
        name_history "$store"
        drop_store "$store"
        exit 0
    fi
    if [ -s "$store" ]; then
        say_to "$REVIEW_CLIENT" "cockpit: $(some_comments "$(grep -c '^## ' -- "$store")") from your last review, not sent yet"
    fi

    # The diff again, before another look at it. One that cannot be read is no diff without changes.
    read_again() {
        UNSAVED=""
        if ! tdo=$(tree_diff "$dir" --numstat); then
            tdo=unread
            if [ "$mode" = uncommitted ]; then git_failed
            else say_to -e "$REVIEW_CLIENT" "cockpit: can't compare with $label. Is it still there? Pick another one with b"; fi
        elif [ -z "$tdo" ]; then
            say_to "$REVIEW_CLIENT" "cockpit: nothing to review against $label"
        fi
    }

    local rc n some key choice to msg note got hrc errf="${store%/*}/revdiff.err"
    local HID_N HID_ALL UNSAVED="" cut="" rd h hist="${store%/*}/history/$$"
    local -A HID_AT
    name_history "$store"
    local -a args rdx COLOURS
    # revdiff starts git by name: scripts/revdiff-git/git goes first on its PATH and runs each
    # through git.sh's git(), on the git found here, before PATH changes (#2887). A git() that
    # refuses fails with its reason on stderr, which revdiff shows as an error.
    local realgit rgit="${SELF%/*}/revdiff-git/git"
    realgit=$(type -P git)
    # Without its git first on PATH, revdiff would take the plain git: refuse instead.
    if [ ! -x "$rgit" ] || [ -z "$realgit" ]; then
        msg="no review: revdiff's guarded git ($rgit) is not executable, or no git is on PATH"
        plugin_word /install.sh
        say_to -e "$REVIEW_CLIENT" "cockpit: no review, git isn't found. To see why: $REPLY --check"
        printf 'cockpit: %s\n' "$msg" > "$errf"
        [ -s "$store" ] || drop_store "$store"
        exit 124                  # no review opened, the reason in revdiff.err
    fi
    on_cut() { trap '' HUP TERM; cut=1; : > "$store.cut"; }
    is_cut() { [ -n "$cut" ] || [ ! -t 0 ]; }
    revdiff_colours
    while :; do
        "$COCKPIT_TUI_BIN" border Review "${REVIEW_FACT:-$(folder_title "$dir")}" || :   # revdiff can't
        note="" HID_N=0
        if [ -z "$tdo" ] && [ -s "$store" ]; then
            note="There are no changes now."      # nothing for revdiff to show the comments on (#3363)
        else
            # Big files stay out of revdiff's git: revdiff_files in review-diff.sh.
            # Its 2 starts no revdiff: 124, never 0, which --request reads as a
            # review. The reason goes where --request prints it, the scratch as l's.
            # A ref base hands revdiff the branch's commits too: their big files (#708).
            local why="" rrev="" rfc=0
            [ "$mode" = uncommitted ] || rrev=$rev
            revdiff_files "$dir" "$rrev" || rfc=$?
            case $rfc in
                1) why="new files are hidden: a large file's name starts or ends with a space. Rename it" ;;
                2|3) case $rfc in
                       2) why="no review: a large file's name starts or ends with a space. Rename it" ;;
                       3) why="no review: git could not list the big files" ;;   # #2572
                   esac
                   if [ "$rfc" = 3 ]; then git_failed; else say_to -e "$REVIEW_CLIENT" "cockpit: $why"; fi
                   printf 'cockpit: %s\n' "$why" > "$errf"
                   if [ -s "$store" ]; then drop_scratch "$store"; else drop_store "$store"; fi
                   exit 124 ;;
            esac
            [ -z "$why" ] || say_to -e "$REVIEW_CLIENT" "cockpit: $why"
            # The default view is the uncommitted one; any other base is a ref.
            args=(${rdx[@]+"${rdx[@]}"} --exit-code-on-annotations -o "$store.rdout"
                  --history-dir "$hist")
            got=0
            write_preload "$store" "$store.rdin" && { got=1; args+=(--annotations "$store.rdin"); }
            [ "$mode" = uncommitted ] || args+=("$rev")
            rm -f -- "$store.rdout"
            # When the popup goes, a signal ends revdiff and this script. revdiff then writes its
            # comments to its history only, so this script stays until it has, 10 s at most, and
            # takes them in as an answer (#3367). A file that comes later is named at the next open.
            # In the background, as a trap waits for a command in the foreground. exec: $rd is
            # revdiff and no shell that dies before it. The kernel can send HUP twice: the first
            # one is enough for each, and a second one would end revdiff while it writes, since it
            # then has back the action it was started with, and the commands that take the file in.
            trap on_cut HUP TERM
            # Ctrl-C in a command of an editor opened from revdiff reaches this script too, and is not
            # for it. It is ignored here and not in that editor, and has no trap, as one can end wait early.
            trap '' INT
            (trap - INT; trap '' HUP; cd "$dir" && PATH="${SELF%/*}/revdiff-git:$PATH" COCKPIT_GIT=$realgit \
                exec env ${COLOURS[@]+"${COLOURS[@]}"} revdiff "${args[@]}" 2>"$errf") <&0 & rd=$!
            wait "$rd"; rc=$?
            for ((i = 0; i < 100; i++)); do
                [ -n "$cut" ] && kill -0 "$rd" 2>/dev/null || break
                sleep 0.1
            done
            if [ -n "$cut" ]; then
                ! kill -0 "$rd" 2>/dev/null || { rm -f -- "$store.cut"; exit 0; }
                # A signal as revdiff ends can lose its status in bash, so only its files count now.
                rc=0; [ ! -s "$store.rdout" ] || rc=10
            fi
            # Until its comments are in the store a signal must not end a command that takes them in.
            # is_cut then sees a terminal that went meanwhile.
            trap '' HUP TERM
            if [ "$rc" -eq 0 ] && h=$(find "$hist" -type f -name '*.md' 2>/dev/null) && [ -n "$h" ]; then
                history_comments "$h" > "$store.rdout" && rc=10
            fi
            hidden_comments "$store" "$errf" "$got"
            case "$rc" in
                10) if [ -f "$store.rdout" ] && [ ! -L "$store.rdout" ]; then
                        # Its history goes when its comments are in the store, or in a file that
                        # the client was told of: after a cut there is no client to tell.
                        { ingest_revdiff "$dir" "$store" "$store.rdout" "$rev" || ! is_cut; } &&
                            rm -rf -- "$hist" && rmdir -- "${hist%/*}" 2>/dev/null
                    fi ;;
                # revdiff exits 0 and writes no -o both when every kept comment it
                # loaded was deleted and on Q, so ask which: y deletes, n keeps
                # them. Untouched ones come back with 10. None shown: nothing to ask.
                0)  ! is_cut || break
                    trap on_cut HUP TERM
                    n=0; [ -s "$store" ] && n=$(($(grep -c '^## ' -- "$store") - HID_N))
                    if [ "$n" -gt 0 ]; then
                        some=$(some_comments "$n")
                        choice=$(ask_key "No comments came back" name "" \
                            "You deleted them, or left with Q. Keep the $some you had?" "" keep \
                            n Keep "as before" y Delete "$some")
                        [ "$choice" != y ] || ingest_revdiff "$dir" "$store" /dev/null "$rev" ||
                            note="Could not delete the $some, so nothing was deleted."
                        [ -s "$store" ] || rm -f -- "$store"
                    fi ;;
                *)  # Kept, for --request to print once the popup is gone.
                    [ -z "$REVIEW_CLIENT" ] || {   # stderr has it below
                        err_line "$(head -n 1 -- "$errf" 2>/dev/null)"
                        why="the review closed with an error: ${REPLY:-revdiff exited $rc}"
                        [ ! -s "$store" ] || why="$why. Your comments are kept"
                        say_to -e "$REVIEW_CLIENT" "cockpit: $why"
                    }
                    printf 'revdiff exited %s\n' "$rc" >&2; cat -- "$errf" >&2 2>/dev/null
                    keep_answer "$store.rdout" "$store"
                    rm -f -- "$store.cut"; drop_scratch "$store"; exit 126 ;;
            esac
            rm -f -- "$errf"
            rm -f -- "$store.rdout" "$store.rdin"
            ! is_cut || break
            trap - HUP TERM INT
        fi
        if [ -n "$note" ]; then :
        elif [ "$HID_N" -gt 0 ] && [ -n "$HID_ALL" ]; then
            note="$(some_comments "$HID_N") did not come back from revdiff. Nothing was deleted."
        elif [ "$HID_N" = 1 ]; then
            note="1 of them wasn't shown: its place has no changes now."
        elif [ "$HID_N" -gt 0 ]; then
            note="$HID_N of them weren't shown: their places have no changes now."
        fi
        [ -z "$UNSAVED" ] || note="Some of what you wrote isn't in the list. It is in ${UNSAVED##*/}, in the review's folder."

        while :; do
            n=0; [ -s "$store" ] && n=$(grep -c '^## ' -- "$store")
            # the agent's pane by its label (#1407), never its id
            to="the agent"; [ -n "${REVIEW_PANE_ID:-}" ] && to=$(label_ask "$REVIEW_PANE_ID")
            some=$(some_comments "$n")
            args=(l Leave)
            if [ "$n" -gt 0 ]; then
                msg="$some, not sent yet. What now?"
                args+=("kept for next time" d Deliver "to $to")
            else
                msg="You left no comments. What now?"
                [ -z "$UNSAVED" ] || msg="Your comments could not be read or saved. What now?"
                args+=("nothing changes")
            fi
            args+=(r "Look again" "looks for changes again")
            case $nxt in
                since-review) args+=(b "Other base" "since the last review") ;;
                branch)       args+=(b "Other base" "the whole branch") ;;
                uncommitted)  args+=(b "Other base" "not committed yet") ;;
            esac
            if [ "$n" -gt 0 ]; then args+=(x "Discard…" "$some")
            elif [ -z "$UNSAVED" ]; then args+=(a Approve "marks it as reviewed"); fi
            key=$(ask_key "After the review" place "$label" "$msg${note:+$'\n'$note}" "" close "${args[@]}")
            case "$key" in
                d) [ "$n" -gt 0 ] || continue
                   drop_scratch "$store"; exit 20 ;;
                a) [ "$n" -eq 0 ] && [ -z "$UNSAVED" ] || continue
                   # Only 1 is no HEAD; a 2 is no answer, said as a failed approve (#2572).
                   hrc=0
                   head_state "$dir" || hrc=$?
                   if [ "$hrc" -eq 1 ]; then
                       say_to "$REVIEW_CLIENT" \
                           "cockpit: nothing to approve before the first commit"
                       continue
                   fi
                   if [ "$hrc" -eq 0 ] && approve "$dir"; then drop_store "$store"; exit 21; fi
                   say_to -e "$REVIEW_CLIENT" \
                       "cockpit: not approved, git couldn't save it. Run git status, then approve again"
                   continue ;;
                r) check_drivers; read_again; break ;;
                b) [ -n "$nxt" ] || continue
                   printf '%s\n' "$nxt" > "$store.base"
                   COCKPIT_REVIEW_BASE=$nxt; export COCKPIT_REVIEW_BASE
                   check_drivers
                   set_base_line
                   read_again
                   break ;;
                x) [ "$n" -gt 0 ] || continue
                   choice=$(ask_key "Discard the comments" name "" "Discard $some?" "This can't be undone." back \
                       n "No, go back" "" y Discard "$some")
                   [ "$choice" = y ] || continue
                   drop_store "$store"; exit 0 ;;
                *) drop_scratch "$store"; exit 0 ;;   # leave: the store stays; prefix r resumes it
            esac
        done
    done
    # The review was cut off: no client to ask, so as leave.
    rm -f -- "$errf"; drop_scratch "$store"; rm -f -- "$store.cut"
    exit 0
}
