#!/usr/bin/env bash
# own_tmpdir <var> [mktemp args...]: a private temp dir for a caller that removes it with
# rm -rf when it is done. It runs mktemp -d itself and takes the answer only when it names
# an empty dir of the user's own (#943, #947): the answer is not empty, it does not start
# with -, it resolves, it is neither / nor the cwd, it names its dir directly and not through
# a symlink, the user owns it, and an ls that ran lists nothing in it. A broken or hostile
# mktemp earlier on PATH can answer nothing, a relative name or a dir that exists, and the
# caller's rm -rf would take that dir with it.
# <var> gets the physical path, absolute, so a later cd cannot move what the rm removes.
# 0: <var> is set. 1: refused, <var> is empty, and own_tmpdir_why names the first check
# that refused: mktemp answer dash resolve root cwd symlink owner nonempty. 2: <var> is not a
# variable name the helper can set. Sourced, never run. Bash 4+.
# It defends against a wrong answer from mktemp, checked once, as the answer comes back. It
# does not defend against a race: a process of the user's own can swap the dir between this
# check and the rm, and could remove what it names itself. Nor can it tell a dir mktemp made
# from an empty dir of the user's that was there before; that one passes, and removing an
# empty dir loses nothing. A refusal after mktemp answered removes the answer only when that
# loses nothing too: with rmdir, a dir of the user's that is no symlink and not the cwd (#1593).
#
# own_tmpfile <var> [mktemp args...]: the same for a temp file, which the caller writes, then
# removes with rm -f or renames with mv (#1322). It runs mktemp itself and takes the answer
# only when it names a new, empty file of the user's own: the answer is not empty, its folder
# resolves, it is not a symlink, it is a regular file, the user owns it, it is empty, its mode
# is 0600 as mktemp makes it, and it has one link. An answer that names a file that exists
# would be overwritten, then removed or renamed away. <var> and the statuses are as for
# own_tmpdir, and own_tmpfile_why names the first check that refused: mktemp answer resolve
# symlink regular owner nonempty mode links. The same limits hold: no defence against a race,
# and an empty 0600 file of the user's that was there before passes; taking it loses nothing.
# A refusal after mktemp answered removes the answer only when that loses nothing too: an empty
# regular file of the user's that is no symlink (#1587).
# From mktemp's answer to the write of <var>, own_tmpdir_new or own_tmpfile_new names the answer,
# and cleanup_traps' EXIT trap removes it by the refusal's rule, so a signal in between leaves
# nothing (#2209). One that ends mktemp itself after it made the file and before it printed the
# name leaves it: no name reaches the shell.
own_tmpdir_why='' own_tmpfile_why='' own_tmpdir_new='' own_tmpfile_new=''

# tmp_refused: the line for a refusal of either, in REPLY. The caller has lib/fmt.sh. The check that refused is
# for the caller's log: a full disk is what a person meets.
tmp_refused() {
    home_path "${TMPDIR:-/tmp}"
    REPLY="can't write to $REPLY. Is the disk full? Free some space, then try again"
}

# <caller> <var>: 0 when <var> names a variable own_tmpdir or own_tmpfile can set. Their own
# locals start with _ot_, so such a name would set the local, not the caller's variable.
_own_tmp_var() {
    # Spelled out, not ranges: in a UTF-8 locale [a-z] and [0-9] match more (#842).
    local _ot_w=abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ_0123456789
    case $2 in
        ''|[0123456789]*|*[!$_ot_w]*|_ot_*)
            printf "%s: <var> must be a variable name, got '%s'\n" "$1" "$2" >&2
            return 2 ;;
    esac
}

# shellcheck disable=SC2034  # own_tmpdir_why is read by the caller
own_tmpdir() {                # <var> [mktemp args...]
    local _ot_v=${1-} _ot_a _ot_r _ot_e _ot_p _ot_b
    _own_tmp_var own_tmpdir "$_ot_v" || return 2
    shift
    printf -v "$_ot_v" '%s' ''
    # The answer goes to own_tmpdir_new in the assignment that runs mktemp: bash runs a trap
    # that waits only once that command is done, so an EXIT trap then finds the answer (#2209).
    own_tmpdir_why=mktemp
    own_tmpdir_new=$(mktemp -d "$@") || { own_tmpdir_new=''; return 1; }
    _ot_a=$own_tmpdir_new
    own_tmpdir_why=answer;   [ -n "$_ot_a" ] || return 1
    # <var> is empty, so no caller's trap removes the dir mktemp -d made: the drop does.
    if ! _own_tmpdir_ok; then _own_tmpdir_drop; return 1; fi
    own_tmpdir_why=''
    printf -v "$_ot_v" '%s' "$_ot_r"
    own_tmpdir_new=''
}

