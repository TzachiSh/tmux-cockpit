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

`needs-input` > `error` > `running` > `behind` > `done`

`behind` is a turn that ended while something it started still runs
([Background work](#background-work)). A lower state may not overwrite a higher one. Only work actually resuming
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

Two agents of one session can ask at the same time: the main thread and its subagents, or two subagents. Claude Code
shows one dialog after the other, in an order of its own. So `PermissionRequest` also adds the ask to `@panestate_ask`, the list
of the open ones (#3477), the oldest first: `<agent_id>/<text>/<mark>|` each, with no agent for the main thread, and the text
that `@panestate_msg` shows. The mark is a hash of the call's input, as the payload of a `PermissionRequest` has no id of its
call: two files read at once are both `Read`, and the one that needs no yes must not end the ask of the other. A question and a plan have none, as each of them asks. Agent and text are plain, letters, digits and `-_.+` with the `: ` of `Bash: git`, so no name can split
the list or run as a format. The pane waits until the last one is over. Until then it shows the oldest, and how many more there
are: `Bash: git and 1 more`. The board shows an open question or plan of the main thread first, as you can answer it there.

One function says which asks an event ends, `ends` in `tui/src/panestate.rs`, and tmux takes them out itself, so two hooks at once
lose nothing:

| event | ends |
|-------|------|
| `PostToolUse`, `PostToolUseFailure` | the one ask of that agent with that text and mark |
| `PostToolBatch` | all of its agent's: each call of the batch is over, also one you refused, which fires nothing else |
| `SubagentStop`, a subagent's `StopFailure`, `TeammateIdle`, a `TaskStop` | all of that agent's |
| a session's start or end, `off` | all |

`PreToolUse` and `SubagentStart` end none, as they fire while another call of the batch waits. The end of a turn and a
prompt end asks by whose they are:

| whose | `Stop` | Esc, and with the mod any end of a main turn | a prompt typed in this terminal |
|-------|--------|------|-------------------|
| the main thread | ends it | ends it | ends it |
| an agent or a teammate in the background | ends it when the `Stop` has a whole list without it, as a killed one fires nothing of its own | stays | stays |
| not known | stays | stays | ends it |

An agent is in the background when the main thread's own call or a `Stop` said so. `SubagentStart` does not say who started an
agent, so any other is not known: one that another agent started, which no `Stop` lists, one that got more work later, and one
the turn waits for. An open ask has the keys of its terminal, so a prompt typed there means that none is open.

Claude Code sends prompts of its own through the same hook, each in a frame: another session's message, the report of a helper, the
end of a task. Those end no ask (`began` in `tui/src/hook/event.rs`). A prompt with no frame is typed, or is a turn that begins on its own, so it ends the main thread's. Which
one was typed is known by the mod alone (`prompt.typed`, [mod.md](mod.md)), and not one from a phone or from Slack. Without the mod
every prompt with no frame counts as typed.

- Where an end is missed the `!` stays too long. A prompt you type ends it, but for an agent in the
  background, whose next `Stop` without it does.
- Where a call's input changes with your yes, its ask stays until its batch is over.
- Two calls of one agent with the same input in one batch share their mark, so the end of one takes the ask of the other.
- A prompt from a phone or from Slack that comes while the main thread asks may take its `!` away.
- Without the mod a scheduled task or a `/loop` step that begins while an agent's agent asks takes its `!` away.
- Until `install.sh --hooks` has run after the update that brought `PostToolBatch`, no session fires it. An ask you refuse then
  stays until the turn ends, and one of an agent until that agent's end or a prompt you type.

## Background work

A main turn can end while background work still runs ("Waiting for 3
background agents to finish"). Claude Code wakes the session when a subagent
reports back, a background shell ends or a monitor prints an event, each with a
`UserPromptSubmit` that carries a `<task-notification>` (measured for the shell
and the monitor on Claude Code 2.1.332, #1562). It lists the in-flight work in
the `Stop` payload's `background_tasks`, so the pane-state plugin under
`sub-reconcile` reads that and writes `behind` in place of `done` while an entry
is a `subagent`, `shell`, `monitor` or `workflow` (#1561), or a teammate whose
own turn still runs. `needs-input` and `error` stay. The `Stop` after the last of
them writes `done`.

These do not count:

- A page that Claude published. Claude Code watches it for as long as the session
  lives and lists that as a `monitor`, whose description starts with
  `live updates for artifact` or `presence on artifact`. `WATCHES` in
  `tui/src/hook/subs.rs` has the words.
- A teammate that is idle: it stays in the list for the life of the team. A
  teammate counts from its `SubagentStart` to its `SubagentStop` or `TeammateIdle`.
- A `cloud session`, an `MCP task`, and any type the list does not name.

The pane keeps what still runs in `@cockpit_behind`, with the start of each
([states.md](reference/states.md#what-still-runs)). A start is the moment a hook saw the
task begin, in this turn or an earlier one. For one that no hook saw it
is when cockpit first saw the task, and the time has a `+`, as in `5m+`.

A task that never ends, such as a dev server, keeps the pane in `behind` until
the session ends. The circle and the time of its row count from the end of the agent's last turn, or from newer work, and the board says how long the
task itself has run.

A turn that you end with Esc is no different: with a shell, a teammate or a background subagent left
running, the pane is `behind`.

What a subagent or a teammate does after the lead's turn ended moves the lead to
`behind`, never to `running`: its tool calls fire the lead's hooks too, with an
`agent_id`.

The hook reads every entry, each by its own `type`, with no cap on their number. It reads a
`Stop`'s whole payload, with no byte bound, within 10 s (#743): the list comes after the final
message, which can be any size (#310). A payload cut by the wait before the list ends lists nothing,
and the `Stop` writes `done` (#320). The hook needs no `timeout` on PATH.

The review-gate plugin reads the same list and leaves the `◆` as it is on such a `Stop`: the
`Stop` that ends the last report-back turn sets or clears it (#315). It still hands over a
queued review.

A task stopped from the tasks dialog fires no hook (measured, #1565). For a
background shell and a monitor the poller ends the state instead. At each tick it
reads the end of the pane's transcript, `@cockpit_transcript`, for a
`queue-operation` line that enqueues a `<task-notification>` with
`<status>killed</status>` and the task's id, both in the notification's header,
before its summary: a monitor event's output after it may hold any tag. It
reads the transcript only once it has stood unwritten for 5 s, and not again
while its time and size stay the same. Once every task of the pane has a killed
line, the poller takes them out, writes `done` and starts auto mode's
`account-auto`. The write runs only while the pane is still in `behind`. A task
with a line of another status leaves the pane as it is, and the poller logs it in
`tui.log` once. That `done` runs no review check, as the poller has no hook payload
to run it with, so a finished diff gets its `◆` at the next `Stop`.

Claude Code calls its transcript format internal: it "can break on any
release" (https://code.claude.com/docs/en/sessions). It documents no such line,
and the line was
measured once, on 2.1.358, for a background Bash command and a Monitor
(#1565). A line of another shape names no task, so the pane stays in `behind`
until the next prompt. With `@cockpit_bg_poll off` no poller runs, and such a pane
stays the same way. A stopped background agent fires a `UserPromptSubmit` and a `Stop`
in the same run, which end the state. A workflow was not measured.

## A quiet turn

A turn that runs and writes nothing to its transcript, or to a subagent's, for 12
minutes is quiet. The poller writes the time of the last line in `@cockpit_quiet`
and takes it away with the next one. The state and its sign stay
those of a turn that runs, and the board says `quiet 14m`. A command in the foreground ends after 10 minutes at most, so a turn is not
quiet for one long command alone.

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
  the board, a list of agents, who waits for you first.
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
