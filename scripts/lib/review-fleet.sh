#!/usr/bin/env bash
# tmux-review's review entry (what r on a board row runs) and --request.
# Sourced by tmux-review, never run. Bash 4+.

# Starts --deliver, then --done, for the review in <store>, through run-shell because a popup kills
# its children as it closes. --deliver gets the client too, as nothing reads its stderr (#2630).
# tmux expands the text as a format, and past its 100 ms limit runs nothing with no error (#2954).
# So the job's shell answers: run-shell with no -b hands its output back, and "started" says that
# the shell has the text, with the delivery in its background. It holds this script alone, not the
# server. The text must stay without a format: every path is shq-quoted for the shell, and the whole
# goes through fesc, which leaves tmux nothing to expand. tmux checks the limit before such a text
# and never inside it (3.8 format.c:6717), so an empty answer says that none of it ran, and it
# asks again. One case breaks that: tmux ends a client that stalls over 10 s with status 0 and its
# output unsent (3.8 server-client.c:2373), so the job ran and a second one starts. That one finds
# the store archived and says so, or pastes again if the first is still on its way. A tmux that
# fails tells nothing, so it is not asked again. start_job in tui/src/data.rs is the board's copy.
start_deliver() {             # <pane> <store> <dir>
    local pane=$1 store=$2 job said rc
    # The store goes only when --deliver succeeds: a refusal comes after the
    # popup is gone, and the store is the only copy.
    job="{ if $(shq "$SELF") --deliver $(shq "$REVIEW_CLIENT") $(shq "$pane") $(shq "$store") \
$(shq "$3"); then $(shq "$SELF") --done $(shq "$store"); fi; } >/dev/null 2>&1 & echo started"
    for _ in 1 2 3; do
        said=$(tmux run-shell "$(fesc "$job")" 2>/dev/null); rc=$?
        [ "$said" != started ] || return 0
        [ "$rc" -eq 0 ] || {
            say_to -e "$REVIEW_CLIENT" "cockpit: tmux failed as it started the delivery, so the \
review may already be in the pane: look there before sending it again$(keep_hint "$pane" "$store")"
            return 0; }
    done
    say_to -e "$REVIEW_CLIENT" \
        "cockpit: the review was not sent: tmux did not start it$(keep_hint "$pane" "$store")"
}

# The loop is re-exec'd, not called: it ends in `exit`.
review_pane() {
    local pane=$1 dir=$2 store rc
    local sess
    review_name --open "$pane" "$dir" || { say_to -e "$REVIEW_CLIENT" "cockpit: $REPLY"; return 1; }
    sess=$REPLY store="$REPLY/comments.md"
    # umask in the subshell, so the parents and the store are born private.
    # [ ! -L ]: a store path is derivable, so a planted symlink is refused.
    (umask 077; mkdir -p -- "$sess" && [ ! -L "$store" ] && : >> "$store") || {
        say_to -e "$REVIEW_CLIENT" "cockpit: could not create $sess"
        return 1
    }
    REVIEW_PANE_ID=$pane REVIEW_CLIENT=$REVIEW_CLIENT "$SELF" --loop "$dir" "$store"
    rc=$?
    if [ "$rc" -eq 20 ]; then
        start_deliver "$pane" "$store" "$dir"
    elif [ "$rc" -eq 21 ]; then
        # Approved (the loop wrote the ref). clear_sess, not rm -rf: a review
        # already queued for a busy pane must survive the approval.
        tmux set-option -pu -t "$pane" @cockpit_review 2>/dev/null
        "$(dirname "$SELF")/agent-state" recount "$pane"
        clear_sess "$sess"
        say_to "$REVIEW_CLIENT" \
            "cockpit: review approved · the next one shows only what changed"
    else
        rm -f -- "$sess/revdiff.err"
        rmdir -- "$sess" 2>/dev/null   # empty after a discard; a kept store keeps it
    fi
}

