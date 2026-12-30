# How it works

What runs where, how a pane's state moves from Claude Code's hooks to tmux, how background work
holds it, why background jobs need a poller, and what the cockpit-tui binary is not.

## What runs where

Claude Code hooks call `scripts/agent-state`. The script does not write the state itself: it
hands the event to the cockpit-tui binary (`cockpit-tui hook`, through `hook_run`), and the
binary writes a per-pane tmux option, `@panestate`, with a state word such as `running`.

Every `@panestate` write goes through cockpit-tui's `tui/src/panestate.rs`: one guarded tmux
call that writes the state, its ask and the window and fleet counts, and wakes every board. The
poller, which runs in the same binary, writes a pane that shows a background job through that
same call ([Background jobs and the poller](#background-jobs-and-the-poller)).

Everything you see is then plain tmux format syntax in `~/.tmux.conf` reading
that option. **A status redraw runs no shell at all.** The option dies with its
pane, so there is no stale state and nothing to garbage collect.

## How a state moves

### State ranking

`needs-input` > `error` > `running` > `done`

A lower state may not overwrite a higher one. Only work actually resuming
(`running`) or an explicit `off` clears them. This exists because `Stop` fires
when a *blocked* turn ends, with the permission prompt still on screen, and
letting that write `done` turned a red "answer me" into a green "finished" on a
timer.

### The ask on a waiting pane

When a pane goes `needs-input`, a second option, `@panestate_msg`, carries the
first 120 characters of the ask itself: Claude's `Notification` hook payload,
not a guess. It clears whenever the pane resumes work or goes idle, and is
left alone by `done` since a done pane has no border alert to read it on.
`PermissionRequest` writes it first, with the tool's name (#1330). The
`permission_prompt` notification that follows about 6 s later leaves that text
in place on a pane still waiting, and writes its own on any other pane.

`PermissionRequest` also keeps the ask's key in `@panestate_ask`:
`<agent_id>/<tool_name>`, with no agent on the main thread (#1403). The agent
id is the whole id or none, by the subagent log's rule for a plain id
([reference/states.md, "Subagent event log"](reference/states.md#subagent-event-log)):
two agents of one long label differ only in the id's last 16 hex digits, so a
cut id could be both agents' key (#1487). The tool name is whole too, up to
128 bytes of `[A-Za-z0-9_-]`: Claude Code builds an MCP tool name,
`mcp__<server>__<tool>`, with no length cut, and its own checks take a tool
name up to 128 bytes. A longer one names no tool (#1489). Other
agents and parallel calls fire tool hooks while an ask waits, and the payload
carries no `tool_use_id` to tie them to it. So while a key is set, a
`PostToolUse` or `PostToolUseFailure` ends the ask only with the same key, a
`PreToolUse` only from the same agent (the next call after an ask the person
refused, which fires no hook of its own), and a `SubagentStart` never. A typed
prompt, `off` and an interrupt end it as before, and the key goes with the
text. With the Claude mod, the end of a main turn ends an ask whose key is the
main thread's (#1332, [docs/mod.md](mod.md)). An ask with no key, from a
`Notification` alone or a `PermissionRequest` that names no tool or an agent
whose id that rule refuses, ends on any `running`, as before. A tool hook of
such an agent ends no ask that has a key. Known limits: two
concurrent calls of the same tool in one agent share a key. A sibling's
`PreToolUse` that lands after the `PermissionRequest` ends the ask. With two
asks waiting the key is the newer one's, so answering that one first ends the
wait while the older one still waits.

## Background work

A main turn can end while background work still runs ("Waiting for 3
background agents to finish"). That `Stop` is a pause: Claude Code wakes the
session when a subagent reports back, a background shell ends or a monitor
prints an event, each with a `UserPromptSubmit` that carries a
`<task-notification>` (measured for the shell and the monitor on Claude Code
2.1.332, #1562), and the `Stop` of the turn after the last of them writes
`done`. Claude Code puts the in-flight work in the `Stop` payload's
`background_tasks`, so the pane-state plugin under `sub-reconcile` reads it and leaves the pane as
it is while any entry has type `subagent`, `shell`, `monitor` or `workflow`
(#1561). A `workflow` holds by the same rule, though no payload of one is
recorded yet. `needs-input` and `error` stay sticky, since nothing is written.
Its review-gate plugin reads the same count and leaves the `◆` as it is on that `Stop`: the
`Stop` that ends the last report-back turn sets or clears it (#315, #2112). It still hands over a
queued review on such a `Stop`. The hook needs no
`timeout` on PATH.

The hook reads every entry, each by its own `type`, with no cap on their number (Q3 of #2112's
S3f). It reads a `Stop`'s whole payload, with no byte bound, within 10 s (#743), as the shell read
its whole line: the list comes after the final message, which can be any size (#310). A payload
cut by the wait before the list ends counts nothing, and the `Stop` writes `done`, as a read that
failed did (#320). Before #2112 the shell counted a type's text anywhere in the list, even inside
an entry's own object. The hook counts each entry's own type alone.

A teammate does not hold the pane: an idle one stays `running` in Claude
Code's task registry for the life of the team, so holding on it would leave a
pane "working" that nothing will wake. A `cloud session` or `MCP task` does
not hold it either, nor does a type the list does not name: no recorded payload
shows them waking the session, and their type strings are not recorded. They
stay out until the owner rules on them (D2 on #1560). The list is
`TYPES` in `tui/src/hook/subs.rs`, the one copy since #2112's S4 moved the `◆` into the hook.

The cost of holding: a task that never ends, such as a dev server, holds the
pane `running` until the session ends, and `SessionEnd` clears it.

A task stopped from the tasks dialog fires no hook (measured, #1565). For a
background shell and a monitor the poller ends the hold instead. A held `Stop`
whose tasks are all shells and monitors records their ids in `@cockpit_bg_ids`.
At each tick the poller reads the end of the pane's transcript,
`@cockpit_transcript`, for a `queue-operation` line that enqueues a
`<task-notification>` with `<status>killed</status>` and the task's id, both in
the notification's header, before its summary: a monitor event's output after it
may hold any tag. The status says the task was killed, not who killed it: a kill
of Claude Code's own, as on low memory, ends the task the same way. The poller
reads the transcript only once it has stood unwritten for 5 s, and not again
while its time and size stay the same. In the measured run Claude Code took the
queued notifications into a turn of its own about 3 s after a stop, and that
turn's prompt and `Stop` set the pane themselves. Once every recorded id has a
killed line, the poller writes what a `Stop` with nothing held writes: `done`,
the count and the ids unset, and then it starts auto mode's `account-auto`. The write runs only
while the pane still holds those ids and is not `done`, `needs-input` or
`error`, so a prompt or a `Stop` that came since keeps the pane as it is. A write
that did not run starts nothing. A turn
that starts with no prompt, at a tool call, a teammate's wake, a main turn's
start with the mod (#2799) or a review the held `Stop` hands over, unsets the
ids too (see [Subagent
count](reference/states.md#subagent-count)). A held id with a line of another
status leaves the pane `running`, and the poller logs it in `tui.log` once.

The poller's `done` runs no review check: the held `Stop` skipped
`tmux-review --delta` (see the `Stop` row in
[states.md](reference/states.md#hooks)), and the poller has no hook payload to
run it with, so a finished diff gets its `◆` at the next `Stop`.

Claude Code calls its transcript format internal: it "can break on any
release" (https://code.claude.com/docs/en/sessions). It documents no such line,
and the line was
measured once, on 2.1.358, for a background Bash command and a Monitor
(#1565). A line of another shape names no task, so the pane stays held until
the next prompt, as before. With `@cockpit_bg_poll off` no poller runs, and
such a pane stays held the same way. After an update, a start replaces a poller
whose board binary was replaced, and the new poller ends such holds
([states.md](reference/states.md#agent-view-and-background-jobs), #2844).
A stopped background agent fires a `UserPromptSubmit` and a `Stop` in the same
run, which clear the pane. A
workflow was not measured. A `Stop` that lists a subagent, a workflow, a task
of a type cockpit does not know or a task with no type records no ids, as that
task may still run once the shells are killed, so such a pane stays held until
the next prompt, as before.

The board softens a `done` that comes while a subagent or teammate still works
in what it draws, not in the state (#454): a lead whose @panestate is `done`
while one of its subagents or teammates is running draws `●` and undimmed,
since its work goes on. The row goes by the
count the badge shows (#1999): the files in the session's `subagents/` folder
that say one runs, or, with no files to read, the hook's `@cockpit_subs`.
@panestate stays `done`, the status bar and `--json` say `done`, and the row's
doing line and age stay the lead's.

There is no running subagent counter, so there is nothing to drift, lock or
reset. Counting `SubagentStart` against `SubagentStop` would drift:
`SubagentStart` also fires on a resumed subagent and on every message an
in-process teammate handles, and `SubagentStop` also fires for Claude Code's
internal agents (prompt suggestions, `/btw`), which never fired a start. The count in
[reference/states.md, "Subagent count"](reference/states.md#subagent-count) is read off each
`Stop`'s list whole, so a wrong one lasts one turn.

## Background jobs and the poller

A pane that shows a background job, in the agent view or by `claude attach`, fires no
hook of its own. The job's turn runs in a worker that has no `TMUX_PANE`. Its process
carries `CLAUDE_CODE_SESSION_KIND=bg`, but its status line run does not see that variable
(#2255). The viewer relays only `agent_needs_input` and
`agent_completed`. A worker's hook touches no tmux: the worker's
parent chain ends at a supervisor shared by every job, so a walk to a pane would
write to whichever viewer started the supervisor. That stays.

Instead the poller (tui/src/poll/tick.rs) reads `claude agents --json --all`, the supported
way to read job state from outside, and writes each pane in process, through
`tui/src/panestate.rs` (#2112). How a job's state maps to a pane's is in
"Agent view and background jobs" in
[reference/states.md](reference/states.md#agent-view-and-background-jobs).

## The agents cache

`claude agents --json` maps an agent's pid to its session id, for panes whose
hooks never set `@cockpit_session`. It takes 170-210 ms, so the board's fetch
never waits on it. A pane with no session asks the cache. The fetch's end starts
the call on a thread of its own, one at a time, under the 2.5 s deadline
that kills its process group. A session the cache holds is served whatever its
age, and asked about again once the answer is 60 s old, so an id that changed
under its pid shows within a minute. The one-shot `--json` and `--rows` have no
later fetch: they ask and wait, under the same deadline and kill. A board that
quits, or is hung up on or signalled, mid-call kills the call's process group.
Until the first answer lands that pane shows what it
shows when the call fails, no session. The next fetch has it. A pid the call
did not list is cached as a negative for 60 s, so it is not asked again. The
call runs only for an agent pid that is neither a known positive nor a fresh
negative.

The answer is kept in memory and in
`${XDG_CACHE_HOME:-~/.cache}/tmux-cockpit/agents.json`, mode 600 in a mode 700
directory, written to a temp file in that directory and renamed over. With no
cache folder (`HOME` and `XDG_CACHE_HOME` both unset or relative) it is kept in
memory only. The file:

```json
{"v":1,"at":1790000000,
 "by_pid":{"4242:81234567":{"session":"<id>","cwd":"/abs/launch/dir","kind":"interactive"}},
 "none":["4300:81234999"]}
```

- `at` is the epoch second of the write. `kind` is `interactive` or `background`.
- A key is `<pid>:<start>`, `start` being field 22 of `/proc/<pid>/stat`, in
  clock ticks. A reused pid has another start, so it never matches.
- `none` holds the negatives, keyed the same way.
- `cwd` is the session's LAUNCH dir, not where it works now. A reader
  prefers the transcript's newest main-thread cwd, as the board does, and uses
  this only when it finds no transcript.
- `at` is when a `claude agents --json` call answered with a JSON array, and
  nothing else moves it: a failed or empty-handed call writes nothing.
- A reader treats the file as absent when `at` is more than 90 s old, `v` is not
  1, it does not parse, it is not a regular file (a FIFO, a symlink) or it is over
  1 MiB. It drops an entry whose session is not 1 to 64 letters, digits and
  dashes. It drops a key whose pid's start differs from the key's.
- While any agent pane lacks `@cockpit_session` the board asks at most once a
  minute, so the file is under 90 s old for as long as it matters. A second board
  starts from a fresh file.

`data::agents::cached(pid)` is the read-only reader (`read_file` takes the path,
proc root and clock, for a test).

## What the binary is not

- **Not a fuzzy filter.** The fzf fleet queue is gone (#253): `prefix r` opens
  the board, a list of agents, who needs you first, with their diff stat and branch.
- **Not an actor.** The binary renders and decides. It writes one line,
  `<verb> <pane-id>`, to the file named by `$COCKPIT_ACTION`, and
  `scripts/cockpit-board` carries it out. [Using the board](board.md) says what each verb
  runs. Every action the user takes stays shell but a few (the rule under "Modules" in
  [tui-code.md](contributing/tui-code.md#modules) names them, and says what the binary writes
  itself).
  Of those, `cockpit-tui layout restore` (#1691) makes the sessions,
  windows and panes of a save, step by step through `data::tmux_write_said`, the one write
  path, so `COCKPIT_READONLY` blocks it too. A restore's report needs each step's own outcome,
  which a line for a script to act on cannot carry ([The restore](layouts.md#the-restore)).
  The hooks' state it changes only in `cockpit-tui hook`, the Claude Code hooks' verbs: it
  writes the subagent log, drops each session's list of written files, which
  `scripts/lib/writes.sh` appends to, and keeps each account's newest reading in `accounts/`
  (#1603). agent-state and agent-context call the verbs through `hook_run`, never a key (#1621).
- **Not a replacement for `prefix i` or `prefix f`.** The board reaches them. It
  does not reimplement them.