# The dir own_tmpdir_new names, own_tmpdir's answer before <var> holds it, goes with rmdir, which
# takes an empty dir and nothing else, so removing it loses nothing: on a refusal, and from
# cleanup_traps' EXIT trap when the script ends in between (#2209). Only a dir of the user's, by
# bash's own tests on the answer as mktemp gave it, so a missing ls, dirname or basename still
# removes it; a missing rmdir leaves it. A symlink is never followed: -L catches link, and a name
# ending in / or /. is left, since -L follows link/ and link/. to the target. The cwd stays, which
# rmdir would take when empty. Root needs no test of its own: -O refuses / for every user but
# root, and rmdir cannot remove it (EBUSY). As above, no defence against a race between these
# tests and rmdir. With the global empty no test holds, and no command runs.
_own_tmpdir_drop() {
    local _ot_d=$own_tmpdir_new
    own_tmpdir_new=''
    case $_ot_d in
        */|*/.) ;;
        *) [ ! -L "$_ot_d" ] && [ -d "$_ot_d" ] && [ -O "$_ot_d" ] && ! [ "$_ot_d" -ef . ] \
               && rmdir -- "$_ot_d" 2>/dev/null ;;
    esac
}

# own_tmpdir's checks on mktemp's answer _ot_a, from dash on, in own_tmpdir's locals: 0 with
# _ot_r the physical path, 1 when a check refused, own_tmpdir_why naming it.
# shellcheck disable=SC2034  # own_tmpdir_why is read by own_tmpdir's caller
_own_tmpdir_ok() {
    # Before any cd, dirname or basename: cd -- - goes to $OLDPWD, and a leading - can read
    # as an option.
    own_tmpdir_why=dash;     case $_ot_a in -*) return 1 ;; esac
    # CDPATH cleared: with it set, a relative answer resolved under another dir.
    own_tmpdir_why=resolve;  _ot_r=$(CDPATH='' cd -P -- "$_ot_a" 2>/dev/null && pwd -P) \
        && [ -n "$_ot_r" ] || return 1
    own_tmpdir_why=root;     [ "$_ot_r" != / ] || return 1
    own_tmpdir_why=cwd;      [ "$_ot_r" != "$(pwd -P 2>/dev/null)" ] || return 1
    # The answer names its dir directly: its resolved parent plus its last name is the
    # resolved path. A link is refused however it is spelled: link, and link/ or link/., which
    # -L would follow to the target. An answer whose last name is . is refused here too. The
    # parents may be links: they are resolved, not refused.
    own_tmpdir_why=symlink
    _ot_p=$(CDPATH='' cd -P -- "$(dirname -- "$_ot_a")" 2>/dev/null && pwd -P) || return 1
    _ot_b=$(basename -- "$_ot_a")
    [ -n "$_ot_p" ] && [ "${_ot_p%/}/$_ot_b" = "$_ot_r" ] || return 1
    own_tmpdir_why=owner;    [ -O "$_ot_r" ] || return 1
    # Fails closed: an ls that cannot run or read the dir is a refusal, not an empty list.
    own_tmpdir_why=nonempty; _ot_e=$(ls -A -- "$_ot_r" 2>/dev/null) && [ -z "$_ot_e" ] \
        || return 1
}

# shellcheck disable=SC2034  # own_tmpfile_why is read by the caller
own_tmpfile() {               # <var> [mktemp args...]
    local _ot_v=${1-} _ot_a _ot_p _ot_r _ot_l
    _own_tmp_var own_tmpfile "$_ot_v" || return 2
    shift
    # Empty before any check: a caller's EXIT trap removes what <var> names.
    printf -v "$_ot_v" '%s' ''
    # As in own_tmpdir: the answer goes to own_tmpfile_new in the assignment that runs mktemp.
    own_tmpfile_why=mktemp
    own_tmpfile_new=$(mktemp "$@") || { own_tmpfile_new=''; return 1; }
    _ot_a=$own_tmpfile_new
    own_tmpfile_why=answer;   [ -n "$_ot_a" ] || return 1
    # <var> is empty, so no caller's trap removes the file mktemp made: the drop does.
    if ! _own_tmpfile_ok; then _own_tmpfile_drop; return 1; fi
    own_tmpfile_why=''
    printf -v "$_ot_v" '%s' "$_ot_r"
    own_tmpfile_new=''
}

