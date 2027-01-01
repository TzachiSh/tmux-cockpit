# Troubleshooting

This page is what to do when the board or the panel misbehaves, and the limits of the hooks,
the states and tmux itself that are still open: each entry names a symptom and its cause, and
the fix where there is one. The one tip among them is "Screenshots and benchmarks".
Start with `install.sh --check`, the doctor: [docs/install.md](install.md#the-doctor) lists
what it checks and what each of its lines means.

## The board and the panel

**The popup is blank.** Something captured stdout. ratatui paints on stdout, so
`act=$(cockpit-tui board)` swallows the entire UI and the popup renders empty.
The action comes back through `$COCKPIT_ACTION`. Never use command
substitution on the binary.

**The board draws but ignores every key.** It has no controlling terminal.
crossterm builds its event reader lazily on the first `poll` and caches a
failure forever, so a daemonized or hook-spawned invocation paints a TUI that
answers nothing. The binary probes with `event::poll(Duration::ZERO)` before it
initialises the terminal and prints one line instead. Reproduced with `setsid`,
with `</dev/null`, and with a non-tty stdin. A real `display-popup -E` has a pty
and is fine.

**A panel outlives its tmux server.** crossterm 0.29 rereads a hung-up tty
forever, so a loop blocked in `event::read` never sees its signal flag again.
The board and the panel each run a thread that `poll`s the tty for `POLLHUP`
or `POLLERR` and exits when it comes. The action file is left unwritten. A
`POLLNVAL` (an fd `poll` cannot watch) leaves the process unwatched.

**A crash left nothing behind.** `display-popup -E` closes the popup the moment
the command exits, so a panic disappears with it. The log is at
`$XDG_STATE_HOME/tmux-cockpit/tui.log` (`~/.local/state` if not absolute), on by default.
`scripts/cockpit-board` and `scripts/cockpit-panel` name it to the binary by `tui_log`
(`scripts/lib/xdg.sh`) and append its stderr to it, and `scripts/tm` names it to the accounts
picker by `tui_log` too. The poller's start (`start_cmd` in `tui/src/poll.rs`, #2544) runs
`tui_log` and names the log to the poller it starts. `tui_log` only spells the path: the binary
makes the log's folder when it has a line to write, and the board's and the panel's scripts make
it first with `log_dir`, as they append to it (#2699). Past 1 MiB the binary
moves it to `tui.log.1` and starts a new one. The board logs a tick only when the fetch
took over 500 ms or the read started or stopped failing. The tick's line ends with the time of
each part of that fetch in whole ms (#2876): `list-panes=` the pane listing, `options=` the
reads of the plugin's options, such as the agent list, `accounts=` the account folders and the
pool, `rows=` every row's process tree and transcript, `previews=` the screen
captures, and `other=` the rest of the fetch's time. The fetch reads no subagent file: a thread of
the board's reads them after its first rows are drawn. A read that failed at the listing has its
time on `list-panes=`. Once a run, the board logs `board first rows <ms>, <n> subagent files
opened`: the time from its start to the first frame drawn after a good read, when that frame shows
rows, and the subagent files opened by then, 0 as their reads start after it. A board whose first read
shows no agent writes no such line.

**The glyphs shift the columns.** `● ◑ ✓ ◆ ←` and `★` and `→` among the signs of the actions have no one width: some
terminals draw such "ambiguous" characters two cells wide. The 2-column gutter
absorbs that before the name, and nothing does before the time. If it looks wrong, `set -g @cockpit_icons ascii` swaps the
glyphs and the borders of the screens for a tier that is byte-stable across fonts.

**Screenshots and benchmarks.** `COCKPIT_READONLY=1` makes the binary skip every
`set-option`, so watching the fleet does not mutate it.

**A stale `@cockpit_board_wake` entry.** A board ended by a signal or a crash
leaves its entry. It is harmless: the hook only signals a channel, and the next
board to start drops it.

## Hooks and states

**A pane stays grey after `install.sh --hooks`.**
A hook that `install.sh --hooks` adds reaches a session that is already
running: Claude Code watches its settings files and reloads them when they
change (<https://code.claude.com/docs/en/settings.md>, "When edits take
effect"). The exception the page names is a settings file created in a
folder that did not exist when the session started. Such a pane stays grey
until it restarts.

**A turn that starts with no hook keeps its old state while the model thinks.**
`UserPromptSubmit` fires for a typed prompt and for turns Claude Code starts
on its own: a session-scoped scheduled task, a `/loop` iteration included,
and another session's message
(<https://code.claude.com/docs/en/hooks.md>, "UserPromptSubmit"), and the
wake of background work: a subagent's report-back, a shell's end or a
monitor's event ([docs/how-it-works.md](how-it-works.md#background-work)).
Each one sets the pane `running`. With in-process teammates, the default, a
teammate's idle message wakes its lead with no hook of its own, and
`TeammateIdle` lifts the lead's pane from `done`, `behind` or no state to `running` in
its place. In split-pane team mode that hook lands on the teammate's own pane
([docs/reference/states.md](reference/states.md#deliberately-unwired)), and
whether the lead's wake fires any hook there is not known: if none does, the
lead's pane keeps its last state, `done` or idle, until its first tool call.
No other turn that starts with no hook is known.

**A pane's state looks stale.**
A hook that fails, and each labelled read below that tmux cut, leaves one line
in cockpit-tui's log: `tui.log` in the state folder's `tmux-cockpit/`
(`$XDG_STATE_HOME`, else `~/.local/state`), or `COCKPIT_LOG` when it is set,
by `tui_log` in `scripts/lib/xdg.sh` (#2699). Under Claude Code's env scrub a
hook names it only once `scrub_state` took the tmux server's folder
(`hook_log` in `scripts/lib/hook.sh`): agent-context takes none, so its verb
logs only to a `COCKPIT_LOG` already in its environment. Each line starts with
the time in microseconds since 1970, which `date -d @$((<stamp> / 1000000))`
reads. The lines:
- `tmux cut hook read %5, try 1 of 3`, and `try 2 of 3`: tmux's 100 ms format
  limit cut the hook's read, and the hook read it again
  ([A busy tmux server](#a-busy-tmux-server)).
- `tmux cut the hook read %5 three times`: the third read was cut too, and the
  hook failed.
- The same two lines for cockpit-tui's other reads, each named by its own words:
  `option read`, `poll scan`, `poll dirs`, `layout listing` (a save's, a
  plan's, a restore's or `resume`'s pane listing), `pane dirs` (goto's and
  msg's list), `account panes` (the panes of one account), `fleet listing`
  (the board's, `--rows`' and `--json`'s), `panes listing` (the panes verb's,
  which agent-state's account-mod held reads), `sessions listing`
  (the sessions picker's), `restore read %5` (a restore's read of one pane),
  `bill read %5` (accounts switch's, and R's, read back of the bill it wrote, #2774),
  `restart mod wait %5` (R's wait for the account mod in a billed pane, #2868),
  `account read %5` (`resume command`'s read of the account it resumes under,
  #2930),
  `session read %5` (msg's and trace's read of their own pane's session, #2325),
  `server read` (a save's read of the server's start and kept count), `last
  read` (`layout last`'s read of the last save's record), `session listing` (a
  restore's list of sessions), `restore panes` (a restore's list of the panes of
  the session it writes to), `named panes` and `pane names` (the panes, then each one's own
  name, for Name this pane and the pane verb) and `buffer listing` (the login window's check of
  tmux's paste buffers, #2785). A read not named here leaves no line when cut,
  as the heal's list of gone panes and the folder read at a session's end do.
- `tmux cut state write %5, try 1 of 3`, and `try 2 of 3`: the state write's
  mark came back cut, and the hook sent the write again (#2719). `tmux cut the
  state write %5 three times`: the third call's was cut too, and the hook sends
  it no more.
- `tmux did not answer <command> in 2 s, killed`: a tmux call ran past its
  wait and was killed. Its command word and no more.
- `hook session %5: failed, <kind>`: the verb failed. The kind is `cut` or
  `refused` (tmux's answer held a record no cut prints) for the hook's read,
  and `no answer` when that read got no answer within 2 s. Any other fault
  gives `hook session %5: failed` alone, a state write that got no answer, was
  cut on its last call, or whose mark came back cut whole or with its set (`tmux
  cut the state write of %5 and its report`, no cut line) among them. `-`
  stands for no pane. The reason itself is shown on the tmux client and never
  written in the log, as it can name a folder.
- After a SessionStart, `hook session %5: failed` can be a cut on one of the
  session plugin's folder writes (#2774). The session id, the claude and the
  drop of the old bill go first in the hook's write, each twice, so they landed.
  The folder writes go once, after them. When the folder or `@cockpit_cwd` was
  lost, the next prompt writes both again. The start folder a resume uses
  (`@cockpit_resume_dir`) is written again only by the next new session or
  launch, and the folder's name (`@cockpit_folder`), when only it was cut, by
  the next move to another folder or new session.

Grep the log for `tmux cut` and `: failed` near the time the state stopped
changing. A hook whose cockpit-tui never ran writes no line: a binary that is
missing, older than the plugin or on another hook ABI is said on the tmux
client alone. A hook that Claude Code's timeout killed writes none either
(#2711), and neither does a session or sub verb that found no tmux server, as
it had no work. The status line's read of the account options keeps no kind, so it
still writes `failed` there. A state write that a cut leaves unknown after
three calls, each checked by its mark
([A busy tmux server](#a-busy-tmux-server), below), fails the verb, which
writes its `failed` line (#2719).

A hook on a clean read touches no file for the log. A hook that fails, or
whose read tmux cut, writes its line, so while the state folder's drive is
stuck that hook waits for the drive, up to Claude Code's own hook timeout
(#2711). No such hook has written under the state folder before its line, and
the binary cannot write the line after the client's message, which `hook_run`
shows once the binary has ended.

## tmux 3.8 can crash

**The tmux server is gone, with every session, after a menu was open.**
tmux 3.8 can crash when a pane ends while a menu is open on it and its window stays (#2995).
Every session on that server ends, with every agent and shell in it. The menu can be
cockpit's (`prefix a`, a tap on `≡`) or tmux's own right-click menu. The menu keeps drawing with
the pane that is gone, so whether it crashes is chance. 3.8a has tmux's fix: its CHANGES names
"a crash when redrawing a menu after its target pane or session has been destroyed".

To fix it, run `bootstrap.sh`, which builds 3.8a, and then restart the tmux server: a running
one stays on its old version until it ends. A restart ends every session, with the agents and
shells in them. So save the layout first with `tm --save`. Go on only when it printed the name of a
save, alone or after `same as`, and no error. Then run `tmux kill-server`, and `tm -r latest`
brings back the windows and the agents that can resume. Until then, close a menu before the
program in its pane ends.

On 3.8 cockpit loads and warns on the status line, once in a server's life: 15 seconds after an
attach, or after a reload with a client attached. It stays 10 seconds or until a key. It is not
shown while a window waits for you, nor after an attach that shows a line of its own, such as the save
to restore: the next session change or reload tries again. The doctor's `tmux` row grades the
server that runs, and says when only the restart is missing. It warns when that server gives no
answer in 2 seconds.

## A busy tmux server

**A busy or paused tmux server misreads a test or a value.**
tmux 3.7 and later cut a format that runs past 100 ms of wall time, and every expansion
after that point reads as empty. A busy or paused server can cut an `if -F` test,
and a bare `==` then reads its two cut sides as equal. The tests whose cut lasted read
1 only for a compare read whole: basket_clear's, the board's kill and each Stop count's
(`count()` in `tui/src/panestate.rs`, #2774). A
cut option name is a class of its own (the next entry). These tests stay as they
are, since the next event puts each one right:
- `own_part()` in `tui/src/panestate.rs`, the unmark guards: a cut leaves the agent view
  mark, or `@cockpit_fg` unwritten, until the pane's next hook. `@cockpit_fg` is set last,
  only when the four job marks read empty after their unsets, and each of these sets carries
  `-q`, so a cut test or a cut name (the next entry) leaves it unset. The refresh with each
  state change makes the same test, so the next hook does them all again. Without `-q` a cut
  name there would exit the call 1, so the hook would read the state write as refused, its mark
  unread (#810). At SessionEnd it keeps
  `@cockpit_fg`, which the poller reads only as set or unset (`pane_fmt` in
  `tui/src/poll/tick.rs`). The poller drops it once the pane runs no agent (`Tick::scan`), and
  the next session's start writes a new one.
- `claim` and `Poller::release` in `tui/src/poll.rs`, the poller slot's claim and release: a
  cut skips the claim, leaves a dead pid that the next claim clears, or takes or drops a live
  poller's slot. That poller exits at its next tick (`Tick::run`), and the next hook starts one
  if none runs.
- `tui/src/poll.rs`'s `ensure_dirs`, the stale poller sweep, and `EMPTY` and `equals`, the
  empty slot's test and the compare of every take-back of
  `@cockpit_poll_err`: a cut skips an unset that the next sweep makes, or a scrub message that
  the next hook writes, or takes back another message in `@cockpit_poll_err` that its writer
  sets again. A read error taken back so comes back at its poller's next failing tick, through
  its put-back (`err` in `tui/src/poll.rs`), which a cut skips until the tick after.
- In `cockpit.tmux`, the fullscreen key's binding (`$fsk`) and the status bar click
  (`MouseUp1Status`): a cut takes the wrong branch of one press. A cut in
  the fullscreen key's walk over the session's windows (its two `#{W:...}` texts) leaves
  some of their borders as they were for that press.
- The sweep hooks' `@cockpit_sweep_seq` bump in `cockpit.tmux`, the sweep sequence: a cut in
  the bump's value writes an empty value or 0, or leaves the number as it was. That event's sweep
  still walks (`sweep()` in `tui/src/panestate.rs`), older sweeps skip, and the next event counts
  on from there. Only an equality test reads the number. A probe on tmux 3.8 cut the bump from 5
  at each call in turn and read 6, 5, 6, five empty values, then 0 and 0. A cut in the
  `run-shell` command's own expansion can lose that event's sweep instead, and the counts wait
  for the next event. A cut on the bump's option name does not (the next entry). The per window
  test of a sweep (`window_format()` in `tui/src/panestate.rs`) can drop one window from the
  newest walk, until the next event.

**A busy or paused tmux server drops a read or a set.**
The same cut can land on an option's name. tmux expands every `set-option` and
`show-options` name as a format (3.8 `cmd-set-option.c:252`, `cmd-show-options.c:123`), so
a cut reads it as "" and the command fails. On 3.8 the error says "ambiguous option" or
"invalid option" at random, since tmux reads an int it never set (3.8 `cmd-set-option.c:238`), and
3.9 always says "invalid option". So cockpit tells a cut by the empty name after it (#3446).
A failed command drops the rest of its command list (`cmd-queue.c:756`): one `tmux a \; b`
call, one hook, one binding or one `if-shell` body. A `source-file` block is one list per
line. With `-q` a cut name ends only its own set (`cmd-set-option.c:264`). So the state call
(`tui/src/panestate.rs`) carries `-q` on each set at the top of its lists, and the poller's
unbind unsets `@cockpit_job` last. A `show-options -q` of a cut name prints nothing, as for an
unset option, so cockpit-tui reads the global options it needs with one `show-options -g` that
names none, and checks the end of every line (#2608). The settings also need two window options
and the server option `theme`, which they ask by name with `-q`: tmux always has all three, so one
that is missing was cut, and the read is made again (#3167, #3183). A hook's read that comes back cut is made
again, up to three reads in all, and only a third cut fails the hook (#2704). A state write that
sets `@panestate` is checked by the mark it prints right after the set, and one a cut left
unwritten is sent again, up to three calls in all. Two cuts in one call, on the set and on its
mark, are not healed, and the hook fails with `tmux cut the state write of %N and its report`
(#2719). The unsets of `@panestate` carry no `-q`, so a cut there fails
the call and the hook says so. The `window-pane-changed[8]` hook in `cockpit.tmux` carries `-q`
on its set of `@cockpit_ctx_all`, so a cut name ends only that set and the retest writes the
gauge cells (#2479). `accounts switch` (`Go::Mod` and `Go::Clear` in `tui/src/fleet.rs`) writes
each set of a pane's bill twice with `-q` through `twice_q` in `tui/src/data.rs`: one call takes
at most one cut, so one copy lands, and every set in that call goes through it, as a plain set
after a doubled one could still be cut and drop the rest. `-q` hides a pane that is gone as well,
so the switch reads the bill back and says what tmux holds (#2774). `workdir --set`
(`set_workdir` in `tui/src/data.rs`) writes `@cockpit_dir` and `@cockpit_folder` through
`twice_q` the same way, so a cut name no longer leaves the old folder's name. A pane gone
between its read and its write has no name to keep (#2774). Each Stop count (`count()` in
`tui/src/panestate.rs`) carries `-q` on its set or unset and tests the count again after it, so a
cut name ends only that set, the retest writes, and the stored formats and the fleet's sums after
it still run. A pane gone before the call has no count to keep (#2774). The board's resume
(`scripts/cockpit-board`) sets the new pane's `remain-on-exit` and `@cockpit_made` twice each
with `-q` the same way: a cut name drops one copy, and the other lands (#2746). Two stalls in one
call that cut both `@cockpit_made` names leave the pane made with no mark, and the board's note
then says that Claude closed at once. The load hint's one-shot in `cockpit.tmux` sets
`@cockpit_restore_decided` twice with `-q` the same way: one plain set failed on a cut, dropped
the rest of the hook and left the restore undecided, so every automatic save skipped until the
next session change (#2774). A cut in the one-shot's `if-shell -F` test shows no line, but
both sets land and the one-shot goes, so the user is not told of the save, which the saves
picker still lists. The status line (`tui/src/hook/statusline.rs`) carries `-q` on each set of
`@cockpit_ctx_all`, `@panestate_ctx` and `@panestate_rl`, and tests each value again after its
set, so a cut name ends only that set and the retest writes (#747). `put` in
`tui/src/panestate.rs` carries `-q` on every set and unset of a window's, a session's and the
fleet's sums, so a cut name ends only that set and its retest writes the sum. The `-q` also hides
a pane gone before the call: the state's mark, which holds plain keys only, prints that pane's id
empty, and the hook says `tmux has no pane %N` (#810). The sweep hooks' bump of
`@cockpit_sweep_seq` and the layout bumps' of `@cockpit_layout_seq` (`ls_bump`) in
`cockpit.tmux` carry `-q`: a cut name leaves the seq as it was, and the sweep or the delayed
save after it still runs, as its test reads that seq as its own (#2774). An older sweep or save
that holds the same seq runs too, which walks or saves once more. An older save keeps its own
trigger, so after a cut exit bump the layout that lost a pane can be saved as an event save,
which `layout pinned` may offer after a crash. Before the `-q` the cut dropped the exit save,
with the same result. A cut in the hook's `run-shell -C '#{@cockpit_layout_bump}'`, in the
bump's delayed `run-shell`, or in its `if -F` a second later loses that save, as a cut in the
sweep's `run-shell` loses its sweep. The `NO_COLOR` block in `cockpit.tmux` sets each theme slot
twice with `-q`, as the load hint's one-shot sets its mark: a cut name drops one copy and the
other lands, where a plain set left that slot and every later one in colour until the next load
(#2774). The full screen key's two `#{W:...}` texts set each window's `pane-border-status`
twice with `-q` too: a plain set on a cut name dropped the later windows' sets, whose borders
stayed until two more presses. The hook's own part (`own_part_with` in `tui/src/panestate.rs`)
carries `-q` on the relay's agent view mark, on the `@cockpit_fg` unset of a SessionEnd and of a
relay, and on the scrub's note and its take-back (`err_write` and `ERR_UNSET` in
`tui/src/poll.rs`). A cut name there failed the whole call with exit 1: the hook said tmux
refused the call, which it had not, and skipped the states sent on their own. With `-q` a cut
loses that one value, and the next event writes it: the next relay sets the mark or unsets its
`@cockpit_fg` again, the poller's scan drops a SessionEnd's `@cockpit_fg` once the pane runs no
agent (`Tick::scan` in `tui/src/poll/tick.rs`), and the next hook of a pane writes or takes back
the scrub's note. The review-gate plugin's ◆ (`plan` in `tui/src/hook/plugins/review_gate.rs`)
goes first in a Stop's one call, ahead of done: a plain set or unset of `@cockpit_review` on a cut
name ended the call there, so done was never written and the pane read running while the agent
waited. The ◆ now goes twice with `-q`, and one copy lands, and its reason
`@cockpit_review_err` once with `-q`, which the next Stop writes again. The drain's take arm sets
`@cockpit_review_queued` to the drain's copy twice with `-q`, and its release unsets it twice, each
copy in an `if-shell` of its own (#2817): a plain unset on a cut name dropped the rename and the
show, and the hook said the review was lost with its option and buffer still there. The take has no
else arm, so a cut in its test leaves the option and the buffer, and the next Stop drains. A value
of another shape gets a call of its own, which acts only on a test that reads 1 only when whole and
says the option holds such a value: a cut in the old else arm's test unset the option and said the
review was lost with its buffer still there. A SessionEnd (`end_part` in `tui/src/panestate.rs`)
unsets `@cockpit_dir` and `@cockpit_folder` twice with `-q` each,
with a folder record, with a record of no folder, and in the `if-shell` body of no record, which
any SessionEnd finds with `@cockpit_dir_before` unset, a second one too. A plain unset on a cut
name kept the ended claude's folder name and failed the call. One `-q` unset kept the folder
while `@cockpit_cwd` went, so the pane read it as set by hand and the next claude restored it.
`deliver` in `scripts/lib/review-deliver.sh` loads each staged buffer again when the load fails, up
to three loads, as `load-buffer` expands its path `-` as a format and a cut path loads nothing. The
tests of its `if-shell -F`, paste or queue, each end in the server's pid, so a cut
test runs no arm of its own, and the delivery asks up to three times. After a
third cut it refuses with `tmux neither pasted nor queued the review`, and the store keeps the
comments (#2948). A cut in the text of the `run-shell` that starts the delivery (`start_deliver` in
`scripts/lib/review-fleet.sh`) starts nothing, and then the job's shell gives no answer:
`start_deliver` asks up to three times, then says the review was not sent (#2954). `deliver`
unsets a queued review's option twice with `-q` before it deletes that buffer in a paste, and its
check after the paste ends each row and its option line in the server's pid and reads again while
one comes cut, up to three reads. A third cut ends as a check that cannot tell: the message, on the
client whose key ran the review, says the review may already be in the pane or queued for it, to
look there before sending it again, the store keeps the comments, a queued review stays in place,
and the notice says "pasted" only after a whole read. A mark left with no buffer and no staged
buffer, as after cuts on both unsets, cannot be told either (#2774). These stay as they are:
- `defs` in `tui/src/panestate.rs`, the stored formats: the stamp is set last, so after a cut
  the next call sets them all again. With `-q` a cut would leave one of them missing.
- `Poller::release` in `tui/src/poll.rs` and `Tick::apply` in `tui/src/poll/tick.rs`, the
  slot's release and a job's bind: the next claim clears a dead pid, and the next tick compares
  the bind and sets it again.
- `ensure_dirs` in `tui/src/poll.rs`, the stale dir slots' take-back: the next sweep runs it
  again.
- `basket_clear` in `scripts/lib/basket.sh`: a cut keeps the basket, as a cut compare does.
- The move key's block in `cockpit.tmux`, which sets `@cockpit_move_src`,
  `@cockpit_move_pane` and `@cockpit_move_client`: it runs each line alone, so a cut set keeps the
  last move's value, the menu still opens, and a pick moves that older window, or starts its new
  session in that older pane's folder. A fix would need a client in its test, and the cut is rare.
- In `cockpit.tmux`, the keys, the prompts and the load hint: the move menu, the full
  screen key's `@cockpit_fs`, the rename prompts' `@cockpit_rename_to`, the load hint's
  `$lh_hook` and the click's `@cockpit_click_line`. A cut loses one press or prompt, or leaves
  the load hint's one-shot armed, which shows a hint with no save to offer once more at the next
  session change. A key whose command is cut runs nothing and says `cockpit: tmux took
  too long. Press the key again`.
- `register_args` and `cleanup` in `tui/src/push.rs`, a board's wake listing: a cut leaves that
  board on its 1 s tick, or a gone board listed until the next board starts.
- `Theme::load` in `tui/src/theme.rs`: a cut fails the board's one theme read, and it reads the
  roles again without the client's theme, so that board draws dark.

**A busy or paused tmux server cuts the pane listing.**
A cut in a `list-panes` row leaves it without its end, `\037` and the server's pid. The layout
save, its plan and the poller read every pane with one listing (`slot_listing` in
`tui/src/data.rs`) and read a cut listing again up to three times (#2700, #2718). So do the check
of which pane runs a session (`resume::panes` in `tui/src/resume.rs`), behind a restore and the
board's `o`, and the sweep's list of the panes' config dirs. Each acts only on a listing whole in
every row. A session whose running a listing cut at each read leaves untold is resumed nowhere:
`cockpit-tui resume` says `tmux cut the pane listing three times: run it again`, and a restore is
refused with the pane and its claude named first. A sweep whose list of dirs is cut at each read
starts no poller and takes back no slot, and a poller that runs goes on.
Goto's, msg's and the accounts' lists of the panes read the same listing. Cut at each read, goto
writes nothing and shows `cockpit: cannot list the panes: tmux cut the pane listing three times,
press the key again`. `msg who`, `send` and `list` refuse with `cockpit-tui: msg: cannot list the panes
of this tmux server: tmux cut the pane listing three times`. `accounts login`, `start`, `add`
and `switch` copy no trust and say `the board cannot tell whether a claude runs on account
<name>, so no trust was copied: tmux cut the pane listing three times`, and `accounts auto-all`
exits 1 and logs `accounts auto-all <name>: tmux cut the pane listing three times`.
A save cut at each read writes no save. It records `cut: tmux cut the pane listing three times; no
save written`, the timer, when timed saves run, tries it again a minute later, and the doctor's
`layout-save` row warns.
A plan or a restore is refused with `the live read: tmux cut the pane listing three times`.
Cockpit's popups are told apart by a field of the row, not by a `-f` filter: tmux expands a filter
apart from the row, and a cut filter drops the pane's row whole. A newline in a field would split
its row, which reads as cut, so each field that can hold one, a pane option, turns it into a
space.

**A stalled tmux server runs a Stop's drain call late.**
The hook kills a tmux call that takes over 2 s, and tmux may still run a command it read before
the kill. So the review-gate plugin hands a queued review over in two calls (#2817). The take
points `@cockpit_review_queued` at a copy of the buffer named for that Stop, `cockpit-review-N`
then `-drain-` and the hook's pid, and prints it, and deletes nothing. The release deletes the
copy, then unsets the option while it still names the copy. The hook hands the text over only
when tmux answered the release, so a review is handed over once. Each other outcome is one line on
the pane's client, held until a key, and its reason is in `tui.log`:
- `cockpit: your review waits until <pane>'s next turn ends: tmux did not answer in 2 s`: the take
  got no answer. tmux kept the review, under its name or the copy's, and the next Stop hands it
  over. With `COCKPIT_READONLY` set, no call is made, so this line is only in `tui.log`.
  It ends in `tmux cut the claude test <pane> three times` when tmux's 100 ms format limit cut each
  try of the take or the release. tmux kept the review then too, and the next Stop hands it over.
- `cockpit: look into <pane>: your review may be missing. prefix i there shows its folder`: the
  release got no answer, and if tmux runs it late the copy is gone. Or the copy was gone when the
  release came: another Stop handed it over, or the session's end deleted it. The review's comments
  are in `delivered.md` in that folder.
- `cockpit: <pane> didn't get your review. Send it yourself: prefix i there shows its folder`: tmux
  holds no buffer of it, no server runs, tmux could not be reached, or the release failed in words
  other than `unknown buffer`. Its comments are in `delivered.md` too.

A SessionEnd and a SessionStart off delete the copy like the pane's own buffer. A claude that
exits with no SessionEnd while a late take left a copy leaves that buffer until the server exits.

## Keys

**A key says it needs `command-alias[7741]`.**
The number keys, `prefix u`, the move menu, the full screen key, and the board or the review in a
window run their command through that one entry of tmux's `command-alias`. It is there only during
the press, and nothing of it is written to a file. An alias of your own at that number stays as it
is, and the key does nothing but say so. Give yours another number.

## Full screen

**A window shows the wrong border during or after full screen.**
`prefix e` sets each window's border at the press. A window made, or moved into the
session, while full screen is on keeps its border until `prefix e` is pressed twice. A
window moved out of it keeps its border off, in a session that is not in full screen,
until `prefix e` is pressed twice there. cockpit's own `prefix M` does that: it moves the
current window to another session. Leaving full screen unsets every window's own
`pane-border-status`, so a value set by hand on one window goes back to the config's.
