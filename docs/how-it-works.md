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
`Stop` that ends the last report-back turn sets or clears it (#315, #2112). The hook needs no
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
pane `running` until the session ends, and `SessionEnd` clears it. A task
stopped from the tasks dialog fires no hook, so the pane stays held until the
next prompt (measured, #1565).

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

## What the binary is not

- **Not a fuzzy filter.** The fzf fleet queue is gone (#253): `prefix r` opens
  the board, a grouped list of agents with their diff stat and branch.
- **Not an actor.** The binary renders and decides. It writes one line,
  `<verb> <pane-id>`, to the file named by `$COCKPIT_ACTION`, and the binding
  runs the existing `tmux-jump` / `tmux-review` script. Every action the user
  takes stays shell but a few (the rule under "Modules" in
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