# The file own_tmpfile_new names, own_tmpfile's answer before <var> holds it, goes on a refusal
# and from cleanup_traps' EXIT trap (#2209), but only an empty regular file of the user's that is
# no symlink. Empty is the bar: removing such a file loses nothing, as taking one does, while a
# file with content may be one of the user's that mktemp named. A symlink is never followed, and
# a fifo or another user's file stays. Bash's own tests, on the answer as mktemp gave it, so a
# missing dirname or ls still removes the file; a missing rm leaves it. As above, no defence
# against a race: the name can change between these tests and the rm. With the global empty no
# test holds, and no command runs.
_own_tmpfile_drop() {
    local _ot_d=$own_tmpfile_new
    own_tmpfile_new=''
    [ ! -L "$_ot_d" ] && [ -f "$_ot_d" ] && [ -O "$_ot_d" ] && [ ! -s "$_ot_d" ] \
        && rm -f -- "$_ot_d"
}

# Both drops, which cleanup_traps' EXIT trap runs first.
own_tmp_drop() { _own_tmpdir_drop; _own_tmpfile_drop; }

# own_tmpfile's checks on mktemp's answer _ot_a, from resolve on, in own_tmpfile's locals: 0
# with _ot_r the physical path, 1 when a check refused, own_tmpfile_why naming it.
# shellcheck disable=SC2034  # own_tmpfile_why is read by own_tmpfile's caller
_own_tmpfile_ok() {
    # The folder resolved, CDPATH cleared, and the last name put back. Nothing cds to the
    # answer itself, so a leading - needs no check of its own. The folder and its parents may
    # be links: they are resolved, not refused.
    own_tmpfile_why=resolve
    _ot_p=$(CDPATH='' cd -P -- "$(dirname -- "$_ot_a")" 2>/dev/null && pwd -P) \
        && [ -n "$_ot_p" ] || return 1
    _ot_r=${_ot_p%/}/$(basename -- "$_ot_a")
    own_tmpfile_why=symlink;  [ ! -L "$_ot_r" ] || return 1
    # A dir is no file to write, and a fifo would hang the caller's write.
    own_tmpfile_why=regular;  [ -f "$_ot_r" ] || return 1
    own_tmpfile_why=owner;    [ -O "$_ot_r" ] || return 1
    own_tmpfile_why=nonempty; [ ! -s "$_ot_r" ] || return 1
    # The mode and the link count, from one ls -l line. An ls that fails is a refusal. After
    # the mode, . is an SELinux context; + is an ACL, which may let others in, and is refused.
    own_tmpfile_why=mode;     _ot_l=$(ls -ld -- "$_ot_r" 2>/dev/null) || return 1
    case ${_ot_l%% *} in -rw-------|-rw-------.) ;; *) return 1 ;; esac
    # One link: a second name for the file would take the caller's writes.
    own_tmpfile_why=links;    _ot_l=${_ot_l#"${_ot_l%% *}"}; _ot_l=${_ot_l#"${_ot_l%%[! ]*}"}
    [ "${_ot_l%% *}" = 1 ] || return 1
}

# cleanup_traps <function>: <function> runs from the EXIT trap however the script ends. Each trap
# ignores HUP, INT and TERM first, so no signal stops the cleanup once it has begun (#1397,
# #1411). HUP, INT and TERM end the script by that same signal (#2208): its trap exits 129, 130
# or 143, and the EXIT trap, after <function>, resets the signal and sends it to the shell. So a
# bash that waits on the script stops after a Ctrl-C too, unless it traps INT itself, and the
# number after exit is the status only if the signal does not end the shell. bash runs the INT
# trap once the foreground command ends, even one that did not die by SIGINT, so a SIGINT ends
# the script then too. A caller in a command substitution arms them there: the signal goes to
# $BASHPID, the shell that runs the trap, which is $$ in a main shell (#2218). A later call
# arms them again, with its own function. Before <function> the EXIT trap runs own_tmp_drop, which
# removes the answer own_tmpdir or own_tmpfile holds before <var> names it. So a caller calls
# cleanup_traps before it takes its temp file or dir, and a signal in between leaves nothing
# (#2209).
cleanup_traps() {             # <function>
    cleanup_sig=''
    trap 'trap "" HUP INT TERM; own_tmp_drop; '"$1"'
        [ -z "$cleanup_sig" ] || { trap - "$cleanup_sig"; kill -s "$cleanup_sig" $BASHPID; }' EXIT
    trap 'trap "" HUP INT TERM; cleanup_sig=HUP; exit 129' HUP
    trap 'trap "" HUP INT TERM; cleanup_sig=INT; exit 130' INT
    trap 'trap "" HUP INT TERM; cleanup_sig=TERM; exit 143' TERM
}