# --- --request: the agent asks ----------------------------------------------
# Run from the agent's own Bash tool (the cockpit-review skill): one popup on the
# pane, and the batch back on stdout with exit 10. The loop's exit code decides,
# not the store: the popup's /bin/sh writes it to <sess>/rc, read below. display-popup hands
# back the command's own status as well (a #1248 row shows it), which nothing here
# reads. A timed-out launcher leaves the popup running; running it again resumes
# the kept comments.
request() {                   # <pane>
    local pane=$1 dir root sess store w h rc t client why='' had=''
    is_pane "$pane" || { usage; exit 2; }
    dir=$(pane_workdir "$pane"); rc=$?
    # A cockpit-tui workdir that ran past its bound or failed gives no folder, and is said (#2640).
    case $rc in 4|5) printf 'tmux-review: %s\n' "$(pane_no_dir "$rc" "$pane")" >&2; exit 1 ;; esac
    [ -n "$dir" ] || { printf 'tmux-review: the pane is gone\n' >&2; exit 1; }
    root=$(git_root "$dir") || [ "$?" -eq 1 ] || {
        printf 'tmux-review: git could not read the repo at %s\n' "$dir" >&2; exit 1; }
    # The popup opens on pane_client's client by name (#2630). With no -c, display-popup takes
    # tmux's best client (cmd-find.c:104-130), a control-mode one too, which draws no popup, and
    # any session's when the pane's has none.
    client=$(pane_client "$pane"); rc=$?
    case $rc in
        1) printf 'tmux-review: no client that can show a popup is attached to %s'"'"'s session' \
               "$(label_ask "$pane")" >&2
           printf ' — nowhere to open the review\n' >&2
           exit 1 ;;
        2) printf 'tmux-review: tmux could not list the clients of %s'"'"'s session\n' \
               "$(label_ask "$pane")" >&2
           exit 1 ;;
    esac
    review_name --open "$pane" "$root" || { printf 'tmux-review: %s\n' "$REPLY" >&2; exit 1; }
    sess=$REPLY store="$REPLY/comments.md"
    # A folder already there may be a review still open in a popup whose launcher died, which the
    # agent asks for again, with or without a store (after `Delete` it has none): a call that
    # opens no popup removes only what it made (#2768).
    [ ! -e "$sess" ] || had=1
    (umask 077; mkdir -p -- "$sess" && [ ! -L "$store" ] && : >> "$store") || {
        printf 'tmux-review: could not create %s\n' "$sess" >&2; exit 1; }
    # A killed launcher's popup still writes rc when closed: clear it first, so
    # the rc read below is this popup's. The popup's script makes rc before anything else, so
    # an rc left empty is a popup that ended early, and no rc is no popup run (#2768).
    rm -f -- "$sess/rc"
    # -T is a tmux format, so a # in the path would expand: fesc. The command is
    # not a format (measured on 3.8). /bin/sh runs the loop's script, with the values as $1 on,
    # so a fish default-shell runs the loop and gets its status too (#1441, #1456). The loop gets
    # the popup's client, so its lines are said there (say_to, #2630). popup_open judges the popup
    # by tmux's words: a refusal is said on stderr, which the agent reads, and exits 1 (#2629).
    t=${root/#"$HOME/"/\~/}
    client_fit review "$client" "$pane" &&
        popup_open "$client" "$pane" "$w" "$h" Review "$(fesc "requested · $t")" \
        -e "REVIEW_FACT=requested · $t" -- /bin/sh -c \
        ': > "$5"; REVIEW_PANE_ID=$1 REVIEW_CLIENT=$6 "$2" --loop "$3" "$4"; echo $? > "$5"' \
        sh "$pane" "$SELF" "$root" "$store" "$sess/rc" "$client" || why=$REPLY
    # tmux says nothing, with exit 0, when a popup is already up where this one would open: on
    # the client in 3.8 (cmd-display-menu.c:692-694), in the pane's window on tmux master, where
    # the popup is a modal pane (cmd-display-menu.c:475-476 at a73616d7). No rc is no popup run,
    # and an open popup only its likely cause, so the line names neither and says it is a guess.
    # The agent must not close the human's popup: it asks them (#2768).
    [ -n "$why" ] || [ -e "$sess/rc" ] || why="no review popup ran, most likely because a popup \
is already open where it would show. Ask the human to close it, or to finish it if it is this \
review, and run this again only when they say so"
    [ -z "$why" ] || {
        printf 'tmux-review: %s\n' "$why" >&2
        # the store made above, when no comment is in it, and then its folder; a folder
        # that was already there stays, with what it holds
        [ -n "$had" ] || { [ -s "$store" ] || rm -f -- "$store"; rmdir -- "$sess" 2>/dev/null; }
        exit 1; }
    rc=$(cat -- "$sess/rc" 2>/dev/null); rm -f -- "$sess/rc"
    case "$rc" in
        126) printf 'tmux-review: revdiff failed\n' >&2
             cat -- "$sess/revdiff.err" >&2 2>/dev/null; rm -f -- "$sess/revdiff.err"
             exit 1 ;;
        124) printf 'tmux-review: no review opened\n' >&2   # the loop's reason follows
             cat -- "$sess/revdiff.err" >&2 2>/dev/null; rm -f -- "$sess/revdiff.err"
             rmdir -- "$sess" 2>/dev/null; exit 1 ;;
        125) cat -- "$sess/revdiff.err" >&2 2>/dev/null; rm -f -- "$sess/revdiff.err"   # git.sh's words
             rmdir -- "$sess" 2>/dev/null; exit 1 ;;
        127) printf 'tmux-review: revdiff not found: install it, see #233\n' >&2; exit 1 ;;
        # The loop could not load (#959). Its own stderr went to the closed popup.
        3)   printf 'tmux-review: the review could not load\n' >&2
             rmdir -- "$sess" 2>/dev/null; exit 3 ;;
        20) [ -s "$store" ] || exit 0
            # The agent has the review the moment this returns: "sent", as the
            # paste path sets it.
            tmux set-option -p -t "$pane" @cockpit_review sent 2>/dev/null
            compose "$store" "$root"; done_store "$store"; exit 10 ;;
        21) # a, approved: review_pane's clean-up.
            tmux set-option -pu -t "$pane" @cockpit_review 2>/dev/null
            "$(dirname "$SELF")/agent-state" recount "$pane"
            clear_sess "$sess"
            exit 0 ;;
        *)  # leave, discard or a dropped popup: the store stays as the loop left it.
            rmdir -- "$sess" 2>/dev/null
            exit 0 ;;
    esac
}

# The pane is REVIEW_PANE_ID (-p), which the board's r passes with its client; tmux-review
# refuses a run with neither -p nor a mode before it gets here.
main_entry() {
    local pane=$REVIEW_PANE_ID dir rc root
    dir=$(pane_workdir "$pane"); rc=$?
    # A cockpit-tui workdir that ran past its bound or failed gives no folder, and is said (#2640).
    case $rc in 4|5) say_to -e "$REVIEW_CLIENT" "cockpit: $(pane_no_dir "$rc" "$pane")"; return 0 ;; esac
    if [ -z "$dir" ]; then
        say_to -e "$REVIEW_CLIENT" "cockpit: the pane is gone"
        return 0
    fi
    root=$(git_root "$dir") || [ "$?" -eq 1 ] || {
        say_to -e "$REVIEW_CLIENT" "cockpit: git could not read the repo at $dir"
        return 0
    }
    review_pane "$pane" "$root"
}
