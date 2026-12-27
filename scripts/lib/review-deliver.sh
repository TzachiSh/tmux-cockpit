#!/usr/bin/env bash
# tmux-review's hand-back: compose the batch, deliver it into the pane, archive it.
# Sourced by tmux-review, never run. Bash 4+.

# The review file, taken only when mktemp's answer is a new, empty file of the user's (#1322).
# shellcheck source=tmpdir.sh
. "${BASH_SOURCE[0]%/*}/tmpdir.sh" || return 1

# After a delivery: the batch joins delivered.md, and the store and revdiff's
# scratch beside it go. Public as --done for keep_hint's command.
done_store() {                # <store>
    local st=$1 d=${1%/*}
    [ "$d" = "$1" ] && d=.
    # The store goes only once it is in delivered.md: a failed append must not
    # lose the only copy of the review.
    if [ -f "$st" ] && [ ! -L "$st" ] && [ -s "$st" ]; then
        cat -- "$st" >> "$d/delivered.md" || return 1
    fi
    rm -rf -- "$d/history"
    rm -f -- "$st" "$st.rdin" "$st.rdout" "$st.base"
    rmdir -- "$d" 2>/dev/null
    return 0
}

# What approving (a) ends: the session dir's files by name, not `rm -rf`. A review
# queued for a busy pane's next Stop waits in a tmux buffer, not here.
clear_sess() {                # <sess dir>
    local s=$1
    [ -d "$s" ] && [ ! -L "$s" ] || return 0
    rm -rf -- "$s/history"
    rm -f -- "$s/comments.md" "$s/comments.md.rdin" "$s/comments.md.rdout" \
             "$s/comments.md.base" "$s/delivered.md" "$s/rc"
    rmdir -- "$s" 2>/dev/null
    return 0
}

# --- --compose ---------------------------------------------------------------
# The header (scope fence, questions first, dissent licence, trust the fragment,
# a close-out line the next review can key on), then the store verbatim.
compose() {
    local store=${1:-} root=${2:-}
    printf 'Code review of your changes, from the human, batched on purpose.\n\n'
    printf 'Scope: change only what these comments ask for. Do not refactor, rename,\ntidy or commit anything else — a fix that grows the diff defeats the review.\n'
    printf 'Questions first: a comment containing ?? is a question. Answer every question\nin chat before you edit anything, then make the edits in one pass.\n'
    printf 'Disagree out loud: if a comment is wrong or would break something, say so and\ndo not make the change. Silent compliance with a wrong comment is the worse\nfailure.\n'
    printf 'Anchors: comments are path:line with the original line quoted. The numbers are\nfrom the diff as it was when the review was written and drift after your first\nedit — trust the quoted fragment, not the number.\n'
    [ -n "$root" ] && printf 'Paths are relative to %s.\n' "$root"
    printf 'When done, end your reply with one line per comment:\n  <path>:<line> — done | skipped: <reason>\n\n'
    [ -n "$store" ] && [ -f "$store" ] && cat -- "$store"
    return 0
}

# --- --deliver -------------------------------------------------------------
# The review lands typed-but-unsent in the agent's pane: one bracketed paste
# (`paste-buffer -p -r`, LF not CR), never an Enter. A pane that is not an agent
# is refused: a shell would execute the text. A running or prompting agent gets
# it queued (a tmux buffer, @cockpit_review_queued) for the review-gate plugin to hand
# over at its next Stop. Another agent than Claude Code in front, as codex, has no state from a
# hook: what the pane holds is a claude's, stopped behind it or ended. It gets the paste whatever
# that state is, and a review queued for that claude stays queued (#2976).
# Every line goes to <client>, the client whose key ran the review (lib/fmt.sh's say_to,
# #2630), and with an empty <client>, as in a run by hand, to stderr. Every refusal names the
# store: after one, it is the only copy of the review.
keep_hint() {
    local pane=$1 store=$2
    [ -n "$store" ] && [ -s "$store" ] || return 0
    # A visible placeholder, not a missing argument in a command meant for pasting.
    [ -n "$pane" ] || pane='<pane>'
    # $SELF, not "tmux-review": that is on $PATH only after install.sh. The client is '': the
    # command is pasted into a terminal later, where the client the refusal went to may be gone,
    # and where its answer is read on stderr.
    printf "; comments kept at %s — deliver later with: %s --deliver '' %s %s && %s --done %s" \
        "$store" "$(shq "$SELF")" "$pane" "$(shq "$store")" "$(shq "$SELF")" "$(shq "$store")"
}

# Whether the check's answer came whole: each row ends in \037 and a number, the server's pid,
# and the last is the o: line. tmux cuts a row's rest to "", its end with it, and the shell's
# $() drops a cut o: line that ends the answer, so a missing o: line is a cut one too. A cut
# that kept the end but dropped what the row expands leaves a b: row with no name, which no
# buffer has, or an o: line that is neither n (no mark) nor q and the mark's value.
deliver_whole() {             # <answer>
    local l last='' end body
    while IFS= read -r l; do
        end=${l##*$'\037'}
        [ "$end" != "$l" ] || return 1
        case $end in ''|*[!0-9]*) return 1 ;; esac
        body=${l%$'\037'*}
        case $body in b:?*|o:n|o:q?*) ;; *) return 1 ;; esac
        last=$l
    done <<< "$1"
    case $last in o:*) return 0 ;; esac
    return 1
}

# A staged buffer, loaded again if the load fails, up to three loads in all, as the check below
# reads again. load-buffer expands its path as a format (tmux 3.8 cmd-load-buffer.c:108), and its
# 100 ms limit can cut "-" to "" (#2774). That path is the client's working folder (file.c:42-59),
# which no read takes, so the load fails with no buffer set (cmd-load-buffer.c:68-69) and goes
# again.
deliver_stage() {             # <buffer> <text>
    local n=0
    until printf '%s' "$2" | tmux load-buffer -b "$1" -; do
        [ $((n += 1)) -lt 3 ] || return 1
    done
}

deliver() {                   # <client> <pane> <store> [root]
    local client=$1 pane=$2 store=$3 root=$4

    # tmux prefix-matches -t against session names: a non-%N id could resolve
    # onto someone else's pane.
    is_pane "$pane" || {
        say_to "$client" "cockpit: not a pane id, refusing to deliver$(keep_hint '' "$store")"
        return 1; }

    # A board tui_state refuses is said to the client in a line that names the store, as each
    # refusal here is: start_deliver runs this from run-shell inside an if, which reads only its
    # status. 5, as in each mode of tmux-review that reads a pane (#2146).
    tui_state || {
        tui_refusal "$TUI_RC" "$TUI_VER"
        say_to "$client" "cockpit: refusing to deliver: $REPLY$(keep_hint "$pane" "$store")"
        return 5; }

    # A read tmux failed or cut is no "not an agent" (#2945): each has its own words.
    local is_agent unread=''
    is_agent=$(marked_read display-message -p -t "$pane" \
        '#{?#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},1,0}')
    case $? in
        0) ;;
        2) unread='tmux cut each of three answers' ;;
        *) unread='tmux did not answer' ;;
    esac
    [ -z "$unread" ] || {
        say_to "$client" "cockpit: could not read whether $(label_ask "$pane") runs an agent: $unread, refusing to deliver$(
            keep_hint "$pane" "$store")"
        return 1
    }
    [ "$is_agent" = 1 ] || {
        # the pane by its label (#1407); the command to deliver later keeps its id
        say_to "$client" "cockpit: $(label_ask "$pane") is not an agent pane, refusing to deliver$(
            keep_hint "$pane" "$store")"
        return 1
    }

    [ -n "$store" ] && [ -s "$store" ] || {
        say_to "$client" "cockpit: nothing to deliver"
        return 1
    }

    local payload bytes whole
    payload=$("$SELF" --compose "$store" "$root")
    # The Stop hook's copy if the pane is busy at paste time is the whole text, so
    # the 2048-byte pointer below is paste-only (the harness files hook output past
    # 10,000 chars).
    whole=$payload

    bytes=$(printf '%s' "$payload" | wc -c)

    # Over 2048 bytes the review becomes a file the agent reads. A mktemp name: a
    # fixed name in a shared tmpdir (/tmp, with no XDG_RUNTIME_DIR) is a
    # symlink-disclosure vector. own_tmpfile takes it only as a new, empty 0600
    # file of the user's, as printf overwrites it. The X run ends the template,
    # so the ?????? glob below finds the older ones.
    if [ "$bytes" -gt 2048 ]; then
        local runtime file why
        runtime=${XDG_RUNTIME_DIR:-/tmp}
        own_tmpfile file "$runtime/tmux-cockpit-review-${pane#%}-XXXXXX" || {
            why="own_tmpfile: $own_tmpfile_why"
            say_to "$client" "cockpit: could not create the review file ($why), refusing to deliver$(
                keep_hint "$pane" "$store")"
            return 1
        }
        printf '%s' "$payload" > "$file"
        # Nothing else deletes these. Keep this pane's two newest older ones: an
        # earlier pointer may still sit unsent in the prompt. Listed in $file's folder,
        # as own_tmpfile resolved it: through a link in $runtime's path the new
        # file's name would differ from $file, and it would count as an older one.
        local f i; local -a by=()
        for f in "${file%/*}/tmux-cockpit-review-${pane#%}-"??????; do
            [ "$f" != "$file" ] && [ -f "$f" ] && [ ! -L "$f" ] && [ -O "$f" ] || continue
            for ((i = ${#by[@]}; i > 0; i--)); do [ "$f" -nt "${by[i-1]}" ] || break; by[i]=${by[i-1]}; done
            by[i]=$f
        done
        [ "${#by[@]}" -le 2 ] || rm -f -- "${by[@]:2}"
        payload="Read and address every comment in $file — a code review from the human; ?? comments are questions."
    fi

    # Buffers are server-global: a fixed name races between two deliveries. Past
    # 2048 bytes the Stop hook's whole text gets a buffer of its own, $qbuf, as the
    # paste buffer holds the pointer.
    local bufname qbuf='' queued="cockpit-review-${pane#%}"
    bufname="$queued-$$"
    if ! deliver_stage "$bufname" "$payload"; then
        say_to "$client" \
            "cockpit: could not stage the review, refusing to deliver$(keep_hint "$pane" "$store")"
        return 1
    fi
    if [ "$bytes" -gt 2048 ]; then
        qbuf="$bufname-q"
        if ! deliver_stage "$qbuf" "$whole"; then
            tmux delete-buffer -b "$bufname" 2>/dev/null
            say_to "$client" \
                "cockpit: could not stage the review, refusing to deliver$(keep_hint "$pane" "$store")"
            return 1
        fi
    fi
    # The is-agent test above is ~50 ms stale by now; a killed agent left its
    # shell to take the paste. So tmux re-tests it, and @panestate, in the same
    # command-queue item as the paste (if-shell -F). Both arms consume both
    # buffers; one survives only if tmux ran neither arm (the pane vanished, or tmux
    # cut the test each time it was asked) or an arm stopped at a failing command,
    # checked below.

    # Where it landed: the pane's label, read now against the target (#1407). The notice
    # carries no -t, so a format left in it would name the reader's window. The notice goes
    # through say_to's dmsg, so the label is shown as written, quotes and # included (#1096). A read
    # that fails gives "the pane", which still reads as a sentence.
    local where
    where=$(label_ask "$pane")

    # The jump key is read, never spelled (#105): the prefix key bound with the note
    # "cockpit: jump", the binding itself. @cockpit_jump_key is read at load, globally,
    # so a session's value or a change without a reload named a key that was not the
    # jump, and could be stock kill-pane (#1102). No such binding (off, or a key the user
    # bound with no note) drops the clause. Both notices fit the 72 columns an
    # 80-column client draws for a short label (work:2 · api); a long title pushes the tail
    # past the client's edge, where tmux cuts it (#1407).
    # Two bindings may carry the note (an old key left bound beside a new one): the one
    # the last load recorded in @cockpit_jump_bound wins (cockpit_noted_key, #1124).
    local jk jump=''
    jk=$(cockpit_noted_key jump @cockpit_jump_bound)
    [ -z "$jk" ] || jump=" · prefix $jk jumps"
    local notice_paste="cockpit: review pasted into $where · ↵ sends it$jump"
    local notice_other="cockpit: review pasted into $where · for the agent in front, its claude did not get it · ↵ sends it$jump"
    local notice_queue="cockpit: review queued for $where · it lands when the agent stops"
    # A failing command drops the rest of its arm, so each arm's delete-buffer, which
    # fails on a buffer gone, comes last. The paste arm drops a review still queued
    # from before: its option first, then its buffer. tmux expands the option's name as a
    # format, and its 100 ms limit can cut it to "" (#2774): the unset goes twice with -q,
    # so a cut name ends only one copy and the other lands, and nothing tests the option
    # first, as a cut test would read false and keep the older review for the next Stop.
    # The delete fails when nothing is queued, last in the arm, so tmux's answer is dropped.
    local paste_arm="set-option -p -t $pane @cockpit_review sent"
    paste_arm="$paste_arm ; paste-buffer -p -r -d -b $bufname -t $pane"
    [ -z "$qbuf" ] || paste_arm="$paste_arm ; delete-buffer -b $qbuf"
    paste_arm="$paste_arm ; set-option -pqu -t $pane @cockpit_review_queued"
    paste_arm="$paste_arm ; set-option -pqu -t $pane @cockpit_review_queued ; delete-buffer -b $queued"
    # The arm for another agent in front answers "other", as nothing it leaves tells it from the queue
    # arm when a review was queued for the claude before, and "other claude" while the pane names one.
    local other_arm="set-option -p -t $pane @cockpit_review sent ; paste-buffer -p -r -d -b $bufname -t $pane"
    [ -z "$qbuf" ] || other_arm="$other_arm ; delete-buffer -b $qbuf"
    other_arm="$other_arm ; display-message -p -t $pane '#{?@cockpit_claude_pid,other claude,other}'"
    # The queue arm arms the option the drain reads, then renames the Stop hook's text
    # to the pane's one name, which frees a review queued before under it. A cut on the
    # option's name drops the rename, so the staged buffers stay for the check below.
    local queue_arm="set-option -p -t $pane @cockpit_review_queued $queued"
    queue_arm="$queue_arm ; set-buffer -b ${qbuf:-$bufname} -n $queued"
    [ -z "$qbuf" ] || queue_arm="$queue_arm ; delete-buffer -b $bufname"
    # Each test ends in the server's pid (#2948). tmux's 100 ms limit is one deadline for the whole
    # format, checked before each part expands (tmux 3.8 format.c:4750, 6717), and && reads its
    # operands in order (5176). So a pid that expands says no part before it was cut, and a cut
    # test is false. The paste and the queue arm have a test of their own, or a cut would queue for an idle pane.
    # A cut test runs no arm of its own and answers "again", the one answer that asks again, up to three
    # times in all: an answer that is lost after an arm ran is empty, so no review goes twice.
    # The board says by the process tree whether another agent is in front (#2976), which no format can,
    # so it is asked just before, and the test in tmux adds that the command is still an agent's and not
    # claude's. No answer is no: the review then goes by the pane's state.
    local other=0
    if [ "$(bound 3 "$COCKPIT_TUI_BIN" other "$pane" </dev/null 2>/dev/null)" = 1 ]; then
        other='#{&&:#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},#{?#{m/ri:^-*(claude|[0-9]+[._][0-9]*[._][0-9._]*)$,#{b:pane_current_command}},0,1}}'
    fi
    local go="#{&&:#{m/i:*|#{b:pane_current_command}|*,#{@cockpit_agents_glob}},#{&&:#{!=:#{@panestate},running},#{!=:#{@panestate},needs-input}}}"
    local asks=0 ran=again
    while [ "$ran" = again ] && [ $((asks += 1)) -le 3 ]; do
        ran=$(tmux if-shell -F -t "$pane" "#{&&:#{&&:#{?$other,0,1},$go},#{pid}}" "$paste_arm" \
            "if-shell -F -t $pane '#{&&:$other,#{pid}}' { $other_arm } \
            { if-shell -F -t $pane '#{&&:#{?#{||:$other,$go},0,1},#{pid}}' { $queue_arm } { display-message -p again } }" \
            2>/dev/null)
    done

    # What the arms left, read in one tmux call so the buffers and the option are one moment's:
    # each buffer's name as b:<name>, then the option as o:<value>. A check tmux fails ends as one
    # that cannot tell, which says the review may already be in the pane, as the paste arm may have
    # run, and keeps the store. It deletes the staged buffers, which are never a queued review, and leaves
    # the pane's buffer and the option as they are: the review may be queued. A pane gone by now
    # fails nothing here: display-message takes a target it cannot find with no error
    # (CMD_FIND_CANFAIL, tmux 3.8 cmd-display-message.c) and answers the option empty (lib/pane.sh's
    # pane_read says what was measured), and the scan below finds the staged buffers left.
    # tmux expands each row, and the o: line, under its own 100 ms format limit, which cuts the
    # rest of one to "" (#2774). So each ends in \037 and the server's pid, the shape of
    # cockpit-tui's READ_END, and an answer with a row or the o: line without that end is read
    # again, up to three reads in all. A third cut cannot be checked, as a failed read cannot.
    # The mark is read as n or as q and its value: a bare name in #{?} is looked up, never expanded,
    # so only an unset mark gives n, and a cut that drops the value cannot pass as no mark.
    # -u, as lib/pane.sh's name_tmux reads: a client outside tmux in a locale that is not UTF-8
    # gets each control character of an answer as _ (tmux 3.8 server-client.c:3243-3250,
    # utf8.c:877-880), the \037 too, so no row would end whole. -u marks the client UTF-8
    # (tmux.c:478-479), as TMUX does.
    local seen opt failed='' b why='' tries=0 us=$'\037'
    local mark="o:#{?@cockpit_review_queued,q#{@cockpit_review_queued},n}$us#{pid}"
    while :; do
        if ! seen=$(tmux -u list-buffers -F "b:#{buffer_name}$us#{pid}" \; \
            display-message -p -t "$pane" "$mark" 2>/dev/null); then
            why='did not answer whether it pasted or queued'
            break
        fi
        deliver_whole "$seen" && break
        [ $((tries += 1)) -lt 3 ] || { why='cut each of three answers to whether it pasted or queued'; break; }
    done
    if [ -z "$why" ]; then
        seen=$(printf '%s\n' "$seen" | sed "s/${us}[0-9]*\$//")
        opt=$(printf '%s\n' "$seen" | sed -n 's/^o:q//p')
        # A staged buffer left over: tmux ran neither arm, or an arm stopped at a failing command.
        for b in "$bufname" ${qbuf:+"$qbuf"}; do
            printf '%s\n' "$seen" | grep -qxF "b:$b" || continue
            tmux delete-buffer -b "$b" 2>/dev/null
            failed=1
        done
        # An option that names the pane's buffer with no such buffer: nothing is queued under it,
        # and it goes, as no Stop may read it as a lost review. With a staged buffer left, the queue
        # arm set it and stopped before the rename, and the delivery refuses. With none left, the
        # paste arm may have run with both its unsets cut and its delete freeing the older review's
        # buffer, so the paste may have landed: the delivery cannot tell. Either way it keeps the
        # store.
        if [[ $ran != other* ]] && [ "$opt" = "$queued" ] && ! printf '%s\n' "$seen" | grep -qxF "b:$queued"; then
            tmux set-option -pu -t "$pane" @cockpit_review_queued 2>/dev/null
            [ -n "$failed" ] || why='left the queue mark with no buffer after handing over'
            failed=1
        fi
    fi
    if [ -n "$why" ]; then
        for b in "$bufname" ${qbuf:+"$qbuf"}; do tmux delete-buffer -b "$b" 2>/dev/null; done
        say_to "$client" "cockpit: tmux $why the review for $where, so it cannot be checked, and it may already be in the pane or queued for it: look there before sending it again$(
            keep_hint "$pane" "$store")"
        return 1
    fi
    if [ -n "$failed" ]; then
        say_to "$client" "cockpit: tmux neither pasted nor queued the review for $where, refusing to deliver$(
            keep_hint "$pane" "$store")"
        return 1
    fi
    # Which arm ran, told by the option the queue arm set and the paste arm unset, in the read above
    # (#1102: the notice is no longer a format inside the arms, so it is shown here).
    if [ "$ran" = 'other claude' ]; then say_to -d 0 "$client" "$notice_other"
    elif [ "$ran" != other ] && [ "$opt" = "$queued" ]; then say_to -d 0 "$client" "$notice_queue"
    else say_to -d 0 "$client" "$notice_paste"; fi
    return 0
}
