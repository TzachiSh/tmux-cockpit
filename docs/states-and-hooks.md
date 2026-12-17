# States and hooks

## How it works

Claude Code hooks call `scripts/agent-state`, which writes a per-pane tmux
option:

```sh
tmux set-option -p -t "$TMUX_PANE" @panestate running
```

Everything you see is then plain tmux format syntax in `~/.tmux.conf` reading
that option. **A status redraw runs no shell at all.** The option dies with its
pane, so there is no stale state and nothing to garbage collect.

When a pane goes `needs-input`, a second option, `@panestate_msg`, carries the
first 120 characters of the ask itself — Claude's `Notification` hook payload,
not a guess. It clears whenever the pane resumes work or goes idle, and is
left alone by `done` since a done pane has no border alert to read it on.
`PermissionRequest` writes it first, with the tool's name (#1330). The
`permission_prompt` notification that follows about 6 s later leaves that text
in place on a pane still waiting, and writes its own on any other pane.

`PermissionRequest` also keeps the ask's key in `@panestate_ask`:
`<agent_id>/<tool_name>`, with no agent on the main thread (#1403). The agent
id is the whole id or none, by the subagent log's rule for a plain id (below):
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

### State ranking

`needs-input` > `error` > `running` > `done`

A lower state may not overwrite a higher one. Only work actually resuming
(`running`) or an explicit `off` clears them. This exists because `Stop` fires
when a *blocked* turn ends — with the permission prompt still on screen — and
letting that write `done` turned a red "answer me" into a green "finished" on a
timer.

## Hooks

| hook | state |
|------|-------|
| `SessionStart` | `session` — saves the payload's `session_id` as `@cockpit_session` and `transcript_path` as `@cockpit_transcript` (see [Session identity](#session-identity)). In a tmux pane its pane-state plugin also writes `off` with the pane's own part, the review marks and both counts dropped, when the payload's `source` is `startup`, `resume` or `clear`: a resumed pane must not inherit old state, and `compact` and `fork` keep it (#157, #2112). `install.sh --hooks` strips the retired `off` line under this event |
| `SessionStart` (2nd) | injects `skills/unslop/SKILL.md` as context (through `jq`): the writing rules every agent on the box follows, with no per-machine paste |
| `UserPromptSubmit` | `session` — the same save, so `/clear` and `--resume` (a new `session_id`) are followed from the first prompt. In a tmux pane its pane-state plugin also writes `running`, after it unsets `@cockpit_bg` (see [Subagent count](#subagent-count), #2112) |
| `CwdChanged` | `session` — saves the payload's `new_cwd` as `@cockpit_dir`, so the board shows the repo the agent `cd`'d into (see [Working tree](#working-tree)) |
| `PermissionRequest` | `needs-input` — cockpit-tui's hook writes the ask and the state, with the pane's own part, in one tmux call. `@panestate_msg` names the tool, the whole name up to 128 bytes (#1489); for `Bash` only the command's program, `Bash: git`, never its arguments or paths (#1330). The program is the first word with its path dropped, and only when that whole word is letters, digits and `._/+-`: anything else, `FOO=1 git` included, reads plain `Bash` (#1334). `@panestate_ask` keeps the ask's key (#1403, see above) |
| `PostToolUse` | `post-tool` — cockpit-tui's hook: its pane-state plugin writes `running` with the pane's own part; over an ask with a key, only the asking agent's call of the asked tool (#1403). On `Edit`, `MultiEdit`, `Write` and `NotebookEdit` its writes plugin adds the file to the session's list, which scopes the `◆` in a shared checkout ([review.md](review.md#review-the-agents-changes), #1658), and a Write past the hook's 256 KB input bound still names its file, which comes before the content. On `TaskStop` its subagent-log plugin records the stopped agent in the subagent log, since a TaskStop mid-turn fires no `SubagentStop` for a plain agent (see [Subagent event log](#subagent-event-log), #2112). `install.sh --hooks` strips the retired `running` and `sub-taskstop` lines |
| `PostToolUseFailure` | `error` — cockpit-tui's hook: its pane-state plugin writes `running` with the pane's own part, as for `PostToolUse`: a tool's failure is not the turn's (#1331). So a routine non-zero Bash exit as a turn's last tool call ends the turn `done`, and an approved command that fails answers its ask (#1341). `StopFailure` runs the same `agent-state error`, and the payload's `hook_event_name` tells the two apart; a payload that names neither is the verb's error, said on the hook's client (#2112). Not when `is_interrupt` is true: a tool stopped with Esc writes nothing (#1330). The payload is read up to the hook's 256 KB and 2 s, where agent-state read 4 KB: an `is_interrupt` past that bound, behind a large `tool_input`, is not seen, and the pane goes `running` (#1334). Over an ask with a key it ends the ask only as `PostToolUse` does (#1403) |
| `SubagentStart` | `sub-start` — appends the event to the session's subagent log (see [Subagent event log](#subagent-event-log)). In a tmux pane its pane-state plugin also writes `running`, but never over an ask with a key: an Agent call beside the ask fires it while the ask waits (#1403, #2112) |
| `SubagentStop` | `sub-stop` — the same log; no pane state (see [Deliberately unwired](#deliberately-unwired)) |
| `TeammateIdle` | `sub-idle` — the subagent log, and the pane-state plugin's wake: a teammate idling wakes its lead with no hook of its own; `done` → `running`, sticky states and a pending `◆` kept (#2112) |
| `PreToolUse` | `pre-tool` — cockpit-tui's hook marks the pane busy as a tool begins, with the pane's own part; over an ask with a key, only from the agent that asked (#1403, #2112). `install.sh --hooks` strips the retired `running` line under this event |
| `Stop` | `sub-reconcile` — in a tmux pane its pane-state plugin writes `done`, with the pane's own part and auto mode's `account-auto` (#1604), unless the payload's `background_tasks` lists a subagent, shell, monitor or workflow: then no state changes (see [Background work](#background-work)). Either way `@cockpit_subs` takes the subagent count and `@cockpit_bg` the count of all four (see [Subagent count](#subagent-count), #2112). It also writes the payload's `background_tasks`, the set still in flight, to the session's `.live` file beside the subagent log; an agent the log had running that is not in it has ended. In a tmux pane the `session` plugin also saves the payload's `session_id` alone as `@cockpit_session` (see [Session identity](#session-identity), #2112). Before `review-gate`: `--hooks` re-appends review-gate's entry on every run, so an entry after it would swap places each time |
| `Stop` (2nd) | `review-gate` — flags `◆` when the finished diff is unreviewed, and leaves it as it is on a `Stop` paused on background work (see [Background work](#background-work)); hands a queued review to the agent at this turn boundary (`additionalContext` on stdout, once); caps a `/goal` rewake chain at `@cockpit_rewake_cap` and honours `review-gate --concede` (see [A goal that will not be met](#a-goal-that-will-not-be-met)) |
| `StopFailure` | `error` — a turn killed by an API error fires this, **not** `Stop`; unwired, it left a bright "working" marker forever. cockpit-tui's hook writes `error` with the pane's own part, and in the same tmux call auto mode's `account-auto` for the pane, with `limit` when the payload's `error` is `rate_limit` (#1604, #2112). The only hook that leaves `error`: a failed tool is `running` (#1331). A subagent's failed API call fires it on the parent session too, and that payload names the subagent's `agent_id` (read from Claude Code 2.1.335's code, not from a run): a payload that names an agent writes nothing (#1704). An older Claude Code sends no `agent_id` there, and a helper query of Claude Code's sends none either, as far as its code shows (unconfirmed, #2042), so both still read as the turn's |
| `Notification` | `notify` — cockpit-tui's hook writes `needs-input` for a `permission_prompt` or `elicitation_dialog` with the message's text (a `permission_prompt` keeps the text a `PermissionRequest` left on a pane already waiting, #1330), and clears the state at `idle_prompt`, unless the pane is `done`, `needs-input` or `error` or a task holds it (#1561); with no type, the payload's text decides (#157). Each with the pane's own part (#2112). The agent view's relayed `agent_needs_input` and `agent_completed` mark the pane as the view's unless `@cockpit_bg_poll` is `off`, `agent_needs_input` writes `needs-input` with its text and no own part, and the hook then starts the poller for its config dir (#174, #2112) |
| `WorktreeCreate` | `worktree-create` — `claude --worktree <name>` and `EnterWorktree` put the tree under `~/.cache/cockpit-wt/<name>` on branch `<name>` (branched from the launch checkout's HEAD; an existing branch is checked out), so the session's cwd is the tree it works in and every cockpit read describes that tree. One namespace for every repo on the machine; subagents with `isolation: worktree` land there too, with their slug branches. Not with `--worktree --tmux` together, which skips the hook |
| `WorktreeRemove` | `worktree-remove` — when claude means to remove a tree the hook above made (remove on `ExitWorktree`, verified on 2.1.246; a subagent finishing clean, per the docs), a clean tree on a merged branch goes, tree and branch; a dirty tree or unmerged commits stay, which is claude's own rule for the trees it makes itself. `claude -p` never cleans up worktrees, so a subagent run under `-p` leaves its tree and slug branch behind; `git worktree remove` plus `git branch -d` |
| `SessionEnd` | `sub-end` — drops the session's subagent log and its list of written files ([review.md](review.md#review-the-agents-changes), #1658), and sweeps the logs, lists and trace files unwritten for 7 days. In a tmux pane its pane-state plugin ends the session, with the pane's own part: `off`, the review marks and both counts dropped, `@cockpit_fg` unset. Unless the reason is `clear` or `resume`, it also clears `@cockpit_cwd` and the account mod's bill, and puts `@cockpit_dir` back to the value the session found at its start, with its name in `@cockpit_folder` (see [Working tree](#working-tree), #323, #2118). A payload that names no event is a `SessionEnd`'s, and one that names another event is the verb's error (#320, #2119). `install.sh --hooks` strips the retired `agent-state off` line under every event (#2112) |

cockpit-tui's typed hook verbs (`session`, `pre-tool`, `post-tool`, `needs-input`, `error`,
`notify` and the `sub-*` verbs) take no argument and read their pane from `TMUX_PANE` when it is
a pane id (`%N`), since tmux's `-t` also takes a session name. `agent-state session` alone takes
an optional `%N` that replaces it. Out of a tmux pane (`TMUX` unset or `TMUX_PANE` no `%N`), a
verb reads no option, writes nothing on tmux, and still writes its files. A verb for one event
reads a payload that names no event as that event's. A payload that names another event is exit
1, with `cockpit-tui: hook: the payload's hook_event_name is <got>, not <want>` on stderr, and
nothing is written. `session` (three events) and `error` (two) pick the event by the payload's
name. A payload that names none of theirs, or no event at all, is exit 1. `notify` routes a
Notification by the payload's top-level `notification_type`, read as a whole JSON string, so a
type nested in an object does not count. A payload with no type, or an empty one, goes by its
text: `waiting for your input` reads idle, else `needs your permission` reads needs-input, and
any other text writes nothing. A needs-input's text is the message's raw JSON text up to its
first quote, cleaned and capped as an ask's text is, and an empty one unsets the old text.

**The pane's own part.** The hook's state call for its own pane carries the pane's own part: the
agent view's mark unset, `@cockpit_fg` set when unset (the job marks unset) and refreshed with
each state change, the config dir from `CLAUDE_CONFIG_DIR` in `@cockpit_cfg` with
`@cockpit_cfg_any`, the scrub's note in `@cockpit_poll_err`, and `@cockpit_cfg_unseen`. For a
dir with a control character, or one that is not UTF-8, `@cockpit_cfg` is unset and
`@cockpit_poll_err` says `a config dir with a control character is not used: its pane is polled
on the default dir`. A SessionEnd's own part unsets `@cockpit_fg` instead.
It goes with UserPromptSubmit, SubagentStart,
PreToolUse, PostToolUse and its failure, PermissionRequest, StopFailure, a Stop's done,
SessionStart's off, SessionEnd and a Notification's needs-input or idle. TeammateIdle's wake, a
held Stop and a request write none of it, and the agent view's relay writes the view part.

The pane-state plugin plans a state only when the pane answers for itself in the dispatcher's
read (`#{pane_id}` first). A pane that is gone gets no write, and the verb exits 0. A call tmux
refuses, or does not answer within 2 s, fails the verb with exit 1 and `cockpit-tui: hook: tmux
refused the call: <tmux's words>` on stderr, which `hook_run` shows. The session plugin's
writes fail the same way, after the files and the trace line are written.

An `agent-state` line with no word, or with a word that is no verb of it such as `done`, `off`
or `wake`, does nothing at hook time: it exits 0 once it has loaded `lib/fmt.sh` and before its
other libs and the launch gate, says nothing, calls no tmux and writes nothing. A line a release
retired (`agent-state running`, `done` or `off` under any event, `wake` under TeammateIdle,
`sub-taskstop` under PostToolUse) is named by `install.sh --check`'s hooks row and the config
load's hooks hint, with the fix `install.sh --hooks`, also for a file that holds only retired
lines. The hint names a missing event first, and retired lines only when no event is missing.

`hook_run` (`scripts/lib/tui.sh`) never execs the binary. It drops the binary's stdout,
reads its stderr, and returns 0 on exit 0, 4 on exit 4 (a nested claude, shown nowhere) and 1
on anything else, and every caller exits 0. In tmux, each other exit shows on the hook's
client as `tmux-cockpit: cockpit-tui hook <verb> <msg>`, with `<msg>` one of:

- exit 3 from a binary that meets `TUI_MIN`: `exited 3; <TUI_ABI_MSG>`
- an exit above 128 that `kill -l` names: `exited <rc>, signal <n> (SIG<NAME>): <first
  stderr line>`
- an exit 2 that `tui_stale` reads as an older board's: `exited 2; <TUI_BUILD_MSG>`
- any other exit: `exited <rc>: <first stderr line>`, or `exited <rc>` with no stderr, its
  control characters made spaces
- a binary `tui_state` refuses: `exited <rc>; <tui_refusal line>`, with `--version` asked
  once a run

The verbs say a lib that fails to load through `hook_fault` (#2053). The `sub-*` verbs, `session`,
`pre-tool`, `post-tool`, `needs-input`, `error` and `notify` say it for `lib/tui.sh` and
`lib/hook.sh`, and a hook on its own pane for `lib/tui.sh`. The sweep says it for `lib/tui.sh`, and the sweep
still exits with its own status. The sweep runs on each window or pane change, and the pane check
on every hook, so the message comes back each time until the install is fixed, as
`hook_run`'s does. `hook_fault`'s tmux call waits at most 2 s, cockpit-tui's `TMUX_WAIT`, so a server
that does not answer holds the hook no longer for its fault than for its own calls. With no
`timeout` on PATH it shows nothing, as the load hint names that (#2154, #2395). Some loads stay unsaid.
`lib/fmt.sh` holds `hook_fault`, with `lib/bound.sh`, which it loads for that bound, and
`cockpit.tmux`'s own load stops on it. A `Stop`'s, unsaid while agent-state's `done` failed open
to `done` on it (#320), is said since `sub-reconcile` took that state over (#2112). The tool
calls' loads, unsaid while agent-state's running wrote their state (#2051), are said since
`pre-tool` and `post-tool` took it over (#2112). The scrub note's `lib/hook.sh` runs on each
state agent-state writes on its own pane, such as `off`, and a broken `lib/hook.sh` is said by `sub-reconcile` at each turn's
end. `review-gate` shows a ◆ it cannot update through `hook_fault` too, held until a key.

In a pane, `review-gate` and `agent-context`, the status line, say a lib that fails to load the
same way (#2055). A `Stop` with no pane says it on stderr instead, as below, while
`agent-state`'s `load_fault` still shows it on a client whenever `TMUX` is set. A `Stop` that
cannot load `lib/xdg.sh` or `lib/hook.sh` exits at once and does nothing, and one that cannot load
`lib/tui.sh` hands over no queued review and leaves the ◆ as it was.
`agent-context` says it for `lib/hook.sh` and `lib/tui.sh`, and then draws no status line. The
text goes to the client, never to stdout, which is the hook's JSON or the status line. Until the
install is fixed, each fault comes back: `review-gate`'s on each `Stop` and `agent-context`'s on
each render. The fault loads `lib/fmt.sh` itself, so a fault without it stays unsaid.
A `Stop` with no pane that cannot load `lib/xdg.sh` or `lib/hook.sh` has no client to show it
on. That is an agent-view worker's `Stop`, one run under tmux from no pane, or one outside tmux
(#2255). It writes one line to stderr and exits 1, with or without `lib/fmt.sh`. Claude Code
takes that as a non-blocking error: the agent still stops, and the hook's "hook failed" notice
shows the line. Exit 0 would hide it, and exit 2 would block the stop.
`review-gate --concede` is the agent's own call: it keeps its stderr line and exits 1.

A hook that runs outside tmux, with no `TMUX`, shows a fault on no tmux client (#2069). A fault
matters only to a pane cockpit tracks, and such a hook has none and no client, while a bare
`tmux` would show it on the default server's client. Claude Code shows no stderr of a hook that
exits 0, so the fault stays unsaid, apart from `review-gate`'s lib fault above. Under Claude
Code's env scrub `TMUX` stays, since the scrub's state read asks the server through it (#1622),
so a hook in tmux still shows its fault.

A `Stop` hook does not fire on a user interrupt (Esc), so a review queued for an
interrupted agent waits for the end of that agent's next turn — nothing hands it
over earlier, `prefix r` included.

`@panestate` stays `running` after Esc for the same reason (#1332). The board,
`--json` and `--rows` show such a pane idle once its transcript's newest turn row is
the interrupt marker, without writing to tmux; needs-input, error and done stay the
hooks', and a pane bound to a job keeps the poller's state (#1330 A3, docs/tui.md).

Esc on a permission prompt fires no `Stop` either, and the idle `off` is
refused on `needs-input`, so the ▲ stayed until the next prompt. With the
Claude mod, that turn's end clears an ask whose key is the main thread's. An
ask with another agent's key or none stays (#1332, [docs/mod.md](mod.md)).
Without the mod the ▲ still stays until the next prompt.

## Context fill and usage: the statusLine

`scripts/agent-context` is a Claude Code `statusLine` shim: fed the statusline
JSON on stdin, it records the pane's context-window fill as a percent in
`@panestate_ctx` and prints a minimal `<model> · ctx NN%` line. It never blocks
or errors at the agent — an unparseable payload, a missing `jq`, or a writer
that stalls is a silent no-op within a bounded read, the same contract
`agent-state` holds for hooks.

It also records the 5-hour and weekly allowance from the payload's `rate_limits`
in `@panestate_rl`, which the board draws on the tile (docs/tui.md, `allow`,
#1600). The value is `<minute>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`: the
minute it was read, then each window's used share in whole percent rounded up, from
0 to 100, and its `resets_at`, all times in epoch seconds. A window the payload lacks is `-_-`.
Claude Code sends `rate_limits` only after the session's first answer, and only on some
plans. The status line page says it "appears only for claude.ai Pro, Max, and Ultra
subscribers, or behind a Claude apps gateway that sets a spend limit for you"
(https://code.claude.com/docs/en/statusline, "Fields that may be absent"). The shim reads its
`five_hour` and `seven_day` windows, not the gateway's `spend_limit`. A payload that carries a
context figure and neither window unsets the option. The minute is part of the value, so
figures that stay the same are written once a minute at most.

It also writes the session's name to `@cockpit_title`, the title the board's tiles, the
status line and the pane border show for the pane (#2091). The name is the payload's
`session_name`, which the status line page gives as "Session name. Uses the custom name set
with the `--name` flag or `/rename` when one exists, otherwise the AI-generated session
title. The default display name, such as `my-app-3f`, doesn't populate this field. Absent
when the session has neither a custom name nor an AI-generated title"
(https://code.claude.com/docs/en/statusline, "Available data"). A payload with no name unsets the
option. The shim's one `jq` run drops each code point below 32 from the name, a newline among
them, and keeps 120. A name that ends in `;` is written whole (#1908). The read rides in the
shim's one tmux call, with a context figure or without one: a run whose name the pane holds makes
that one call, and a new name or a name gone adds one more, its set or its unset. A payload with
no context figure yet, as early in a session, still writes the name and draws no status line.

No cockpit hook names a session, so the title is Claude Code's own: the name given with
`--name` or `/rename`, else the title Claude Code generates from the first prompt
(https://code.claude.com/docs/en/sessions, "Name your sessions"). A session that cockpit's hook
titled with `sessionTitle` (#2365, since removed) keeps that name until the user runs `/rename`.

The page says when the name can change on the pane: "Your script runs once when a session starts,
including when you resume one", then again when a new assistant message arrives, when `/compact`
finishes and on its other triggers, and "Claude Code debounces updates at 300ms" ("When the status
line updates"). `/rename` is not in that list, so by the page a new name shows at the next
assistant message. The board reads the option at its next tick. A run on Claude Code 2.1.337
(#2091) showed more: `/clear` runs the command 0.04 s after its new session starts, which
unsets an AI-generated title at once, and a name a hook sets with `sessionTitle` reaches
`session_name` before the reply. A `/rename` in the middle of a session was not run.

Three limits follow. A pane whose status line is the user's own gets a title from cockpit only if
that status line runs `scripts/agent-context`, which `install.sh --check` cannot tell from its
command (#2430). One that does not keeps a title written there before the upgrade until the pane
closes or an accounts switch restarts it. `install.sh --hooks --wrap-statusline` runs cockpit's
status line before the user's own, and such a pane then gets its title (#2115). A Claude Code
that sends no `session_name` shows no title.
The page gives no version for the field, and the earliest line of the changelog
(https://code.claude.com/docs/en/changelog) that names it is 2.1.111's. A `claude -p` runs its hooks
and no status line, so a pane that runs only `claude -p` gets no title. #2091's run saw this with
one started from a shell.

A reading that moved is also kept for the pane's account (#1603), in
`tmux-cockpit/accounts/<name>` under the state folder, through `cockpit-tui hook acct-note`.
The account is the one the board names for the pane, from `@cockpit_cfg` and the config
folders the accounts are (docs/configuration.md, "Accounts"). With a single account the tile names
none, but the reading is still kept under it, so the accounts picker shows it. A pane on no account
keeps nothing there. Nor does any pane while `accounts/` is a link, another user's folder or one
open to others (`store::own_leaf`, #1921).

Claude Code runs one `statusLine`, so `install.sh --hooks` sets cockpit's (the
`statusLine` key of `examples/claude-hooks.json`) only in a `settings.json` that has
none. One that is there stays, and the run says so. Only `scripts/agent-context`
writes the usage reading and the title, so a status line of your own writes them only if it runs
that script. `install.sh --hooks --wrap-statusline` makes it do so: `agent-context --pass` runs
first and hands the payload on to your command's stdin (#2115, [install.md](install.md)).
`install.sh --check` warns on a folder with no `statusLine` or with one of your own that is not
wrapped, and `--hooks --remove` takes cockpit's out again, or the wrap (#1813). Once wired,
both example configs show a `◔NN%` warning on a window's tab once its active
pane crosses 80% fill, ahead of the compaction that would otherwise land
unannounced.

## Which commands count as an agent

One option, read by every format:

```tmux
set -g @cockpit_agents "^(claude|codex|aider|cursor|opencode|gemini|crush)$"
```

`cockpit.tmux` sets that default if you have not, so there is nothing to do
unless you run a CLI it does not know — then set your own **before** the
`run-shell` line and everything follows.

Under the hood the formats match a derived **glob list**
(`@cockpit_agents_glob`, `|claude|codex|…|`), not the regex: tmux recompiles a
`#{m/r:}` regex on every evaluation — measured at 32–36 µs per test, 25 tests
per config — and switching to glob matching cut the whole status redraw by
2–3×, with byte-identical rendering. A simple `^(a|b|c)$` value converts
automatically; anything fancier gets a message asking you to set
`@cockpit_agents_glob` yourself rather than being silently ignored. The one
semantic difference: a `pane_current_command` containing a literal `*` would
false-match under glob — no real process name does. Every match is `#{m/i:}`,
so an entry matches the command in any case (#508).

Do not set either option to the empty string. tmux treats an empty pattern as
matching every command, which would paint every pane in the session as an
agent.

## Stale state

Hooks cannot fire if an agent is killed or crashes, so `@panestate` can outlive
the agent it describes. The formats therefore only believe it while the pane is
actually running one:

```tmux
#{m/r:^(claude|codex|aider|cursor|opencode|gemini|crush)$,#{pane_current_command}}
```

Other projects solve this by polling the process tree from a background daemon.
tmux already knows the foreground command, so this costs nothing.

The review state is per-pane for the same reason. `@cockpit_review`
(`pending` or `sent`), `@cockpit_review_spool`, `@cockpit_title` and
`@cockpit_session` are all pane options, so a killed pane takes them with it
and no `◆` can outlive the agent it counted. An agent that merely exits leaves
its pane behind, so the `SessionEnd` hook clears the two review ones itself:
a queued review nobody can drain, or a pending mark on a pane with no agent in
it, would otherwise keep counting toward `◆N` forever.

A Stop whose `tmux-review --delta` cannot tell leaves the `◆` as it was and says why in
the pane option `@cockpit_review_err`, as the poller does in `@cockpit_poll_err`
([Agent view and background jobs](#agent-view-and-background-jobs)): `the diff cannot be
read` (exit 2: the diff, the pane's work dir or its repo), `tmux-review cannot load`
(exit 3), `tui_refusal`'s line (exit 5: no board that runs, or one below `TUI_MIN`, #2146),
or `tmux-review cannot run (exit N)` (4 with no state folder, 126, 127 or a
signal). With such a board the `◆` no longer follows the pane's tree from `@cockpit_dir` or
its cwd: it stays as it was, and the reason is said once. A Stop whose payload
`review-gate` cannot read, past its 2 s bound, with `head` failing or with no `timeout` on PATH,
cannot tell a paused Stop from a finished one: it leaves the `◆` too, with `the Stop payload
cannot be read` (#315), and `: no timeout on PATH` after it in that last case (#2154). A message
on the status line says it once per new reason, and the next Stop that reads the diff unsets the
option (#960). Nothing is written while the reason stays the same.

## Deliberately unwired

`TaskCompleted`, `PreCompact`, and `SubagentStop` as a *state* hook.

`SubagentStop -> running` looked harmless but cleared a failed subagent's `error`,
so a run that failed finished **green**. That was while a failed tool set `error`.
Since #1331 a failed tool is `running`, and only a failed turn (`StopFailure`) is
`error`, but the hook would still clear a sticky state for nothing: the next
`PostToolUse` restores `running` anyway. `TaskCompleted` fires
mid-turn per task-list item and flashed green while the agent kept working;
`Stop` already covers every turn end.

`TeammateIdle` IS wired, to `agent-state sub-idle`, whose pane-state plugin
writes the wake (#2112). A teammate going idle posts an
idle notification to its lead, and that message wakes an idle lead with no
hook of its own, so the lead's pane sat on green `done` (and `◆ done` in the
fleet) until its first tool call, 6 s on a live team. The wake flips `done` (or
no state) to `running` and leaves a blocked or errored lead exactly as it is.
It writes none of the pane's own part, such as `@cockpit_fg`: the lead's next
tool call's hook does. A state call tmux refuses or does not answer is shown on
the client, as `hook_run` shows any failed hook verb.
Measured with in-process teammates (the default); in split-pane team mode the
hook lands on the teammate's own pane, so an idle teammate may read `running`
until its next turn.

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
`review-gate` reads the same list by the same types (`subs_count` in
`scripts/lib/hook.sh`) and leaves the `◆` as it is on that `Stop`: the `Stop`
that ends the last report-back turn sets or clears it (#315). With no `timeout` on PATH
`review-gate` reads no payload and leaves the `◆` with that reason (#2154). The hook needs none.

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
`TYPES` in `tui/src/hook/subs.rs`, and review-gate's copy is `subs_count` in `scripts/lib/hook.sh`,
until #2112's S4. A row holds the two equal on every recorded `Stop`.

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
internal agents (prompt suggestions, `/btw`), which never fired a start. The
count below is read off each `Stop`'s list whole, so a wrong one lasts one turn.

## Subagent count

At every `Stop` in a pane, the pane-state plugin writes `@cockpit_subs`, the number of
`background_tasks` entries of type `subagent`, read as the hold above reads them. At 0 the option is unset. It is written whether or not the
pane's state changes, so a sticky `needs-input` pane still takes it.

- **Cleared** by the pane-state plugin's `off` at `SessionStart` (`startup`, `resume` or
  `clear`, as a new process runs no subagent) and by its end at `SessionEnd`, under `sub-end`.
- **Not cleared** at `UserPromptSubmit`. A background subagent reporting back
  fires one while the others still run, and so does a prompt you type while
  they run. It is not cleared at the idle notification either, because the lead
  idles while its subagents work.
- `compact` keeps it: compaction does not stop a subagent, and the next `Stop`
  rewrites the count.

Beside it the same `Stop` writes `@cockpit_bg`, the number of entries that
hold the pane (see [Background work](#background-work)): subagents, shells,
monitors and workflows, counted together. It lives from a `Stop` to the
next prompt: rewritten whole at every `Stop`, unset at 0, and unset at
`UserPromptSubmit`, a typed prompt or a task's wake, since every turn opens
with one and the `Stop` that ends the turn writes it again. `SessionStart`
and `SessionEnd` clear it too, and the idle notification keeps it. A turn cut
with Esc fires no `Stop`, so nothing writes the count again after that
prompt. Its one reader is the idle notification (`idle_prompt`): while
`@cockpit_bg` is set it leaves the pane as it is, where it would otherwise go
idle. Claude Code sends that notification 60 s after a `Stop` while a shell
still runs (measured), and the shell's end wakes the session after it. Since the count
takes subagents too, a pane that background subagents hold stays `running`
through the idle notification as well; before #1561 it went idle after 60 s.

The known cost: a prompt typed while a shell still runs, then Esc, leaves no
count, so the idle notification sends the pane idle while the shell runs on,
and the shell's end wakes the session and turns it `running` again. That is
how such a pane behaved before #1561. It shows less than is true, never a pane
stuck on `running`.

The bar's fleet summary, `#{E:@cockpit_fleet}`, ends with `✦N`, the sum over
every agent pane, in the running colour. It is empty at 0 and hidden in touch
mode. tmux has no sum over panes, so the format repeats a mark N times per pane
(`#{R:x,N}`) and counts the marks (`#{n:}`). Touch mode belongs to a client, so
its test is stored escaped and runs when the bar draws. The count is refreshed
beside every write of `@cockpit_subs`, since a `Stop` that holds the pane or
meets a sticky state runs no sums of its own. The sweep drops a killed pane's
count. The mark is `✦` in every glyph tier, like `▲ ✕ ◆`.

The board's subagent tree reads Claude Code's own files, not the hooks:
`<session>/subagents/agent-<id>.meta.json` and `agent-<id>.jsonl`, beside
`@cockpit_transcript` (`<sid>.jsonl` -> `<sid>/subagents/`, used when it still
resolves to a file in the projects tree), else beside the transcript the board
reads for `@cockpit_session`. `data::subagents` caches each file on (mtime,
length), and a pane with no such dir costs one failed `opendir`.

| field | from |
|-------|------|
| `ty`, `desc` | `agentType`, `description`, cleaned by `pick::clean`: a tab is a space, and control, bidi, line separator and paragraph separator characters are dropped (#1887) |
| `kind` | `isFork: true` is a fork; a `teamName` is a teammate; else a subagent |
| `state` | `stoppedByUser: true` is stopped, even when the newest assistant row is an API error (the user's action wins). Else a TaskStop the [hook log](#subagent-event-log) recorded after the agent's last `start` is stopped, and so is an agent the log has running (a `start` its newest event) that the newest Stop's in-flight set leaves out. Else, when the hook log has the agent, its newest event: `start` is running, but `end-unknown` when its transcript has not been written for 15 minutes (an agent waiting on a permission prompt or a long tool call reads so too); `stop` is done (failed when the newest assistant row is an API error), but idle for a teammate; `idle` is idle. Else (no log, no `start` in its tail, or a `finished: true` written at or after the last `start`): for a finished agent, failed when the newest assistant row is an API error, done otherwise; for any other, `end-unknown` after the same 15 quiet minutes, else running. Finished is `finished: true` |
| `started` | the first transcript row's `timestamp` |
| `active_at` | the newest of the newest transcript row's `timestamp` (else the transcript's mtime) and the agent's last hook event. The age of an idle or end-unknown agent. Not part of the hash |
| `finished_at` | none while running, idle or end-unknown, and for a finished agent with no transcript. Else the `timestamp` of the newest transcript row that has one, else the transcript's mtime. Rows win: a copy or restore moves the mtime, not the rows. A stopped agent takes the later of that and the meta file's mtime (the write that set `stoppedByUser`), since a stop during a long tool call comes after the newest row; with no transcript it is the meta file's mtime alone. On a live session the two agree to the second. Not part of the hash |
| `tokens` | the newest usage row's input, output and cache tokens summed, the figure Claude Code reports as `totalTokens`, not a sum over turns |

Claude Code 2.1.317 sets `finished` when a task leaves `running`, for success and
failure alike, so a failed run that left no API error row reads as done.

Badge semantics (owner decision, #336; the board draws them, #313):

- The board badge counts running and failed subagents only. Done never counts, and
  stopped is not a failure, so it does not count as failed either.
- A failed subagent clears from the badge at the agent's next prompt.
- The tree folds done subagents into one "✓ N done" row. Basis: Claude Code's own UI
  drops finished rows, and `subagents/` keeps every run for the session's life
  (`cleanupPeriodDays`).

## Subagent event log

`SubagentStart`, `SubagentStop`, `TeammateIdle` and `SessionEnd` also run
`agent-state sub-start|sub-stop|sub-idle|sub-end` (#361), which hand the payload to
`cockpit-tui hook` (#1621). They set no pane state but `sub-idle`'s wake (see
[Deliberately unwired](#deliberately-unwired), #2112). They call no tmux but `hook_run`'s
error, under the env scrub one read of the server's environment, and in a tmux pane
cockpit-tui's one read of `@cockpit_trace` and the plugin switches (#2119) and `sub-idle`'s
state call. Each appends one line to
`$XDG_STATE_HOME/tmux-cockpit/subs/<session_id>.log` (`~/.local/state` if not absolute),
`<epoch>\t<event>\t<agent_id>`
with the event `start`, `stop` or `idle`. `sub-end` deletes the session's log and any log
unwritten for 7 days, and the same for the `.live` file below. With
`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the hooks see no `XDG_STATE_HOME` and take it from the
tmux server's global environment, the folder a board started in that server reads (#1622). When
no server answers they write nothing. A payload whose `hook_event_name`
names another event than its verb's makes any `sub-*` verb write
nothing, and `hook_run` shows why on each call in tmux (#2119).
A `sub-*` verb whose plugin fails, panics or plans a write beyond its grant exits 0 and prints
nothing: its trace line is the fault's one record. A call appends one JSON line to
`$XDG_STATE_HOME/tmux-cockpit/trace/<session_id>.jsonl`, by `contracts/trace-line.schema.json`,
as `@cockpit_trace` asks: by default for a call with such a fault, with `on` for every call, with
`off` never, so with `off` a fault leaves no sign (docs/configuration.md, Hook trace). The line
holds the event, the session, each plugin
with its time, folders and switch, and the fault's kind, never its text (#2119). In a tmux pane, a
`sub-*` verb whose server does not answer that read writes nothing, with the scrub off too. A
trace file past 1 MiB moves to its name with `.1` added, and `sub-end` deletes the trace files
unwritten for 7 days. With `@cockpit_plugin_subagent-log` `off` or `observe` the log is not
written (docs/configuration.md, Plugin switches).

Two more rows say how an agent ended (#403), from `PostToolUse` on `TaskStop` (`post-tool`'s
subagent-log plugin, #2112), and a file beside the log from `Stop` (`sub-reconcile`):

| row | written when |
|-----|--------------|
| `<epoch>\tkill\t<agent_id>` | the model's TaskStop of a plain agent (`task_type` `local_agent`): `tool_response.task_id` is the agent id |
| `<epoch>\tkill-tm\t<name>\t<description>` | a TaskStop of a teammate (`in_process_teammate`; a shell's or any other task's TaskStop writes nothing): its `task_id` is a task id no file holds, so the row keeps `tool_input.task_id` (the name the model gave, when plain) and `tool_response.command` (the description) |

| file | written when |
|------|--------------|
| `<session_id>.live`: one line, `<epoch>\t<id>,<id>...\t<description>...` | every `Stop`, replacing the last: the payload's `background_tasks`, subagents by agent id, teammates by description (their id is a task id too); shells are left out |

A description is the JSON string's body as the payload has it, escapes kept, so it holds no
tab, newline or raw quote. One with a control byte is dropped, and so is one longer than Claude
Code sends whole: 1000 UTF-16 units, as JavaScript counts them, each escape one (#1466). A
longer one arrives cut, with `… [+N chars]` after it, and matches no teammate's meta file.

- **Why both.** Claude Code 2.1.318 fires no `SubagentStop` when TaskStop ends a plain
  background agent mid-turn (anthropics/claude-code#92716); for a teammate it does, but that
  stop reads as a turn's end. `PostToolUse` on TaskStop sees every stop the model makes, live.
  A stop from the UI (the tasks dialog, Esc) is no tool call: only the next `Stop`'s set shows
  it, when the parent's turn ends (anthropics/claude-code#100201).
- **Only `Stop`'s set.** `SubagentStop` carries `background_tasks` too, but lists the agent that
  is stopping as running.
- **All or nothing.** A `background_tasks` array that does not parse whole (a nested array or
  object in an entry included), one past 64 KB or 256 entries, or an entry with a bad id or
  description writes no set: a short set would end agents that live. So does an entry whose
  `type` is neither `subagent` nor `teammate` nor one of the non-agent labels the hooks
  reference lists, `shell`, `monitor`, `workflow`, `cloud session` and `MCP task`, which are
  skipped (#423): a type a Claude Code update renames, or the raw discriminant it falls back
  to, would otherwise drop its agents from the set and end them all. The set is a part of the
  array, so its 64 KB bounds the set too, and the board reads a `.live` file up to that
  figure (#1472). With no new set the last one stands, and `end-unknown` covers the gap.
  Such a `Stop` appends `<epoch>\tbail\t<why>` to the log instead (#407), which the board skips.
  `<why>` is one word: `array` (no whole array: no key, a payload cut short, or an array inside an
  entry), `nested` (an object inside an entry, or bytes between entries), `bound`, `type`, `id` or
  `desc`. Claude Code 2.1.331 sends the key on every `Stop`, `[]` when nothing is in flight, so a
  `Stop` without it bails too.
- **A file, not rows (#423).** Only the newest set is ever read, and as log rows a busy lead's
  sets, up to 3.9 KB each, pushed the older events out of the reader's tail: an idle
  teammate's `stop` fell out, and it read `end-unknown`. The hook writes the set to a temp file
  in the same dir and renames it over `<session_id>.live`, so a reader sees the old set or the
  new one, never half of one. `sub-end` deletes it with the log.
- **Undocumented shape.** The TaskStop payload's `tool_response` is not documented; a change to
  it drops the `kill` rows, and `end-unknown` covers the gap again.

- **Append-only.** One write under `PIPE_BUF` is atomic, so hooks firing side by side lose
  nothing, and a reader takes the newest line per `agent_id`. It is not a counter: `SubagentStart`
  also fires for a resumed subagent and for every message an in-process teammate handles, and
  `SubagentStop` for every turn a teammate ends (#317).
- **What an event says.** The newest event is what the agent did last. A teammate's `stop` ends
  a turn, not the agent, so by itself it cannot tell an idle teammate from an ended one; a
  `kill-tm` row can.
- **Stop lines with no start.** `SubagentStop` with the matcher `""` also fires for Claude
  Code's own internal agents (prompt suggestions, `/btw` side questions), whose `agent_type`
  is empty and which have no `SubagentStart`. A `stop` for an id that never had a `start` is
  one of those: the reader ignores it.
- **A missing log is missing data.** `SessionEnd` also fires on `/clear` and on an interactive
  `/resume`, which deletes the log of the session left behind, so the reader treats a missing
  log as "no hook data", never as "no subagents". So is a log in a folder the store refuses, a
  link, another user's or one open to others (`store::present_dir`, #1921): the hook writes
  nothing there.
- **Safe to run anywhere.** Only a plain id (`[A-Za-z0-9_-]`, 1 to 81 bytes, the longest agent
  id Claude Code 2.1.331 builds) is written; a malformed or missing id drops the event. The
  dir is made 0700, and one found that is a link, another user's or open to others gets no
  write (`store::own_leaf`, #1921), and the board puts the first such folder on its footer,
  once per run (`hook::refused_dir`). The log is 0600 whatever the umask, a symlink in the
  way is never followed, the payload is read up to the close of its JSON value, on one line or
  pretty-printed (#2340), for 2 s and 256 KB at most, a `Stop`'s for 10 s with no byte bound
(#310, #743), and the hook always exits 0. A
  `cockpit-tui` that cannot run the verb (missing, or older than the scripts) writes nothing,
  and the hook says so on the client on each call in tmux.
- **Install.** The entries come with `install.sh --hooks`; an update needs it rerun
  (the TaskStop row and `sub-reconcile` came with #403), and `install.sh --check`'s `hooks` row warns
  when any is missing. It names, sorted, each event of examples/claude-hooks.json that lacks one of
  its (event, command) pairs ("none for: Stop", "re-run install.sh --hooks"), and a checkout
  without that file, or with one that is not a sound hooks file, is a fail row that names it. A
  sound one has events that are lists of entries, each entry's hooks a list of hooks with a
  command, and one hook at least, in its first JSON value. It counts a hook as cockpit's only when
  its command is one of this plugin's scripts at cockpit's root, the shipped path or the
  checkout's, or the unslop skill's `jq` line there, as `--uninstall --hooks` takes them out
  (`mine` in scripts/lib/claudedir.sh, #1740), and compares a command at either root as the same
  (`unroot`). Matchers are not compared, and only the shapes Claude Code runs hold a hook: an event
  a list of entries, and an entry's hooks a list of objects. A lookalike elsewhere does not count.
  A settings.json that jq cannot read, with no JSON or not yours to open, is a fail `hooks` row
  that names it, and a missing one holds no hooks (#2031). One that does not hold one JSON value,
  an empty file or two values in a row, is a fail row in `hooks` and in `statusline` that says so
  (#2035). A load of the plugin runs the same read
  where that config dir is there, and its hint names what lacks, or no `jq`, when no other load
  hint holds the slot (#1740). It reads no account folder (`~/.claude-<name>`). `--hooks` adds the
  `sub-reconcile` entry beside your own `Stop` hooks, never in place of them. Each of the six is an
  entry of its own, as every other event's handler is, so an upgrade over master's `--hooks` adds
  them beside the old entries and duplicates nothing. The doctor's `reconcile` row warns when a
  session's newest `Stop` bailed: a `bail` row newer than the session's `.live` set, or one with no
  set at all (#407). It reads the dir the hooks write: with `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on,
  the tmux server's `XDG_STATE_HOME`, whatever its own says (#1622). The check sees the scrub only
  when the shell that runs `install.sh` sets it. It reads through `cockpit-tui subs reconcile`,
  which holds `subs/` to the store's private-folder rule: a refused folder warns with the store's
  line and is not read (#1946).

The reader (`data::subagents`) reads the log once per session, from its last 64 KB, and the
`.live` file, each cached on (mtime, len) like every other file; a missing or malformed `.live`
is no set: `<sid>` is the name of the `subagents/` dir's parent. A log or `.live` it cannot
read is no hook data too, and the board's footer names the first one (#1954). So does a
`subagents/` folder it cannot list and a meta file it cannot look up, open or read, and
`accounts switch` refuses a pane with any of them (#1984). So does a meta file that is no meta, a
FIFO or a folder, one over 64 KB or text that is not a JSON object, and a transcript it cannot
look up or that is not a regular file (#2026). A `@cockpit_subs` that is set and is
not a count, such as `x` or `-1`, counts 0 and is named the same way, with the pane and the value,
and `accounts switch` refuses that pane even when its files alone would decide (#2029).
Per agent the newest event decides, as the `state` row says, and `stoppedByUser` still wins.
A `stop` or `idle` counts only after a `start` of the same agent (Claude Code's internal agents
send a stop with no start), so an agent whose `start` fell out of the tail has no record and
the meta file decides. `end-unknown` is a started agent that no one has written for 15 minutes:
an agent ended in a way no row recorded. It is never running, and not a failure. A teammate's
stop is idle, not done: alone it cannot tell an idle teammate from an ended one. A
`finished: true` newer than the last `start` beats it (an API error fires StopFailure, not
SubagentStop); an older one is a resume, and the `start` wins. Seen on 2.1.318 (#387): a
resume (SendMessage to a finished subagent) rewrites the meta without `finished` in the second
of its `start`, and sets `finished: true` again when it ends, so no meta says finished while a
resume runs.

A `kill` row ends its agent as stopped until a later `start` (a resume) of it; the `stop` a
teammate's TaskStop also fires does not undo it. A `kill-tm` row is mapped to a teammate by
name when its name is some teammate's `name` in the meta files, else by description when
exactly one teammate has it (two alike stay unknown), and counts only after that teammate's
last `start` in the tail. The `.live` set ends, as stopped, every agent whose newest event is
a `start` (a resume included) from an earlier second than the set's, that wrote no transcript
row after it, and that is in it neither by id nor (a teammate) by description. It cannot tell killed from finished, so a
`finished: true` meta newer than the `start` still decides. A teammate whose meta file holds no
description is never ended by the set, which cannot name it: Claude Code 2.1.332 writes none for
an empty or whitespace-only Agent description, and the set then lists a text cut from the prompt
(#1474). `end-unknown` is left for an agent
none of these reaches: a UI stop before the parent's next `Stop`, or a box without the hooks.
An idle teammate is left alone: no payload has yet shown whether `background_tasks` lists a
teammate between turns, so its absence proves nothing. An agent with no record that never
finished ages into `end-unknown` the same way, so a teammate ended before the hooks were
installed does not read as running for good.

## A goal that will not be met

Claude Code's `/goal` is a Stop hook: after every turn an evaluator reads the
transcript and, unless it judges the condition met, sends the agent back in.
There is no cap, and the agent has no way to give up; the only exits are the
evaluator's own "impossible" verdict, which it is told to grant only after
confirming that itself, and your `/goal clear`. An agent that hit a permission
it will not route around ends its turn, is told the goal is unmet, ends it
again, and the pane sits on `running` until you notice (issue #52).

`review-gate` takes two things off that loop, per turn. Each Stop the goal hook
causes carries `stop_hook_active:true`; the hook counts those per pane and at
`@cockpit_rewake_cap` (`set -g @cockpit_rewake_cap 10` is the default, `0`
disables) ends the turn with `continue:false`, which Claude Code honours ahead
of the goal hook's block (2.1.246: the Stop handler returns on a hook's
`preventContinuation` before it looks at any blocking error). And the agent
can concede:

    review-gate --concede "push denied by the permission classifier; needs you"

ends its next turn with that line as the stop reason, whatever the count.
Review-gate's Stop names the concession file with its own copy of cockpit-tui's key, held
equal by a tests/run.sh row, and makes `review/` 0700 when it creates it.
`review-gate --concede` refuses with exit 1 and the line
`review-gate --concede: <why>; nothing recorded`
when `lib/tui.sh` or `lib/hook.sh` cannot load, when the env scrub is on and no tmux server
answers for the state folder, and when the board is one the plugin refuses or older than the
plugin. `cockpit-tui concede`'s own refusals pass through as
`cockpit-tui concede: <why>; nothing recorded`, exit 1. Both
the count and the concession are keyed on the pane *and* its tmux server, so a
private `tmux -L` socket cannot fire either on the live server's same-numbered
pane; files under the older pane-only names are ignored, and the
`rm -rf ~/.local/state/tmux-cockpit/review` purge above clears them. Re-run
`install.sh` after upgrading: the `cockpit-concede` skill is a symlink, and a box
installed before it has none. That skill tells the agent when to concede. The
goal itself stays set either way, since only Claude Code can clear it: your
next prompt resumes it, `/goal clear` ends it.

`review-gate --concede` hands the line to `cockpit-tui concede`, which names the file by the
same key as the Stop (#2112). So it needs the board: a board that is missing, too old or has no
`concede` gets the fix on stderr and records nothing, as does a call out of a tmux pane, one with
no line, no state folder, or a `review/` that is a link, another user's or open to others (the
store's private-folder rule, `store::own_leaf`). Each says why on stderr and exits 1. The line
is cut to its first 400 characters.

The count and the read of a concession do not need cockpit-tui. `review-gate` asks
cockpit-tui's `launch` first (#1992), and a nested `claude -p`'s Stop runs neither. When the board cannot answer (missing, too old or on
another hook ABI), or its walk cannot read a process, `hook_run` shows that on each such Stop in
tmux, and the count and the concession still run. Only the drain, the ◆ and the session id wait for
a Stop whose launch answers. A nested `claude -p` whose walk faults is then taken for the pane's
own: its Stop counts toward the cap, or resets the count with `stop_hook_active:false`, and reads a
concession.

## Agent view and background jobs

A pane that shows a background job, in the agent view or by `claude attach`, fires no
hook of its own. The job's turn runs in a worker that has no `TMUX_PANE`. Its process
carries `CLAUDE_CODE_SESSION_KIND=bg`, but its status line run does not see that variable
(#2255). The viewer relays only `agent_needs_input` and
`agent_completed`. A worker's hook touches no tmux, and exits 0 unless `review-gate` cannot load
its libs (above): the worker's
parent chain ends at a supervisor shared by every job, so a walk to a pane would
write to whichever viewer started the supervisor. That stays.

Instead the poller (tui/src/poll/tick.rs) reads `claude agents --json --all`, the supported
way to read job state from outside, and writes each pane in process, through
`tui/src/panestate.rs` (#2112). A job's
`state` maps `blocked` to `needs-input` (the ask is `<name> needs you`), `failed` to
`error`, `working` to `running`, `done` to `done`; anything else is idle.

**The worker's wake (#2255).** A job's start, each of its prompts and each turn's end run the
`wake` plugin in its worker, with no tmux call: out of a pane the hook reads no option.
`SessionStart` and `UserPromptSubmit` run it through `agent-state session` (#2112), and `Stop`
through `sub-reconcile`. The plugin pokes each poller's FIFO in `tmux-cockpit/wake/` under the
worker's state folder (docs/tui.md, "The poller's wake"), so the poller reads the job at once and
not at its next tick.

- Every claude runs the hook, in tmux or not: one cockpit-tui process at each `SessionStart`,
  `UserPromptSubmit` and `CwdChanged`, as at each `Stop`. A poke writes only to a FIFO a
  running poller made, so with no poller it writes nothing.
- A poke that fails is the call's error, but in a worker it shows nowhere, as with every
  `sub-*` verb there: `hook_run` shows a fault only in tmux, and agent-state exits 0.
- A pane's `SessionStart`, prompt and `Stop` poke too. Each costs one more poller tick in that
  250 ms window: one `tmux list-panes` and the screen read. The `claude agents --json` read
  runs only when the panes changed or a bound pane waits.
- With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, a worker's wake is not measured.
- A worker whose `XDG_STATE_HOME` differs from the tmux server's pokes a folder no poller
  waits on, and nothing detects it. A worker can't learn the server's folder without tmux, so
  detecting it would need the guess already ruled out, and the tick still reads the job.

**The job marker (#2255).** A worker's status line carries its job: `scripts/agent-context`
prints the `·` as an OSC 8 link to `cockpit-job:<session_id>`, only for an id that is
`[A-Za-z0-9_-]{1,64}` whole (`scripts/lib/job.sh`). agent-context takes a run for a
worker's when `CLAUDE_JOB_DIR` is set and `TMUX_PANE` is not. A spike on Claude Code 2.1.340
(#2255) found `CLAUDE_JOB_DIR` set, with `TMUX_PANE` unset, in the status line run of a
`claude --bg` job, of one shown by `claude attach`, of one sent from agent view and of a
spare, and unset in a pane's session, in a session outside tmux and in one under tmux with
`TMUX_PANE` unset. A pane on a tmux server started from a worker's shell inherits
`CLAUDE_JOB_DIR`, so a run with a pane is a pane session's. A run that is not a worker's
prints no marker, and one with no pane prints nothing, as before. The
pane that shows the job draws that line, and `capture-pane -p -e` gives the link back. Each tick
the poller reads every claude pane's screen in one tmux call and takes the last marker on it.
A pane with a marker binds the job whose `sessionId` it names, and nothing else binds: a
pane's title never does. A tick whose read fails binds and unbinds nothing, and says so in
`@cockpit_poll_err` while a pane waits on it. Claude
Code draws the link only for a terminal it thinks takes hyperlinks: spike 7518814753 kept it
with `TERM_PROGRAM` and `COLORTERM` style variables or `FORCE_HYPERLINK=1`, and lost it with
`TERM=tmux-256color` alone. For a pane whose terminal variables are bare, set
`FORCE_HYPERLINK=1` in its environment. A wrapped status line writes the marker too (#2115);
for one wrapped by cockpit-tui-v0.8.5-rc.3, put your command back, then rerun
`install.sh --hooks --wrap-statusline` (docs/install.md).

**The retry.** `claude attach` draws the marker about 250 ms after its title changes, and a
re-layout hides it for about 450 ms. So a claude pane with no marker that is bound, or whose
title changed since the last tick, is scanned again at 50, 100, 200, 400 and 800 ms in the same
tick, unless it carries `@cockpit_fg` or shows agent view's own list. The bind is applied from
the last scan.

**The bind rule (#448).** A pane is bound to job J only when both of these hold:

1. `pane_current_command` is `claude`, in any case (`Claude` and `CLAUDE` too, as the
   agents glob matches since #508), or the native install's version-shaped title such as
   `2.1.318`: a leading digit, then only digits, dots and underscores, with two or more
   dots or underscores (#761). This is `claude_cmd` in tui/src/basket.rs. A version
   title is an agent whatever `@cockpit_agents_glob` says, as on the board, so its
   foreground and agent-view marks stay. A plain `claude` pane must also be in the
   agents glob: with a glob that leaves claude out it is no agent and is never bound
   (#774). A shell after Ctrl+Z or `kill -9` keeps the viewer's last screen and is
   never bound.
2. Its screen shows a job marker, and exactly one `kind == "background"` row with an `id`
   and a name carries the `sessionId` it names. Done rows count, interactive sessions do not.

A bound pane shows J's state, and carries `@cockpit_job` (the id), `@cockpit_job_name`
(the name) and `@cockpit_job_session` (J's `sessionId`, the marker's, so `[A-Za-z0-9_-]{1,64}`
whole, since the board builds a path from it). The viewer fires no hook, so
the pane has no `@cockpit_session`; the board reads J's session in its place and shows J's
transcript: its work dir, branch, doing line and subagents (#448). The state stays the
poller's: the transcript never sets it on a bound pane. The board draws the name,
`→ <name>`, in place of the pane's title, and the info screen and `--json` carry it
(#460). All three are cleared, with `@cockpit_job_state` (what the poller last wrote), as
soon as the rule stops holding: the marker changed or went, the pane left `claude`, or claude
no longer lists J. The state is taken back only if `@panestate` still holds what the poller
wrote, and never on a pane a foreground session owns. A pane marked `@cockpit_agentview`
that is not bound shows the worst state of all background jobs (blocked, then failed,
working, done), as before. An unmarked pane that is not bound is not the poller's.

**A foreground session is never bound.** A hook of a pane's own session (one with
`TMUX_PANE`) sets `@cockpit_fg` on the pane and clears any bind the pane had. Its own status
line prints no marker, so nothing binds it, whatever its title says. The poller reads
`@cockpit_fg` only as set or unset: such a pane is not scanned again for a marker, and keeps
the state its hooks write when a bind ends. The hook writes the epoch second of the
session's last state change, and nothing reads that value. A session sent to the background
with the left arrow stays in the same process with no `SessionEnd`. Its worker's status
line, with the job's marker, is the pane's from then on, so the pane binds to its own job and
the poller drops the mark. `/bg` instead ends the foreground process, so `SessionEnd` fires,
and its `sub-end` removes the mark, as do the agent view's relayed notification and
the poller once the pane stops running an agent.

**Start and stop.** One poller runs per server, its pid in `@cockpit_poll_pid`. It
starts from `agent-state sweep`: the config load runs one, and so does every window or
pane change (`window-linked`, `pane-exited`, `session-closed` and the rest), after the
debounce, so a burst starts one. An agent-view notification starts it too. A start is a
compare-and-set on the slot, so a second one exits. It stays for as long as the server
does and leaves when the server goes. It does not leave when no job exists, because
nothing a job does can start it again, and an agent that begins a viewer in a shell
fires no window event. `@cockpit_bg_poll` is the seconds between its ticks, 10 when
unset. An empty, invalid or `0` value, or one past 2^64 - 1, is 10. `@cockpit_bg_poll off`
never starts it, and neither does a sweep or notification run with `COCKPIT_NO_AUTOSTART`
set, the switch for tests and probes
(docs/testing.md, #1111). No foreground hook starts it, so a plain `Stop` costs what it did.
The default poller also runs the timed layout save every `@cockpit_layout_interval` minutes
(docs/tui.md, "Layout saves"), from the same one tmux read a tick.

**One poller per config dir.** A pane's hooks run with the `CLAUDE_CONFIG_DIR` its `claude`
uses, so each hook records it on the pane as `@cockpit_cfg`, and a pane on another dir is
polled against that dir's agents by a poller of its own, in `@cockpit_poll_pid_<cksum>` beside
`@cockpit_poll_dir_<cksum>`. The dir is compared as `claude` got it, never normalised or
resolved: two spellings of one dir give two pollers, which is harmless. A dir that ends in `;`
is recorded whole; one with a control character in it, a byte 0x00-0x1F or 0x7F in any locale,
cannot be: its pane is left on the default dir, and the default poller polls it, which
`@cockpit_poll_err` says. The hook also marks that pane `@cockpit_cfg_unseen bad`, so the board
names no account for it (#1601). A dir that is not UTF-8 cannot be recorded either: cockpit-tui's
hook refuses it as it refuses a control character, and the pane is marked the same way
(`tui/src/panestate.rs`, `Own::from_env`, #2401). A UTF-8 locale's wider control class, which adds
C1 and U+2028/U+2029, does not count: since #2404 a dir holding one of them is recorded and polled
in any locale, where under a UTF-8 locale it was not. A relayed agent notification starts that
poller if none runs (#685). A dir's poller leaves after three ticks with none of its panes, and
a sweep takes back the slot of one that is gone. A start whose run-shell tmux refuses takes
back the dir option it published, unless a poller claimed the slot meanwhile (#2421). Two dirs
on one cksum never share a slot: the second starts none, and says so in `@cockpit_poll_err`.
With no `CLAUDE_CONFIG_DIR` anywhere nothing changes: one poller, `@cockpit_poll_pid`, the same
number of tmux calls. One thing does: a pane whose hook saw no `CLAUDE_CONFIG_DIR` is polled
against the default dir, never the tmux server's own value, which is what that pane's `claude`
reads (#194).

**Claude Code's env scrub hides the dirs.** With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on (`1`,
`true`, `yes` or `on`, in any case), Claude Code removes `CLAUDE_CONFIG_DIR` and the XDG
folders, `XDG_STATE_HOME` among them, from the environment its hooks get
([env-vars](https://code.claude.com/docs/en/env-vars), "What the subprocess environment scrub
removes", and the measurement in #1438). The hooks then see no dir. A pane on a custom dir is
read as using the default dir: the default poller polls it, and its transcript path is refused
(see [Session identity](#session-identity)). The hooks take `XDG_STATE_HOME` from the tmux
server's global environment instead (#1622), so they keep their state where a board and a review
popup started in that server keep theirs. With none there they use `~/.local/state`, as that
board does: the scrub leaves `HOME`, and the hooks and the server run as one user. A session's
own `XDG_STATE_HOME` (`set-environment` without `-g`) is not read, since a board may start in
any session. When no server answers they keep none, and `review-gate --concede` says so and
records nothing.
`tmux-review` takes the folder the same way, so a review an agent asks for with `--request`
keeps its base where the Stop's ◆ check reads it, and with no server answering it exits 4.
A hook that sees the scrub on and no dir says so in `@cockpit_poll_err`, but only when that
holds nothing else, so it replaces no other message.
Since that option is global, a later hook in any pane that sees the scrub off, or sees a dir,
takes the message back. It takes back only that message (#1429). A hook that sees the scrub on
and no dir also marks its pane, `@cockpit_cfg_unseen 1`, in the same call, and a hook in that
pane that sees the scrub off or a dir takes the mark back: the board then shows `?` for the
pane's account, since its dir is not known to be the default (#1601). Claude Code also turns
the scrub on under GitHub Actions unless it is `0`, `false`, `no` or `off`, and the hook
says nothing there. To keep a custom dir, set
`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB=0` or leave it unset.

Each tick is two tmux reads (the interval option and `list-panes -a`) and a wait on the
poller's wake (below), a few milliseconds. `claude agents`, about 0.3 s,
runs only when it can matter:

- a marked agent view or a bound pane is waiting for a state;
- a `claude` pane, or a job marker on one, shows that the last read did not see: a new viewer,
  or a job's first marker. A pane that closed, or whose marker went, binds nothing new, so it is
  not read for (#2273). A read nobody waits on that fails is tried once per such change, not
  every tick.

A box with no background job, or with `claude` panes whose markers do not change, pays those
reads, one `capture-pane` call when it has `claude` panes, and nothing else. The read is
the poller's own (tui/src/poll/tick.rs): it runs `claude agents --json --all` under a
5 s deadline and applies the bind rule, so the poller needs no `jq` and no `timeout` (#2255). A
read nobody waits on that cannot run, with no `claude` on the server's PATH, says nothing; one a
marked pane waits on is said once in `@cockpit_poll_err`. `install.sh --check` warns with it on
its `poller` row while it is set, and points here (#1738).

**What `@cockpit_poll_err` holds.** One message at a time, from these writers:

- `no claude on PATH`: a read a pane waits on (the list above) found no `claude` on the tmux
  server's PATH. The poller also says it once in a message.
- `claude agents failed`: `claude agents --json --all` failed or ran past 5 s, on a read a pane
  waits on. The poller also says it once in a message.
- `claude agents gave unreadable json`: its output was not a list the poller could read. The
  poller also says it once in a message.
- `tmux could not read the claude panes' screens`: the one `capture-pane` call that reads the
  job markers failed while a pane waited on it (#2255). That tick binds and unbinds nothing, and the
  next good read takes it back. The poller also says it once in a message.
- `tmux was slow to answer the poller`: a tick's `list-panes` gave no answer in 2 s
  (`TMUX_WAIT`, #2364) while a pane waited on it at the last good scan (#2372). That tick
  ends, and the poller keeps its slot and lists again at its next tick or poke. The next good
  tick takes it back. The poller also says it once in a message.
- `tmux did not give the poller a pane's ask`: the read of what a needs-input pane's
  `@panestate_msg` holds failed, so the poller wrote the state but not the ask (#2112). The next
  good read takes it back. The poller also says it once in a message, and gives tmux's words on
  stderr.
- `tmux did not give the poller its interval`: the read of `@cockpit_bg_poll`,
  `@cockpit_layout_interval` and the last save's record failed at a poller's start, which then
  does not start, or gave no answer in 2 s (`TMUX_WAIT`) in a tick, which reads it first (#2377).
  That tick ends, runs no timed save, and the poller reads it again after a 1 s retry delay. No
  guessed interval runs. The next good tick takes it back. A tick's read that tmux refuses ends
  the poller, as when its server goes, and the next start says it. The poller also says it once in
  a message, and gives tmux's words on stderr.
- `no wake FIFO for the poller in the state folder`: a poller could not make its wake (below):
  no state folder, or the FIFO could not be made or opened. It does not start, and says so once
  in a message (#2255).
- `tmux gave the poller no server pid`: the wake's read of the server's pid, which names its
  FIFO, failed: tmux said no, or gave no answer in 2 s (`TMUX_WAIT`, #2364). The poller does not
  start, says so once in a message, and gives tmux's words on stderr.
- `cockpit-tui could not claim the slot for the poller`: a tmux read in the poller's claim
  failed, or the hook that starts the poller found no cockpit-tui at its path, or one with no
  `poll`, or one that gave no answer in time (#2255). Run `make tui` for the binary case. The
  poller does not start and says so once in a message. A failed tmux read also gives tmux's words
  on stderr.
- `tmux did not give the poller @cockpit_poll_err`: a poller's first read, of this option, failed
  (#2356). A poller that does not know what the option holds cannot take its message on, so it
  does not start. It says so in a message each time, as it cannot tell that the option holds it
  already, and gives tmux's words on stderr. `cockpit-tui poll --once` stops the same way.
- `tmux gave the poller no panes`: a tick's `list-panes` failed, other than giving no answer in
  2 s, or listed no pane (#2356). The poller ends, as it did before #2356, now says so once in a
  message and gives the failure on stderr: tmux's words, how tmux exited, or that tmux is not
  reachable. When the tmux server is gone, nothing is written.
- `config dirs share a poller key: <n>`: two config dirs give one cksum, so the second gets no
  poller (above). A poller refused at its start writes it, and so does a hook that would start one.
- `a config dir with a control character is not used: ...`: a hook saw such a dir and left its
  pane on the default dir (above).
- `with CLAUDE_CODE_SUBPROCESS_ENV_SCRUB on the hooks see no CLAUDE_CONFIG_DIR ...`: the scrub
  hid the dirs from a hook (above).

**What clears it.** Each message goes when its cause does, taken back by the code that sees the
cause end, and only while the option holds that exact text, so no writer takes back another's
(#1978):

- A read error goes at the next good read of a poller that holds it, the one that said it or one
  that started while it was set and took it on so as not to say it again, and when that poller
  leaves while the slot is still its own (#2009). A poller whose read still fails puts its read
  error back, not said again, at its next failing tick if the slot is empty then, and never over
  another writer's message (#1997). So a read error whose cause lasts comes back at the next
  failing tick when another poller takes the same text back, by a good read or by leaving, a dir
  poller that took on the default poller's at its start among them. One left by a poller killed
  with no release stays until a poller started later takes it on and reads well. A read error
  is said only while a pane waits on a read, a marked agent view or a bound pane, so it also
  goes at the first tick where none waits, whether that tick reads or not (#2272). One whose
  cause lasts is said again when a pane waits once more.
- `no wake FIFO for the poller in the state folder`, `tmux gave the poller no server pid`,
  `cockpit-tui could not claim the slot for the poller`, `tmux did not give the poller
  @cockpit_poll_err` and `tmux gave the poller no panes` stay when their poller leaves. The next
  poller takes any of them on at its start, and takes it back once it has its own slot and wake.
  A poller whose claim or wake fails the same way puts that text back, not said again. One whose
  read of this option or whose tick fails again writes its text and says it again.
- `a step of the poller gave no state` and `cockpit-tui could not read the jobs`, which only a
  poller before #2255 wrote, stay: no poller now writes either, so none takes them back.
- `config dirs share a poller key: <n>` goes when the dir poller that holds key `<n>` leaves, as
  the refused dir may then take the slot. A refused poller keeps the one it wrote.
- The control character's message goes at the first sweep that finds no pane marked
  `@cockpit_cfg_unseen bad`, and the scrub's at the first that finds none marked `1`. The mark
  names its cause, so a pane marked for one cause no longer keeps the other's message (#1996). A
  sweep runs at the plugin's load, and when a window is linked or unlinked, a pane exits or is
  killed, or a session closes. The take-back reads every pane's mark in its own server command,
  so a hook that marks a pane meanwhile keeps its message. A hook that takes its own pane's mark
  back leaves the message to that sweep. The scrub message also goes when a later hook in any
  pane sees the scrub off or a dir (above).

Each also goes when the server ends, or by hand with `tmux set -gu @cockpit_poll_err`. A read error
whose cause lasts comes back at its poller's next failing tick.

**The wake.** The poller waits on a FIFO of its own, `<server pid>.<key or 0>` in
`tmux-cockpit/wake` in the state folder, with its tick as the timeout (#2255). `cockpit-tui
poke` writes one byte to each FIFO there, and tmux runs it from `[11]` hooks on
`pane-title-changed`, `after-split-window`, `after-new-window`, `pane-exited`,
`window-layout-changed` and `after-resize-pane`. A poke wakes the poller, which waits 250 ms
for the rest of a burst, reads what came in meanwhile, and runs one tick: at most four ticks a
second, however many pokes. A poller removes its FIFO on every exit, signals included, and one
starting removes a FIFO of its own name and any whose server pid is not running. A poller that
cannot make its FIFO does not start, rather than read on its tick alone, and says so in
`@cockpit_poll_err` (above).

Lag is up to one tick, 10 s by default, for a change no hook pokes: a job that blocks shows on
its pane at the next one.

## Auto mode at a turn's end

With `@cockpit_switch auto` (docs/configuration.md, "Auto mode"), a `done` or `error` from the
pane's own claude ends its one tmux call by having tmux run `agent-state account-auto <pane>`
through `run-shell -b` (#1604). That runs outside claude's process tree, so the restart it may
make cannot end the hook that asked for it, and the hook returns at once. It comes last in the
call: tmux runs a command list in order, and the transition's `if-shell` puts its commands right
after itself, so `cockpit-tui accounts auto` reads the state this hook wrote. A StopFailure whose
`error` is `rate_limit` (<https://code.claude.com/docs/en/hooks>, "StopFailure input") adds
`limit`, so a reading that does not close the account at that point is logged with what it said.
A failed tool's `error` is `running` by then (#1331), a subagent's StopFailure writes nothing
(#1704), and a Stop that holds the pane for background work (a subagent, shell, monitor or
workflow task, #1561) writes no state, so none of them runs it.

`agent-state account-auto %N [limit]` exits 0 whatever happens, as `run-shell` would show a
command's output or a failed exit in a pane. A second argument that does not start with `%` and
a digit runs nothing. It runs the board only after `tui_state` accepts it and `tui_log` names a
log: `COCKPIT_LOG` when it is set, else `tmux-cockpit/tui.log` under the state folder. It runs the
verb with `COCKPIT_LOG` set to that log and its output dropped. Otherwise it says
`tmux-cockpit: agent-state account-auto: <reason>, so auto mode moved nothing` through
`hook_fault`, the reason being the stale line or the missing state folder. A lib that does not
load says `tmux-cockpit: agent-state account-auto could not load scripts/lib/<file>,` followed by
`so auto mode moved nothing`. An answer `tui_stale`
reads as a board older than the plugin says the stale line the same way. Any exit but 0 and 1 puts
`cockpit-tui accounts <words> exited <rc>: <first stderr line>` in that fault. Exit 1 is the
verb's own refusal, in the log alone. `agent-state account-auto-all <name>` runs
`accounts auto-all` the same way and passes any word on as one argument. Its faults start
`tmux-cockpit: agent-state account-auto-all:` in place of `agent-state account-auto:`.

`cockpit-tui accounts auto` writes these lines to the log:

- `accounts auto %N: cockpit: <label> moved from <a> to <b>: <a> closed <time>` for a move, with
  `, restarted: <why>` after it when the move took the restart. The part from `cockpit:` is also
  shown on the pane's client with `display-message -l`, each `#` doubled, so a label holding `#[`
  is drawn as written.
- `accounts auto %N: <reason>` before it, when the move copied no trust.
- `accounts auto %N: stays, <a> closed <time>: <reason>` when the switch refuses the move.
- `accounts auto %N: account <a>: <why>, so it cannot tell whether <a> is closed, and it stays` for
  a kept reading it cannot read, or one that is no reading.
- `accounts auto %N: the turn failed on rate_limit,` and then
  `but the kept reading does not close <a> (<what>), so it stays`, on one line, with `limit` when
  the reading keeps the account open. `<what>` is `no reading`, `reset since its reading` or
  `a window open`. Without `limit` that case logs nothing.

Auto mode does not log the switch's own line, `%N restarts under <b>, ...` or
`%N is billed to <b> ...`, which a switch by hand says on stderr. So its log names a restart's
why once.

A Stop's hooks run in parallel (<https://code.claude.com/docs/en/hooks>, "Hook handler fields":
"When an event fires, its matching hooks run in parallel"). With no subagent files to read, the
switch's subagent count is `@cockpit_subs`, which `done` writes in that same tmux call, so it is
this Stop's. With files to read, `sub-reconcile` may not have written the Stop's in-flight set yet.
An old set can only keep an ended subagent reading as running, never the other way (SubState's
`Stopped`), so the switch refuses and logs why, and the next turn end tries again.

## Auto mode at an account's closing edge

A pane that is idle when its account closes ends no turn. The status line's `acct-note` keeps
each account's newest reading, and reads the kept one before it writes (#1603). When the new
reading closes the account and the kept one did not, both read as `cockpit-tui accounts` reads
them (`Said::closed`), and `@cockpit_switch` is `auto`, it has tmux run
`agent-state account-auto-all <account>` through `run-shell -b` under
`if-shell -F -t %N '#{@cockpit_state_cmd}'`, so a server cockpit.tmux has not loaded, with no
`@cockpit_state_cmd`, starts nothing. A turn's end runs `account-auto` under its own test,
which the turn end's trigger below gives (#1604). `account-auto-all` runs
`cockpit-tui accounts auto-all`, which takes each pane the
board names the account for through the per-pane move. A first reading, with nothing kept before
it, counts as an edge when it closes the account. agent-context runs `acct-note` each time the
reading moves: its minute stamp, a share or a reset. The edge costs one tmux read of
`@cockpit_switch` when an account closes, and nothing otherwise. Its limits are in
docs/configuration.md, "Auto mode".

`acct-note` reads `@cockpit_switch` only at a closing edge, after the reading is kept. A value
other than unset, `key` or `auto`, a read of it that tmux does not answer
(`tmux gave no @cockpit_switch: <why>`), or an `if-shell` that tmux refuses
(`tmux started no account-auto-all for <name>: <why>`), ends the hook with exit 1 and that reason,
which `hook_run` shows on the client.

The turn end's trigger stays in agent-state's one tmux call: there it reads the state the hook
has just written, and its `#{&&:#{@cockpit_switch},#{@cockpit_state_cmd}}` test costs no process
while auto mode is off. `acct-note` knows the edge only inside cockpit-tui, whose stdout
`hook_run` drops (scripts/lib/tui.sh), so it starts `account-auto-all` itself. Both decide the
mode with the same function, `switch_mode`.

## Known limits

- A hook that `install.sh --hooks` adds reaches a session that is already
  running: Claude Code watches its settings files and reloads them when they
  change (<https://code.claude.com/docs/en/settings.md>, "When edits take
  effect"). The exception the page names is a settings file created in a
  folder that did not exist when the session started. Such a pane stays grey
  until it restarts.
- A turn that starts with no prompt fires no hook until its first tool call, so
  the pane keeps its last state, `done` or idle, while the model thinks.
  `TeammateIdle` covers a teammate's wake, and a background subagent's
  report-back fires `UserPromptSubmit`.
- tmux 3.7 and later cut a format that runs past 100 ms of wall time, and every expansion
  after that point reads as empty (#736). A busy or paused server can cut an `if -F` test,
  and a bare `==` then reads its two cut sides as equal. The two tests whose cut lasted read
  1 only for a compare read whole: basket_clear's (#1453) and the board's kill (#1454). A
  cut option name is a class of its own (#1450, the next item). These tests stay as they
  are, since the next event puts each one right:
  - `count()` in `tui/src/panestate.rs`, the test of each Stop count: a cut skips the
    count, and for `@cockpit_subs` the fleet sums with it. The pane's next Stop writes them,
    or its session's end clears the counts (`ended_unset()`).
  - `own_part()` in `tui/src/panestate.rs`, the unmark guards: a cut leaves the agent view
    mark, or `@cockpit_fg` unwritten, until the pane's next hook. At SessionEnd it keeps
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
  - The paste's `if-shell -F` in `deliver` (`scripts/lib/review-deliver.sh`), paste or queue: a
    cut reads false, so the review is queued, as its notice says, and lands when the agent stops.
  - In `cockpit.tmux`, the fullscreen key's binding (`$fsk`) and the status bar clicks
    (`MouseUp1Status` and `MouseUp3Status`): a cut takes the wrong branch of one press. A cut in
    the fullscreen key's walk over the session's windows (its two `#{W:...}` run-shells) leaves
    some of their borders as they were for that press.
  - The sweep hooks' `@cockpit_sweep_seq` bump in `cockpit.tmux`, the sweep sequence: a cut in
    the bump's value writes an empty value or 0, or leaves the number as it was. That event's sweep
    still walks (`sweep()` in `tui/src/panestate.rs`), older sweeps skip, and the next event counts
    on from there. Only an equality test reads the number. A probe on tmux 3.8 cut the bump from 5
    at each call in turn and read 6, 5, 6, five empty values, then 0 and 0. A cut on the bump's
    option name, or in the `run-shell` command's own expansion, can lose that event's sweep instead,
    and the counts wait for the next event. The per window test of a sweep (`window_format()` in
    `tui/src/panestate.rs`) can drop one window from the newest walk, until the next event.
- The same cut can land on an option's name. tmux expands every `set-option` and
  `show-options` name as a format (3.8 `cmd-set-option.c:252`, `cmd-show-options.c:123`), so
  a cut reads it as "" and the command fails (#1450). The error says "ambiguous option" or
  "invalid option" at random, since tmux reads an int it never set (`cmd-set-option.c:237`).
  A failed command drops the rest of its command list (`cmd-queue.c:756`): one `tmux a \; b`
  call, one hook, one binding or one `if-shell` body. A `source-file` block is one list per
  line. With `-q` a cut name ends only its own set (`cmd-set-option.c:264`). So the state call
  (`tui/src/panestate.rs`) carries `-q` on each set at the top of its lists, and the poller's
  unbind unsets `@cockpit_job` last. These stay as they are:
  - The state itself, the `@panestate` set in `tui/src/panestate.rs` (`call_with` and
    `needs_call`): a cut on `@panestate`'s own name keeps the old state until the pane's next
    event. The rest of the list still runs.
  - `put` in `tui/src/panestate.rs`, a sum's set, and its two copies for `@cockpit_ctx_all`,
    the `window-pane-changed[8]` hook in `cockpit.tmux` and the cells clause (`ct` and `cs`) in
    `scripts/agent-context`: a cut name drops that put's retest, so a session's or the
    fleet's sum waits for the next event. A window's set sits in an `if` body of its own, so
    its retest still runs.
  - `defs` in `tui/src/panestate.rs`, the stored formats: the stamp is set last, so after a cut
    the next call sets them all again. With `-q` a cut would leave one of them missing.
  - `counts()` in `tui/src/panestate.rs`, the `@cockpit_subs` set: a cut drops the fleet sums
    after it until the pane's next Stop.
  - `own_part_with` in `tui/src/panestate.rs`, the own part's and the view part's list: a cut
    after the mark keeps the pane's job bind. A foreground session's screen shows no job marker,
    so the poller's next tick takes the bind off.
  - `Poller::release` in `tui/src/poll.rs` and `Tick::apply` in `tui/src/poll/tick.rs`, the
    slot's release and a job's bind: the next claim clears a dead pid, and the next tick compares
    the bind and sets it again.
  - `ensure_dirs` in `tui/src/poll.rs`, the stale dir slots' take-back: the next sweep runs it
    again.
  - `basket_clear` in `scripts/lib/basket.sh`: a cut keeps the basket, as a cut compare does.
  - `deliver` in `scripts/lib/review-deliver.sh`, the paste: a cut on the spool's name queues the
    review for the agent's next stop, and one on the `sent` mark's name delivers nothing.
    Either way `--deliver` returns 1 with no notice, and the store keeps the comments
    (`review_pane` in `scripts/lib/review-fleet.sh` runs `--done` only on 0).
  - The move key's block in `cockpit.tmux`, which sets `@cockpit_move_src`: it runs each line
    alone, so a cut set keeps the last move's `@cockpit_move_src`, the menu still opens, and a
    pick moves that older window. A fix would need a client in its test, and the cut is rare.
  - The `NO_COLOR` block in `cockpit.tmux`, at load: a cut leaves the later slots in colour until
    the next load.
  - In `cockpit.tmux`, the keys, the prompts and the load hint: `prefix b`'s
    `@cockpit_branch_client`, the board key's `@cockpit_board_client`, the move menu, the full
    screen key's `@cockpit_fs`, the rename prompts' `@cockpit_rename_to`, the load hint's
    `$lh_hook` and the click's `@cockpit_click_line`. A cut loses one press or prompt, or shows
    the hint once more.
  - `register_args` and `cleanup` in `tui/src/push.rs`, a board's wake listing: a cut leaves that
    board on its 1 s tick, or a gone board listed until the next board starts.
  - `Theme::load` in `tui/src/theme.rs`: a cut fails the board's one theme read, and it reads the
    roles again without the client's theme, so that board draws dark.
  - `take_pane_opt` in `scripts/lib/pane.sh` and `panes_named` in `tui/src/data.rs` read with
    `-q`, so a cut name reads as empty for that one call.
- `prefix e` sets each window's border at the press. A window made, or moved into the
  session, while full screen is on keeps its border until `prefix e` is pressed twice. A
  window moved out of it keeps its border off, in a session that is not in full screen,
  until `prefix e` is pressed twice there. cockpit's own `prefix M` does that: it moves the
  current window to another session. Leaving full screen unsets every window's own
  `pane-border-status`, so a value set by hand on one window goes back to the config's.

## Session identity

`agent-state session` runs at `SessionStart` (`startup|resume|clear|fork`: each can start a
new `session_id`; not `compact`, which keeps it), at `UserPromptSubmit` and at `CwdChanged`. It changes no
state. cockpit-tui's hook does the work (`hook session`, #1624), which `agent-state` calls
through `hook_run` with the pane in `TMUX_PANE`. It calls it before its pane checks, as the
`sub-*` verbs, so it runs out of a pane too, as in an agent-view worker, whose start and prompt
then wake the poller (#2112, see [Agent view and background jobs](#agent-view-and-background-jobs)).
A pane argument that is no `%N` id is refused: one line on stderr, exit 0, and no hook runs.
The hook types the payload by its
`hook_event_name`. One that names no event, or an event other than these three, is the verb's
error: it writes nothing, and `hook_run` shows the fault on the client (#2112). The dispatcher
then runs the `session` plugin (`tui/src/hook/plugins/session.rs`, #2112), as it runs the sub
verbs' plugins, so `@cockpit_trace` and `@cockpit_plugin_session` hold for it (docs/configuration.md,
"Hook trace" and "Plugin switches"). Its grant is the pane's options on these three events, and on
`Stop`, which `agent-state sub-reconcile` hands it: a `Stop` saves `session_id` alone, by the same
rules, and no folder or transcript (#2112). It
writes on the pane only when `TMUX` is set too, as in a tmux pane, so a hook outside tmux reaches
no server (#2069). With no state folder it still writes on the pane, and the hook writes no file
and no trace line. Its one read of the pane's options carries the pane's own id, and it writes only
when that id is the pane asked for: tmux answers that read for a pane it cannot find as for no
pane (#2336). A read that fails, is cut (#707) or is of no pane writes nothing and is the plugin's
fault, which the trace line names. It reads these fields of the hook payload and writes them with
`set-option -p`, which does not expand formats:

| option | from | saved when |
|--------|------|------------|
| `@cockpit_session` | `session_id` | it is a UUID in lower-case hex, the form the board's resume takes (#1589) |
| `@cockpit_transcript` | `transcript_path` | it is an absolute UTF-8 path with no `..` component, `#`, control character or backslash, and resolves (symlinks followed) to a regular file under `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`, by a path that passes the same test. `tests/fixtures/transcript-rule.tsv` holds the cases, and the board's reader takes them alike (#1623) |
| `@cockpit_dir` | `CwdChanged`'s `new_cwd`, else `cwd` | it is a whole JSON string naming an existing directory by an absolute UTF-8 path with no control character or backslash, and the agent moved or a new session began (see [Working tree](#working-tree)) |
| `@cockpit_resume_dir` | `CwdChanged`'s `new_cwd`, else `cwd`, as `@cockpit_dir` | the same hook saved a new `session_id`, or it is a `SessionStart` that launched claude (`source` `startup` or `resume`) with the id the pane holds (#2077): the folder the session started in, where the board's `o` resumes it (#1691). A later `cd` leaves it |

A new `session_id` drops the old `@cockpit_transcript` and `@cockpit_resume_dir` first, so a
pane never points at the previous session's file or folder. It then saves the id, and only then
writes the folder the session started in as `@cockpit_resume_dir`, when the hook has a valid
one, so the new folder never sits beside the old id. A `SessionStart` that launched claude,
`source` `startup` or `resume`, writes its folder as `@cockpit_resume_dir` also when its id is
the one the pane holds (#2077). `SessionEnd` keeps `@cockpit_session`, so `claude --resume` in
the pane that ran that session carries the same id, and its `cwd` is the folder claude was
started in, where `--resume` found the session. So a pane whose id was saved with no folder gets
one at the next launch of claude in it. Such an id was saved before `@cockpit_resume_dir`
existed, by a `Stop` first (it drops the option and writes none), or with
a `cwd` the hook refused. `compact`, a prompt and a cd leave the folder, as their `cwd` follows
the agent. A new `session_id`, and a launch with a valid folder, also run `@cockpit_layout_bump`,
the event bump the `window-linked` and `after-split-window` hooks run, so the session is in a
layout save a second later (docs/tui.md "Layout saves"). A prompt, a cd or a `compact` in the
same session runs none. The bump is in cockpit-tui's hook, the one place that decides an id is
new or claude launched, and is its last write. It comes after `@cockpit_resume_dir`, so the save
keeps that folder even when the hook stalls past that second. The save at `Stop`
(below) runs the bump too. A missing or refused field leaves the option as it was. The reader
(`data::transcript::file`) takes `@cockpit_transcript` if it still passes that test under a
projects tree, then `@cockpit_session`, then `claude agents --json`. `last_assistant_message`
is never stored: free text in an option is the #289 hazard. `Stop` still refreshes
`@cockpit_session` through `agent-state sub-reconcile` and the same plugin, with the same UUID
test and transcript drop (#315, #2112), and saves only when the pane read is whole (#707) and of
that pane (#2336). An id with a control byte inside is refused there as on `session` (#1624).

A `claude -p` that a pane's claude runs, from its Bash tool or a `!` line, inherits the pane's
`TMUX_PANE`, and its hooks run as an interactive session's do: `claude -p` loads them "as an
interactive session would" ([headless](https://code.claude.com/docs/en/headless), "Start faster with
bare mode"), and "A hook process inherits the parent environment"
([hooks](https://code.claude.com/docs/en/hooks), "Common input fields"). Its hooks would put its
state, its session id and its `Stop`'s ◆ on the pane, so none of them writes there:
`hook session` and `hook sub-reconcile` save nothing for it (#1750), and agent-state and review-gate
write nothing (#1992). They tell it by `CLAUDE_CODE_CHILD_SESSION`, which Claude Code sets to `1`
"in subprocesses Claude Code spawns via the Bash, PowerShell, and Monitor tools, hook commands, and
status line commands", and which "reliably distinguishes a nested session from a top-level `claude`
launched in an IDE-integrated terminal" ([env-vars](https://code.claude.com/docs/en/env-vars),
"Variables"). A hook always has it, so the hook walks up to the nearest process the board takes for
Claude Code (`agentid::claude_cmd`) and reads that claude's own environment. A claude can also
inherit the variable with no Claude Code above it, "for example from a `screen` session or a
background launcher first started by Claude Code's Bash tool", or from a tmux server started there,
a case Claude Code itself ignores "As of v2.1.178" (the same page,
`CLAUDE_CODE_FORCE_SESSION_PERSISTENCE`). So a claude counts as nested only when another claude is
above it too. With no claude above the hook, as for a hook run by hand, it writes as before. A
`claude -p` whose launching shell has exited, one started with `nohup` and `&` for instance, has no
claude above it either, and writes too. A process on the way that cannot be read writes nothing, and
`hook_run` shows the reason (exit 1). The variable needs Claude Code 2.1.172 or later: before that,
a nested claude's hooks still write on the pane.

`agent-context`, the status line, asks the same question before it writes on the pane, through
`hook_run launch` as the hooks do. Claude Code sets the variable in "status line commands" too, so a
nested claude's status line, should one run, writes no context figure, allowance or title on the
pane and prints nothing (#2091). It reads its payload first, so that `--pass` hands the payload on
to the user's own status line before any guard (#2115). #2091's run on Claude Code 2.1.337 saw a
`claude -p` run no status line at all. The question starts cockpit-tui once at each render, as
each hook does. On the box that
took a render's median from 18.94 ms to 21.90 ms, 20 renders each with one payload and each tree's
release board (#2091). What the render adds is that start, for `hook launch`, which #2112's S0 slot
timed at 2.08 ms at the median as a hook runs it, and the load of `lib/tui.sh` with `vnum.sh` and
`fmt.sh`. An unset or relative `COCKPIT_TUI_BIN`, as a pane has it, adds one subshell more, the
`cd -P` in `lib/tui.sh` that finds the board. #2121's probe measured it at fd4499cb, with the
variable unset against absolute: 0.434 ms of the 22.411 ms render median, and 0.669 ms per load of
`lib/tui.sh`. That is about 2% of a render, so the lib keeps it (#2121). A pane whose cockpit-tui is
missing, stale or on another hook ABI gets an empty status line, with no context gauge, allowance or
title, until the binary is fixed, and `hook_run` says why on the client at each render in tmux. A
wrapped one still shows the user's own line (#2115). The hooks stop the same way.

`hook session` reads the payload up to the close of its JSON value, on one line or several, and
256 KB at most, as every typed verb but a `Stop`'s reads one (#2340, #2112). `UserPromptSubmit` carries the
whole prompt. `review-gate` reads the `Stop` payload's whole line with `head`, for the
`background_tasks` after the final message, and `hook sub-reconcile` reads it as `hook session`
does (#2112). Claude sends the ids first. One past the cap, or cut by it, is skipped and the old
value stays. The hook checks
the path against the projects tree of the `CLAUDE_CONFIG_DIR` claude runs with, else
`~/.claude` under its HOME, by the reader's rule (#1623). With `CLAUDE_CONFIG_DIR` set the hook
needs no HOME (#1624). The reader
uses its own environment's (usually the tmux server's), then each account's (#1601,
#1814). With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the hook sees no
`CLAUDE_CONFIG_DIR` and checks against `~/.claude/projects`, so it refuses a transcript under
a custom dir ([Agent view and background jobs](#agent-view-and-background-jobs), #1429).
Export `CLAUDE_CONFIG_DIR` where tmux starts, not only in a shell, or the reader refuses the
stored path and falls back to `@cockpit_session`.

## Working tree

tmux reports a pane's process cwd, and a Claude Code session never moves it: a `claude`
started in `~` that `cd`s into a repo read `no repo` on the board. Every hook payload carries
the session's own `cwd`, so `agent-state session` saves it as `@cockpit_dir`, the option the
board, `prefix + i` and `tmux-review` already read ahead of the pane's cwd. It runs at
`CwdChanged` (a `cd` in the main conversation; subagents fire none), with `SessionStart` and
`UserPromptSubmit` as backstops for a missed event and for installs that predate the
`CwdChanged` entry.

`@cockpit_cwd` keeps the cwd the hooks saw last, and `@cockpit_folder`, written in the same
tmux call, the name of the folder the board's work folder rule picks for it, which an agent
with no session name shows on its tab (#2116). `@cockpit_dir` is written only when the
payload's cwd differs from it, or when a new `session_id` arrives. cockpit-tui reads tmux's
answers as UTF-8, so a hand-set `@cockpit_dir` that is not UTF-8 reads back with U+FFFD in place
of each invalid sequence, and the hook's `@cockpit_dir_before` records that value.
An agent that drives a
hand-made worktree with `git -C` sets `@cockpit_dir` itself with `agent-state dir`, which
publishes its name in the same tmux call (`cockpit-tui workdir --set`, [review.md](review.md),
#2118), and a prompt in the same cwd leaves that value alone; its next `cd` replaces it.
The first hook of a session records the `@cockpit_dir` it found, empty or not, in
`@cockpit_dir_before`. At `SessionEnd`, cockpit-tui's hook under `sub-end` reads the record
in its one read, clears `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and the record in its
one write, then puts a recorded dir back by `workdir --set`'s rule and write, which publishes its
name (#323, #2118, #2112): a dir set by hand before the agent started stays, and one set during
the session, by the hooks, the agent or by hand, goes. A recorded dir that is gone, not absolute
or holds a control character is not put back: the hook says so on its client and exits 1. A
read of the record that tmux cuts short writes nothing, and the trace line names the fault. When the reason is `clear` or `resume`, a new session follows in the same pane
at once, so nothing is restored and the record stays; that session's end puts it back.
A session killed without `SessionEnd` leaves its record, so the next session's end restores the
value the crashed session found at its start, which also undoes the crashed session's own
writes; a dir set by hand between the crash and the next session is lost, as one set mid-session
is. A session begun before this change has no record; then the dir and its name go only if the
dir equals `@cockpit_cwd`. A hook whose read of these options was cut short (#707) writes none
of them, and the next hook does.

A value is refused, and the old option kept, when it is not a whole JSON string (a payload cut
by the 256 KB cap, or by a writer that died), not absolute, holds a control character or a
backslash, or names no directory. `#` is allowed: a directory may be named `x#y`, and
`set-option -p` stores `#(...)` as written. tmux reads an argument's trailing `;` as a command
separator, so a directory ending in `;` is passed as `\;`.

## Messages between sessions

`cockpit-tui msg send` passes a message from one agent session to another, `cockpit-tui msg read`
prints it for the receiver, and `cockpit-tui msg who` lists the sessions that can receive one. Each
runs through `scripts/cockpit-msg`, which sets the store's folder for send and read first (below),
and a send names cockpit-msg in the command it prints (#1751). No shared record holds its words
(#1575, epic #1573). A session id here is the UUID in `@cockpit_session`, in the one form the hooks
save (lower case, `board::is_session_id`, #1589), with its dashes dropped: 32 hex digits, as every
contract id is written. A pane whose value has another form publishes no session. The command runs
in a pane of a tmux server: `$TMUX` must be set and `$TMUX_PANE` must be a pane id, `%N`.

`cockpit-tui msg send --launcher <path> --session <id> <to> <summary-file> <body-file>` sends from
the pane `$TMUX_PANE` names, and `<id>` must be the session that pane publishes. `<to>` must be a
session `msg who` lists (#1668). The summary is one line of UTF-8, a final newline allowed, not
empty, at most 200 bytes, with no tab, control or bidi character, no line or paragraph separator
(U+2028, U+2029) and no backtick: the notice a receiver is woken with keeps backticks for
the command it names (#1583). The summary and the body must be regular files. Once the message is
stored, the send prints three lines: the new `msg_id`, the summary as stored, and the command that
prints the body for the receiver, `<path> read --session <to> <msg_id>`. `<path>` is the
`--launcher` path, written as one shell word by the rule of `shq` in scripts/lib/fmt.sh: in single
quotes, each `'` and `\` outside them as `\'` and `\\`. scripts/cockpit-msg hands its own path,
every link resolved, so the receiver's read runs through it and takes the store's folder by its rule
too (#1751). An argument and not a variable: a variable would reach every child of the board, and
one left in a caller's environment would let the board run as itself print a command that skips
cockpit-msg. A send refuses before it writes anything when it cannot name that path: when the path
is not absolute, holds a character the summary may not hold, is not a file, or cannot be looked at,
and then the line names the error. A send with no `--launcher` is the board run as itself, and it
refuses with `send runs only through scripts/cockpit-msg, which names itself in the fetch line: run
cockpit-msg send` (#1751).

`cockpit-tui msg read --session <id> <msg_id>` prints the body of message `<msg_id>` to `<id>`,
which must be the session the pane `$TMUX_PANE` publishes. `<msg_id>` must be 16 to 64 lowercase
hex. A read prints the body each time it is asked, and once the body is printed it leaves the
empty marker `msg/<id>/read/<msg_id>`, which says the message was read at least once. The
envelope must be a regular file, not a symbolic link, of at most 65536 bytes, and an
agent-message version 2: the eight keys the schema requires and no other, and a payload with
none but its own three. A key given twice counts once, with its last value, as serde_json reads
it. Its `msg_id` must be `<msg_id>`, its `to` must be `<id>`, and its `body_ref` must be
`<msg_id>.md`, the one body a send writes for it. So an envelope copied under another name, or
one that names another message's body, is refused. The body must be a regular file in `refs/`,
not a symbolic link.

`cockpit-tui msg who` lists the sessions that can receive: one line for each pane that publishes a
session, `<id>`, its branch and its work folder split by tabs, in the order tmux lists the panes.
A session two panes publish has a line for each. The panes are the ones the board lists, from one
`list-panes`, so a cockpit popup is none of them (#1248), and `send` checks its `<to>` against the
same list (#1668). `$TMUX_PANE` must be in that list. The folder is the pane's work folder by the
board's rule (`data::workdir::choose`, #1343) on the fields of that one read. For an agent pane with
no `@cockpit_dir` that holds, the rule also reads the session's transcript file, and its agent test
reads the server's `@cockpit_agents_glob`. A row that a newline in a field cuts short is no pane,
here as on the board (#1374). The branch is what `git symbolic-ref --quiet --short HEAD` prints in
the folder, git run in C and without `GIT_DIR` or the other variables that point it at another
repository (#475, #683). A detached HEAD, git's exit 1, prints `(no branch)`. A folder in no
repository, exit 128 with a line that opens with `fatal: not a git repository`, prints `(no repo)`.
The exit code decides, so a trace variable that writes on stderr changes neither. A folder that is
not an absolute path to a directory prints `(no folder)`, and git does not run there. A ref name
holds no space, so no branch prints as one of the three. Any other git failure is a refusal with
the first line git wrote, or its exit code when that line is empty, or the signal that ended it.
A git that does not answer in 2 s is killed with its process group, and the refusal reads
`git timed out after 2 s` (#2367). A
tab in a field prints as a space, and a newline or other control, bidi, line separator or paragraph
separator character is dropped. The list is written once every line is known, so a refusal before
that write prints none of it. A write that fails partway, on a full disk say, can leave part of the
list out, and exits 1 with `cannot print the list`.

Exit 0 is done. A refusal exits 1 with one line on stderr, `cockpit-tui: msg: <reason>`. The line
never repeats an id that failed its check: `<to>` shows only in a path under `msg/<to>/`, once it
passed as a session id. A path in the line has its control, bidi, line separator and paragraph
separator characters dropped. When tmux fails, that line says tmux failed, never that no session is
there. A usage error exits 2. A send that cannot print its three lines exits 1 too, and its line
names the `msg_id` of the message it stored. A read writes its marker only after the body is
printed. A read that cannot print the body exits 1 and leaves no marker, and one that cannot write
the marker exits 1 after the body.

The store is `tmux-cockpit` in the state folder: `$XDG_STATE_HOME/tmux-cockpit`, else
`$HOME/.local/state/tmux-cockpit`. As in `store::xdg_dir` (#1508), a relative value is ignored,
and with neither home an absolute path there is no store.

scripts/cockpit-msg sets that folder for `send` and `read` before the board runs, by `scrub_state`
in scripts/lib/hook.sh, the hooks' rule (#1622). With Claude Code's
`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the folder is the tmux server's global `XDG_STATE_HOME`, or
HOME's when the server has none. With it off, the caller's own stands. So a session under the scrub
and one without it keep one store, as long as cockpit-msg sees the variable (#1751). With the scrub
on and no server answering, cockpit-msg prints hook.sh's `SCRUB_NO_STATE` on stderr after
`cockpit-msg: ` and exits 1, the code of a refusal, which the send tool reads as one, and the board
does not run. `who` sets no folder, so it runs as it is. Measured on Claude Code 2.1.332 in two real
runs on 2026-12-01 (#1751). In the first, before this change, with both sessions under the scrub,
the scrub took `XDG_STATE_HOME` out of a mod's `$.process.run` child, which runs the send, and out
of the Bash tool, which runs the fetch line. Both still reached the tmux socket, and the two
sessions kept one store, under HOME's folder. In the second, with this change (run script sha256
24b26270), a sender without the scrub stored its message in the server's state folder. A receiver
under the scrub ran the fetch line in its Bash tool, read the message and left its read mark in that
same folder, with nothing under HOME's. So the scrub variable reaches a Bash command, and
`scrub_state` acts there. Not measured in a real session: a sender under the scrub with a receiver
without it (C4 of #1751's probe, which a row covers), and whether the variable reaches the mod's
`$.process.run` child. Before this change a run under the scrub and one without it kept two, as
#1751's probe showed with the board run by hand. CI tests the rule with a tmux stub (block
"scripts/cockpit-msg, the send tool's launcher, runs the board's msg at TUI_MIN (#1583)") and on a
private server with a send and a read each way between a run under the scrub and one without it
(block "cockpit-tui msg send between the sessions of a private server (#1575)"). The rows set the
variable themselves, and no CI test runs a real session.

- `refs/<msg_id>.txt` holds the summary line and `refs/<msg_id>.md` the body: refs, in the folder
  and the shape `contracts/README.md` names.
- `msg/<to>/<msg_id>.json` is the envelope, one line with the keys
  `contracts/agent-message.schema.json` version 2 requires: ids and refs only.
- `msg/<to>/read/<msg_id>` is the empty marker of a message `<to>` has read. Each message has
  its own, since messages are read by id in any order.

The store's own folders, `refs/`, `msg/`, `msg/<to>/` and `msg/<to>/read/`, are made 0700. One
already there must be a folder of this user, not a symbolic link, with no group or other bits, or
the command refuses and names it. A read makes none of them but `read/`, and a missing `msg/`,
`msg/<to>/` or `refs/` means it finds no message. The root, `tmux-cockpit`, holds other files of
the plugin too and keeps the mode it has; a missing one is made 0700, with any missing parent.
Each file is created 0600, written beside its name as `.<name>.<pid>.new` and linked into place.
A link never replaces a name, so a send whose `msg_id` is stored already is refused.

The refs are linked before the envelope, so an envelope is linked only once its refs are in place.
A send refused before it writes makes no folder. A send refused while it writes takes back the
files it linked, and only those, and leaves the folders it made. A file it cannot take back stays,
and its line names it: `<path> stays: <error>` for a ref linked before, and
`cannot write <path>: <error>` for the file it was writing, with the error of the failed unlink.
A write that fails in another step names its temp file or its folder, never the file. An envelope
left so can name refs that were taken back, and a read of it whose body is gone refuses it: the
message has no body in refs/. A send killed while it writes, by a signal or a crash, can leave
refs that no envelope names and a `.<name>.<pid>.new` temp file.
