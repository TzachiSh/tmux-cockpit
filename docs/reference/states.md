# States and hooks

The states cockpit tracks for each agent pane and the Claude Code hooks that write them.

## Hooks

| hook | state |
|------|-------|
| `SessionStart` | `session` saves the payload's `session_id` as `@cockpit_session` and `transcript_path` as `@cockpit_transcript` (see [Session identity](#session-identity)). In a tmux pane its pane-state plugin also writes `off` with the pane's own part, the review marks and both counts dropped, when the payload's `source` is `startup`, `resume` or `clear`: a resumed pane must not inherit old state. `compact` and `fork` keep it and write the own part alone, so the config folder is always that of the claude whose id is saved (#157, #2112). A `resume` in a new claude process also prints the start note Claude Code reads as context (see [Messages between sessions](#messages-between-sessions), #2672). Each start's note, a compaction's too, also says the pane's name ([A pane an agent named](#a-pane-an-agent-named), #3064). `install.sh --hooks` strips the retired `off` line under this event |
| `SessionStart` (2nd) | injects `skills/unslop/SKILL.md` as context (through `jq`): the writing rules every agent on the box follows, with no per-machine paste |
| `UserPromptSubmit` | `session` makes the same save, so `/clear` and `--resume` (a new `session_id`) are followed from the first prompt. After a branch change, or once the description is 30 minutes old, and only in a permission mode that runs the command without asking (#3404), it prints one reminder line ([A pane an agent named](#a-pane-an-agent-named), #3064). In a tmux pane its pane-state plugin also writes `running` and the turn's start (see [What still runs](#what-still-runs), #2112) |
| `UserPromptExpansion` | `session`: a skill or custom command the user typed as `/name`, or a typed prompt of an MCP server, runs no tool, so its used plugin notes the name here for the toolbar's numbers (#3238, see [Context fill and usage: the statusLine](#context-fill-and-usage-the-statusline)). No pane state |
| `CwdChanged` | `session` saves the payload's `new_cwd` as `@cockpit_dir`, so the board shows the repo the agent `cd`'d into (see [Working tree](#working-tree)) |
| `PermissionRequest` | `needs-input`: cockpit-tui's hook writes the ask and the state, with the pane's own part, in one tmux call. `@panestate_msg` names the tool, the whole name up to 128 bytes (#1489). For `Bash` only the command's program, `Bash: git`, never its arguments or paths (#1330). The program is the first word with its path dropped, and only when that whole word is letters, digits and `._/+-`: anything else, `FOO=1 git` included, reads plain `Bash` (#1334). `@panestate_ask` gets the ask as its newest entry (#1403, #3477, see [how-it-works.md](../how-it-works.md#the-ask-on-a-waiting-pane)). For the main thread's `AskUserQuestion` or `ExitPlanMode` the hook then waits up to an hour for the board's answer, while Claude Code's dialog stays on the pane, and prints it as the hook's decision. After a no to a plan it writes running (#1507, #3467, see [ask.md](../ask.md#the-flow)) |
| `PostToolUse` | `post-tool`, cockpit-tui's hook: its pane-state plugin writes `running` with the pane's own part. Over an open ask it ends only the one made for this call, and the pane waits on while another is open (#1403, #3477). On `Edit`, `MultiEdit`, `Write` and `NotebookEdit` its writes plugin adds the file to the session's list, which scopes the `◆` in a shared checkout ([review.md](../review.md#review-the-agents-changes), #1658). On a `Skill` or MCP tool of the main thread its used plugin notes the name (#3238). A Write past the hook's 256 KB input bound still names its file, which comes before the content. On `TaskStop` its subagent-log plugin records the stopped agent in the subagent log, since a TaskStop mid-turn fires no `SubagentStop` for a plain agent (see [Subagent event log](#subagent-event-log), #2112). `install.sh --hooks` strips the retired `running` and `sub-taskstop` lines |
| `PostToolUseFailure` | `error`, cockpit-tui's hook: its pane-state plugin writes `running` with the pane's own part, as for `PostToolUse`. A tool's failure is not the turn's (#1331). So a routine non-zero Bash exit as a turn's last tool call ends the turn `done`, and an approved command that fails answers its ask (#1341). `StopFailure` runs the same `agent-state error`, and the payload's `hook_event_name` tells the two apart. A payload that names neither is the verb's error, said on the hook's client (#2112). Not when `is_interrupt` is true: a tool stopped with Esc writes nothing (#1330). The payload is read up to the hook's 256 KB and 2 s, where agent-state read 4 KB: an `is_interrupt` past that bound, behind a large `tool_input`, is not seen, and the pane goes `running` (#1334). Over an open ask it does what `PostToolUse` does (#1403) |
| `PostToolBatch` | `tool-batch`: the calls of one batch of an agent are all over, and so are its asks, also the one you refused, which fires no hook of its own. cockpit-tui's hook takes them out, and ends the wait with the last one (#3477). It writes nothing on a pane that does not wait |
| `SubagentStart` | `sub-start`: appends the event to the session's subagent log (see [Subagent event log](#subagent-event-log)). In a tmux pane its pane-state plugin also adds the agent to [what still runs](#what-still-runs) and writes `running` while the lead's own turn runs, else `behind`, but never over an open ask: an Agent call beside it fires it while the ask waits (#1403, #2112) |
| `SubagentStop` | `sub-stop`: the same log. In a tmux pane the agent leaves [what still runs](#what-still-runs). `behind` becomes `done` when that was a teammate and nothing else runs. A subagent's end wakes the lead, so the state stays until that turn |
| `TeammateIdle` | `sub-idle`. The subagent log, and the pane-state plugin's wake: a teammate idling wakes its lead with no hook of its own; `done` or `behind` → `running`, sticky states and a pending `◆` kept (#2112) |
| `PreToolUse` | `pre-tool`: cockpit-tui's hook marks the pane busy as a tool begins, with the pane's own part. Never over an open ask: a call beside it in the same batch fires it too (#1403, #3477). `install.sh --hooks` strips the retired `running` line under this event |
| `Stop` | `sub-reconcile`: in a tmux pane its pane-state plugin writes `done`, with the pane's own part, and then has tmux start auto mode's `account-auto` (#1604), unless the payload's `background_tasks` lists something that still runs. Then it writes `behind` and starts nothing (see [how-it-works.md](../how-it-works.md#background-work)). Either way `@cockpit_subs` takes the subagent count, `@cockpit_behind` what still runs and `@cockpit_turn` the turn's end (see [Subagent count](#subagent-count) and [What still runs](#what-still-runs), #2112). Its review-gate plugin first ends the turn with `{"continue":false}` on stdout on a `/goal` concession or at `@cockpit_rewake_cap` rewakes (see [A goal that will not be met](#a-goal-that-will-not-be-met)). Else it hands a review queued while the agent was busy to the agent, as `additionalContext` on stdout, once, and the pane ends `running`, written in a tmux call of its own after `done`'s, as one call with both would pass the size tmux takes (see [review.md](../review.md#review-the-agents-changes)). Unless such a task runs or a review was handed over, it runs `tmux-review --delta` and flags `◆` when the finished diff is unreviewed, in the same tmux call as `done`, with the recount after it (#52, #2112). The poller's `done` for a pane whose tasks were killed runs no such check (#1565). It also writes the payload's `background_tasks`, the set still in flight, to the session's `.live` file beside the subagent log. An agent the log had running that is not in it has ended. In a tmux pane the `session` plugin also saves the payload's `session_id` alone as `@cockpit_session` (see [Session identity](#session-identity), #2112). Review-gate's own `Stop` entry is retired: `install.sh --hooks` strips it, and `--check` names it while it is installed (#2112) |
| `StopFailure` | `error`: a turn killed by an API error fires this, **not** `Stop`. Unwired, it left a bright "working" marker forever. cockpit-tui's hook writes `error` with the pane's own part, and then has tmux start auto mode's `account-auto` for the pane, with `limit` when the payload's `error` is `rate_limit` (#1604, #2112). The only hook that leaves `error`: a failed tool is `running` (#1331). A subagent's failed API call fires it on the parent session too, and that payload names the subagent's `agent_id` (read from Claude Code 2.1.335's code, not from a run): a payload that names an agent leaves the lead's turn as it is (#1704), and takes that agent out of [what still runs](#what-still-runs), as its turn is over. An older Claude Code sends no `agent_id` there, and a helper query of Claude Code's sends none either, as far as its code shows (unconfirmed, #2042), so both still read as the turn's |
| `Notification` | `notify`: cockpit-tui's hook writes `needs-input` for a `permission_prompt` or `elicitation_dialog` with the message's text (a `permission_prompt` keeps the text a `PermissionRequest` left on a pane already waiting, #1330), and clears the state at `idle_prompt`, unless the pane is `done`, `behind`, `needs-input` or `error` (#1561). With no type, the payload's text decides (#157). Each with the pane's own part (#2112). The agent view's relayed `agent_needs_input` and `agent_completed` mark the pane as the view's unless `@cockpit_bg_poll` is `off`, `agent_needs_input` writes `needs-input` with its text and no own part, and the hook then starts the poller for its config dir (#174, #2112) |
| `WorktreeCreate` | `worktree-create`: `claude --worktree <name>` and `EnterWorktree` put the tree under `~/.cache/cockpit-wt/<name>` on branch `<name>` (branched from the launch checkout's HEAD. An existing branch is checked out), so the session's cwd is the tree it works in and every cockpit read describes that tree. One namespace for every repo on the machine. Subagents with `isolation: worktree` land there too, with their slug branches. Not with `--worktree --tmux` together, which skips the hook |
| `WorktreeRemove` | `worktree-remove`: when claude means to remove a tree the hook above made (remove on `ExitWorktree`, as verified on 2.1.246, or a subagent finishing clean, as the docs say), a clean tree on a merged branch goes, tree and branch. A dirty tree or unmerged commits stay, which is claude's own rule for the trees it makes itself. `claude -p` never cleans up worktrees, so a subagent run under `-p` leaves its tree and slug branch behind, for `git worktree remove` plus `git branch -d` to clear |
| `SessionEnd` | `sub-end`: drops the session's subagent log and its list of written files ([review.md](../review.md#review-the-agents-changes), #1658), and sweeps the logs, lists and trace files unwritten for 7 days, and the `used/` files for 30 (#3238). In a tmux pane its pane-state plugin ends the session, with the pane's own part: `off`, the review marks, the subagent count and what still runs dropped, `@cockpit_fg` unset. Unless the reason is `clear` or `resume`, it also clears `@cockpit_cwd`, `@cockpit_claude_pid`, `@cockpit_pr` and the account mod's bill, and puts `@cockpit_dir` back to the value the session found at its start, with its name in `@cockpit_folder` (see [Working tree](#working-tree), #323, #2118). A claude that ends with no `SessionEnd`, as after a crash or a killed hook, is ended by the next sweep or poller tick instead, whatever runs in the pane now (#3009): its `@cockpit_claude_pid`, the pid and start time its `SessionStart` wrote, names a pid whose `/proc` stat is not there, or reads another start time, so the sweep or the poller deletes the queued review's buffer and sends `off` with the sums and the mark unset. tmux tests the mark again, and a test that the mark changed, or that tmux's format time limit cut, ends nothing. A `/proc` that does not show the pane's own process under the tmux server, as a container's, ends nothing, except in a dead pane that `remain-on-exit` keeps open. A stat that cannot be read for another reason keeps the state. With `/proc` mounted `hidepid=2` another user's claude reads as gone. A claude in a sandbox with a `/proc` of its own has a `sandbox:` mark, and ends when nothing in its pane runs its `@cockpit_agent_cmd`, or with none saved no other agent of `scripts/lib/agent-names`. A claude brought back with `fg` after a second claude in the pane ended has no mark, as that `SessionEnd` unset it, so a later crash of it is not swept. A hook at a turn's edge in any pane, a `UserPromptSubmit`, a `Stop` or a `SessionStart` that turns its pane off, ends such states the same way when its wake reached no poller, none running or none woken. With the wake plugin `off` or `observe` it makes no wake and ends none. Such a hook leaves alone a live pane whose own pid its `/proc` does not name, as a hook's in a container does for the host's panes. A dead pane that `remain-on-exit` keeps open has no pid, so there it goes by the mark alone. A poller of another config dir, or of another tmux server, that took the wake leaves a gone claude's pane whose config dir no poller of this server serves to the next sweep. With `@cockpit_bg_poll` `off` no poller runs, so only a sweep or such a hook ends such a state, and a sweep has no timer: tmux's pane and window events and the plugin's load run it. The folder and the bill stay (#2711). A payload that names no event is a `SessionEnd`'s, and one that names another event is the verb's error (#320, #2119). `install.sh --hooks` strips the retired `agent-state off` line under every event (#2112) |

A value that is no pane id is refused in one line, `<who>: <value> is no pane id, so <what was
not done>`: the hook scripts through `lib/pane.sh`'s `pane_refusal`, and cockpit-tui through
`board::pane_refusal`, which the hook verbs (`env::read`), the setup-token window's clear and the
basket call. `<who>: ` is left out where the line is a window's or a view's own note: the
setup-token window's line, and the basket's line from `basket add` and in the panel, which puts it
after its own words. Each control character of the value, a newline
too, becomes a space, so the refusal stays one line. The scripts take U+0080 to U+009F as control
characters only in a UTF-8 locale.
cockpit-tui's typed hook verbs (`session`, `pre-tool`, `post-tool`, `needs-input`, `error`,
`notify` and the `sub-*` verbs) take no argument and read their pane from `TMUX_PANE`, a pane id
(`%N`). Unset or empty, it names no pane. Any other value is exit 1, with
`cockpit-tui: hook: <value> is no pane id, so it wrote nothing` on stderr, before any
tmux call or write, since tmux's `-t` also takes a session name (#2358). `statusline` fails the
same way, after it printed its line. `agent-state session` alone takes an optional `%N` that replaces it. Out of a tmux pane
(`TMUX` unset or `TMUX_PANE` unset or empty), a verb reads no option, writes nothing on tmux,
and still writes its files. A verb for one event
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
agent view's mark unset, `@cockpit_fg` set when unset (after the job marks' unsets, and only
once they read empty) and refreshed with each state change under the same test, the config dir
from `CLAUDE_CONFIG_DIR` in `@cockpit_cfg` with `@cockpit_cfg_any`, the scrub's note in
`@cockpit_poll_err`, and `@cockpit_cfg_unseen`, which is also `key` while the claude has a key or token of its own
([accounts.md](../accounts.md), #3408). For a
dir with a control character, or one that is not UTF-8, `@cockpit_cfg` is unset and
`@cockpit_poll_err` says `a config dir with a control character is not used: its pane is polled
on the default dir`. A SessionEnd's own part unsets `@cockpit_fg` instead.
It goes with UserPromptSubmit, SubagentStart,
PreToolUse, PostToolUse and its failure, PermissionRequest, StopFailure, a Stop's done or behind,
each SessionStart, SessionEnd and a Notification's needs-input or idle. TeammateIdle's wake
and a request write none of it, and the agent view's relay writes the view part.

The pane-state plugin plans a state only when the pane answers for itself in the dispatcher's
read (`#{pane_id}` first). A pane that is gone gets no write, and the verb exits 0. A call tmux
refuses fails the verb with exit 1 and `cockpit-tui: hook: tmux refused the call: <tmux's words>`
on stderr, which `hook_run` writes to the log. One it does not answer within 2 s fails it the same way with
`cockpit-tui: hook: tmux did not answer <word> in 2 s; it may still do it`, as tmux may still
make that write (#2695). The session plugin's writes fail the same way, after the files and the
trace line are written.

An `agent-state` line with no word, or with a word that is no verb of it such as `done`, `off`
or `wake`, does nothing at hook time: it exits 0 once it has loaded `lib/fmt.sh` and before its
other libs and the launch gate, says nothing, calls no tmux and writes nothing. A line a release
retired (`agent-state running`, `done` or `off` under any event, `wake` under TeammateIdle,
`sub-taskstop` under PostToolUse) is named by `install.sh --check`'s hooks row. The config
load's hooks hint names no event and no line. It gives the fix `install.sh --hooks`, also for a file
that holds only retired lines.

`hook_run` (`scripts/lib/tui.sh`) never execs the binary. It drops the binary's stdout, but
`sub-reconcile`'s and `session`'s, which it hands on to agent-state's stdout and so to Claude
Code: the one line of hook JSON a plugin plans, printed after the call's writes whatever they
return, with agent-state exiting 0, the code Claude Code documents for JSON on stdout. A
`Stop`'s review-gate plugin plans one, and a `SessionStart`'s session plugin its start note
(see [Messages between sessions](#messages-between-sessions), #2672). It
reads its stderr, and returns 0 on exit 0, 4 on exit 4 (a nested claude, or one a restart or a switch replaced, #3070, shown nowhere) and 1
on anything else, and every caller exits 0. In tmux, each other exit shows on the hook's client. An
exit of a binary `tui_state` refuses shows `tui_refusal`'s line, with `--version` asked once a run.
An exit 3, or an exit 2 that `tui_stale` reads as an older board's, shows `cockpit: cockpit-tui is
too old. Run make tui in <folder>`. Any other one is a fault nobody but cockpit can cause: the
client reads `cockpit: an agent's state may be old. Why: <log>`, the status line's `an agent's numbers
may be old`, and the log gets `cockpit-tui hook <verb> <msg>`, with `<msg>` one of:

- an exit above 128 that `kill -l` names: `exited <rc>, signal <n> (SIG<NAME>): <first
  stderr line>`
- any other exit: `exited <rc>: <first stderr line>`, or `exited <rc>` with no stderr, its
  control characters made spaces

The verbs say a lib that fails to load with the same line, and the log names it (#2053). The `sub-*` verbs, `session`,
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
end. cockpit-tui's hook says a few things itself, held until a key, and the verb then ends well: a queued
review that was not handed over ([Troubleshooting](../troubleshooting.md)), `cockpit: the ◆ of <pane>
may be wrong: <why>`, `cockpit: auto mode may not have started. Look at the agent's account on the
board`, and `cockpit: an agent may have missed a note from cockpit. Why: <log>`. It says the first of
these, and the log has the reason of each.

In a pane, `agent-context` (the status line) says a lib that fails to load the same way (#2055,
#2530). `agent-context` says it for `lib/hook.sh` and `lib/tui.sh`, and then draws no status line. The text goes to the client, never to stdout,
which is the status line. Until the install is fixed, each fault comes back on each render. The
fault loads `lib/fmt.sh` itself, so a fault without it stays unsaid.
`review-gate --concede` is the agent's own call: a lib it cannot load is said on its stderr, with
exit 1.

A hook that runs outside tmux, with no `TMUX`, shows a fault on no tmux client (#2069). A fault
matters only to a pane cockpit tracks, and such a hook has none and no client, while a bare
`tmux` would show it on the default server's client. Claude Code shows no stderr of a hook that
exits 0, so the fault stays unsaid. Under Claude
Code's env scrub `TMUX` stays, since the scrub's state read asks the server through it (#1622),
so a hook in tmux still shows its fault.

A `Stop` hook does not fire on a user interrupt (Esc), so a review queued for an
interrupted agent waits for the end of that agent's next turn. Nothing hands it
over earlier, `prefix r` included.

Esc on a permission prompt or a question fires no `Stop` either. The `PostToolBatch` of that call ends the ask, and with the
Claude mod the turn's end leaves the pane idle, or `behind` while something still runs (#1332, [docs/mod.md](../mod.md)).
Without the mod the pane reads `running` until the idle notification or the next prompt. An ask of another agent
stays ([whose](../how-it-works.md#the-ask-on-a-waiting-pane)).

## What the core does with each kind

The core is `scripts/cockpit-event`. It reads the lines on stdin, checks each as [The
agent-event line, v2](cli.md#the-agent-event-line-v2) says, and runs one request for a line that
passes, for its pane, with stdin from `/dev/null`. The core always exits 0 and never branches on
`agent`.

Each request runs as `agent-state request <request> <pane>`, which runs
`cockpit-tui state <request> <pane>`: its guard, a test on the pane's current
`@panestate`, and its body are `request_call`'s arm for it in
`tui/src/panestate.rs` (#2112). The names in the table are that file's. A request that sets a state and
comes from the pane's own process with no Claude Code above it, as another agent's hook sends it, also
unsets `@cockpit_claude_pid` when the claude it names has ended: the state is then that agent's (#2976).
A claude stopped behind that agent keeps its name.

| kind | request | guard |
|------|---------|-------|
| `turn.start` | `turn-start` | Lifts `done`, `behind`, `error` or an unset state to `running` (`Req::TurnStart`), never a waiting ask, and drops the review mark, as the agent works again. `error` too: Claude Code starts a turn on its own after a failed one, an auto continuation once a usage limit resets, with no prompt hook (#2799). TeammateIdle's wake (`Req::Wake`) is a different call, which keeps an error and the mark. |
| `tool.start` | `running` | Refused when already `running` (`Req::Running`). Entering `running` clears the review mark. |
| `tool.end` | `running` | The same as `tool.start`, whether `failed` is true, false or absent: a tool's failure is not the turn's. |
| `input.needed` | `needs-input` | Refused when already `needs-input` (`Req::NeedsInput`, the poller's call, `poll_call`), and stamps `@panestate_since`. |
| `input.ended` | `input-ended` | An ask that ended with no answer. Only over `needs-input` where `@panestate_ask` has an ask of the main thread, `/<tool>`, or where a `PostToolBatch` has just ended a refused one (`@cockpit_refused`), as Claude Code fires the two in any order (`Req::InputEnded`): it then leaves the pane idle or `behind` as `interrupted` does (`cut_off`), its asks and stamp with it (`ask_unset`, `since_clear`), unless another agent's ask is open, which stays with the wait, and keeps the review mark, the queued review's option and `@cockpit_subs`. It never writes `done`, so the hold for background work stays `Stop`'s. Any other state stays, and so does an ask with no entry. So `input.ended` cannot end an `input.needed` of the fake adapter or any other adapter: that ask has no entry. |
| `prompt.typed` | `typed` | A prompt typed in the pane's terminal. It ends the asks of the main thread and of every agent not known to be in the background (`over` in `tui/src/hook/subs.rs`). Was the last one among them, the pane goes to `running`, or to `behind` or `done` after the turn's end (`Req::Typed`), as the prompt may start no turn. Any other state stays. |
| `turn.end`, `answer` | `done` | Refused on `done`, `needs-input` or `error` (`Req::Done`). A request carries no payload, so it knows of nothing that still runs: it writes `done`, and it clears `@cockpit_subs` and `@cockpit_behind` first (`counts`). |
| `turn.end`, `refusal` | `done` | The same as `answer`. |
| `turn.end`, `error` | `error` | Refused on `error` or `needs-input` (`Req::Error`). The one kind that writes `error`: a failed tool is `running`. |
| `turn.end`, `aborted` | `interrupted` | Allowed from any state (`Req::Interrupted`), unset, or `behind` while something it started still runs (`cut_off`, [What still runs](#what-still-runs)). It clears `needs-input`'s asks and stamp (`ask_unset`, `since_clear`), but not while an agent asks ([whose](../how-it-works.md#the-ask-on-a-waiting-pane)), and keeps the review mark, the queued review's option and `@cockpit_subs`, as the idle body does. |
| `session.end` | `off` | The ended-session body (`Req::Off`): clears the state, the review mark, the queued review's option, `@cockpit_subs`, `@cockpit_behind` and `@cockpit_turn` (`off_unset`, `ended_unset`). A request leaves the queued review's buffer. The hook's off deletes it too, as it reads its name. |

No request writes the pane's own part (the agent view's mark, `@cockpit_fg`, the
config dir and the scrub's note): the pane's hooks write it. No request starts auto
mode except `auto` and `retry`, the draft mark's (#2806, #2673), which write no state
and start the Stop's account-auto only when the pane reads `done` or `error`, and for
`retry` only when the pane's spent mark also names its own claude. The start is a call after that
read, so a turn may begin between them: account-auto tests the pane again in the restart's own call.
So `interrupted` and `input-ended`, which no hook sends, no longer refresh
`@cockpit_fg` at that transition, and the pane's next hook does.

`session.end` is not all of an agent's SessionEnd hook. That hook's `sub-end`
reads its payload, and puts `@cockpit_dir` back to the value the session found
and drops `@cockpit_fg`. A request reads no payload, so after a `session.end` both
stay until the pane's next session writes them. The core sends no made-up
payload.

The Claude mod emits `turn.start` at a main turn's start, `turn.end` with
`aborted` and with `error`, `input.ended` at a main turn's answer, and
`prompt.typed` at a prompt typed in the terminal (docs/mod.md). The settings hooks keep the rest. Without the mod, a turn that a
queued prompt starts after `Stop` reads `done` until its first tool call (#2799).

## Context fill and usage: the statusLine

`scripts/agent-context` is a Claude Code `statusLine` shim: it hands the statusline
JSON on its stdin to `cockpit-tui hook statusline` (#1627), which records the pane's context-window fill as a percent in
`@panestate_ctx` and prints the toolbar, one line under Claude Code's text box (#3238):

```
context ━━━━━───── 52% used · 5h ━━━━────── 42% · 7d ━╸──────── 18% · Fable 5.2
```

Each bar and its number say what is used, as the board and the accounts picker do. A bar goes in steps of half a
cell and is full only at 100. The context is rounded down, a limit up. A part the payload does not give is left out, as is a limit whose reset is past,
so a new session shows its model alone. The line stays 4 columns under the width Claude Code gives in
`COLUMNS`, as its page asks ("Size output to the terminal"). With no room for all, parts go in this order until the line
fits (`WAYS` in `tui/src/hook/statusline.rs`): the thinking level, half of each bar's 10 cells, `mcp`, `skills`, the word `used`, the bars,
the model's name, the account. A model's name that does not fit is cut in the middle first, if 24 columns or more are left for it. The
account is never cut, and when it goes the rest that fits without it comes back. Where the numbers alone do not fit, more goes:
`/compact soon`, the times, the limits that are not low, the week before the 5 hours, and then the low ones. The context stays.

The used part of a bar is in `@thm_running` and the free part in `@thm_faint`. A part that is low has a `⚠`, the colour
`@thm_error`, and what comes next: the context from 80% says `/compact soon`, and a limit at or under
`@cockpit_warn_5h` or `@cockpit_warn_7d` says when it resets, with the day if that is not today. A limit that runs ahead of its
pace is low too, and says when it runs out: `runs out 15:20` for the 5 hours, and the day alone for the week, as one point of its
share moves that guess by hours. The rule is the board's `ahead` (#1602, `runs_out` in `tui/src/data.rs`): 15 points or more over the
share of the time gone, and never in the first 24 hours of the week or the first 30 minutes of the 5 hours. The accounts picker
goes by the same rules and says `5h runs out in 45m` for the chosen account. The board says `ahead`, for the week alone. The guess is as old as the line, which Claude Code does not draw while it rests.
After the model comes the thinking level, `effort.level`, when it is not `medium`,
and then, with two accounts or more, the pane's account by the board's rule (docs/accounts.md, "Accounts"). A pane the account mod
bills to another account (#1817) shows that name and no limit. The name needs `@cockpit_session` to be the payload's `session_id`, so
it is of this claude and not of one before it, and a read that tmux cut gives no name and no limit. A limit used up is in `@thm_needs`, and so is a full context.
The signs are `@cockpit_icons`', the dot between the parts too. The colours follow the terminal's light or dark as the board's do, and `NO_COLOR` takes
them off. They go out as 256-colour codes, the nearest of each (`near` in `tui/src/theme.rs`): Claude Code turned 24-bit ones into
less near ones in a run on 2026-12-29, and the red came out pink. The options ride in the verb's one tmux
call. A background worker may ask no tmux, so its line has the shipped warning lines and no colour.

`skills 3 · mcp 2` at the end are the skills and MCP servers the session used, each name once (#3238). A skill counts when Claude
called it or you typed it as `/name`, a custom command too, and a server when a call of one of its tools worked or you typed one of its prompts. A
refused or failed call does not count, nor one of a subagent, nor a skill that is installed and was not used. A 0 is not shown.
The used plugin (`tui/src/hook/plugins/used.rs`) writes a line at each name's first use to `used/<session_id>` in the state folder's
`tmux-cockpit/`, and the verb reads that file. So the numbers stay after `/compact` and in a resumed session, and start at 0 after `/clear`
and in a fork, which have a new session id. A file that took no new name for 30 days goes at the next `SessionEnd`, and the count starts again.
A typed skill needs the `UserPromptExpansion` hook. Until `install.sh --hooks` has run again, typed ones are missing from the number,
and `install.sh --check` names the hook.

Each limit is a link (OSC 8) to `cockpit:accounts`, and `skills` and `mcp` are links to `cockpit:used`, with their words underlined. tmux
keeps the address as `#{mouse_hyperlink}`, and cockpit's root `MouseDown1Pane` presses the menu's `y` or `u` for that pane. Claude Code
sets the links' ids itself, so only the address tells them apart. The verb draws them only while `@cockpit_links` is `on`, which a load sets when
that key is cockpit's, and tmux's `mouse` is on.

The menu's `Skills and MCP servers…` row (`prefix + a u`) lists them for the pane, in the order of first use: each one's name, whether
Claude or you used it first, and how long ago. Typing searches the list, and a tap only selects a row.
It says so when that session has ended, when `@cockpit_plugin_used` is not `on`, and when the file can't be read.

The verb never blocks
or errors at the agent: an unparseable payload or a writer
that stalls is a silent no-op within a bounded read, the same contract
`agent-state` holds for hooks. Of a payload with text after its JSON value, that value is read.

It also records the 5-hour and weekly allowance from the payload's `rate_limits`
in `@panestate_rl`, which the board draws on the tile
(docs/contributing/tui-code.md, `allow`, #1600). The value is
`<minute>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`: the
minute it was read, then each window's used share in whole percent rounded up, from
0 to 100, and its `resets_at`, all times in epoch seconds. A window the payload lacks is `-_-`.
Claude Code sends `rate_limits` only after the session's first answer, and only on some
plans. The status line page says it "appears only for claude.ai Pro, Max, and Ultra
subscribers, or behind a Claude apps gateway that sets a spend limit for you"
(https://code.claude.com/docs/en/statusline, "Fields that may be absent"). The verb reads its
`five_hour` and `seven_day` windows, not the gateway's `spend_limit`. A payload that carries a
context figure and neither window unsets the option.

The payload doesn't say whose limits it has or how old they are, and it repeats those of the last answer. So the option and
the account's file get them only from a line that shows a new answer, and only when they are surely of the pane's login (#3254):

- the account mod bills the pane to no other account, and
- an answer came since that last changed. `@cockpit_rl_from` holds what the session's last line showed,
  `<session id>_<time>_<used 5h>_<reset 5h>_<used 7d>_<reset 7d>`, where the time is the payload's `cost.total_api_duration_ms`,
  the "Total time spent waiting for API responses in milliseconds". It starts with `own_` once an answer came on the login. Each
  write that changes the bill unsets it in the same call, as a switch, the mod's `held` and a new claude's `SessionStart` do.
  A new session in a pane that had no bill gets the mark of a session with no answer yet, `<session id>_0_-_-_-_-`, in that call instead.
  The `own_` stays through a `/clear`, so the limits do too.
- the line shows a new answer: its time is higher than the mark's, or a window has another share or reset under the same time. The
  second is for a request that is refused because the limit is used up. No run has shown what Claude Code sends then, nor whether
  such a request adds to the time. A line that is drawn again, as when the permission
  mode changes, repeats both, and a write would make its old limits look new. A session's first line has nothing to be compared
  with, as `/clear` and a new claude start the time at 0 again and a resumed conversation may bring old limits, so it counts from the
  next answer on. Only a new session with the mark of its `SessionStart` counts from its first answer.

The mark moves to a new answer, and `@panestate_rl` gets its limits, only after the account's file has them. So when Claude Code
cancels a run between the two, or tmux does not answer, the next line files that answer. This is one tmux call more, only for a
line that shows something new.

The toolbar shows limits by the same rule, and the board draws none on a pane with a bill. A new session's limits come with its first
answer. Where a bill or the account mod's mark `held` was on the pane, in a resumed session and after a restart by cockpit, the first line only sets the mark, and the limits
come with the first answer after it. A payload with no such time never counts, and
`tui.log` says so once for each claude.

It also writes the session's name to `@cockpit_title`, the title the
status line and the pane border show for a pane with no description (#2091, #3064), the board's rows for one with no description, and its tiles for one with no name either. The name is the payload's
`session_name`, which the status line page gives as "Session name. Uses the custom name set
with the `--name` flag or `/rename` when one exists, otherwise the AI-generated session
title. The default display name, such as `my-app-3f`, doesn't populate this field. Absent
when the session has neither a custom name nor an AI-generated title"
(https://code.claude.com/docs/en/statusline, "Available data"). A payload with no name unsets the
option. The verb drops each code point below 32 from the name, a newline among
them, and keeps 120. A name that ends in `;` is written whole (#1908). The read rides in the
verb's one tmux call, with a context figure or without one: a run whose name the pane holds makes
that one call, and a new name or a name gone adds one more, its set or its unset. A payload with
no context figure yet, as early in a session, still writes the name.

The payload's `pr` goes to `@cockpit_pr` in the same way: read with the name, and written in a call of its own only when it changed
(#3439). The page says that the field is "Absent when not in a git repository, until a pull request or merge request is found, or
once it merges or closes". So no `pr` means two things, and the pane writes `none` only for a folder and branch it named one for
before. After a switch of the branch a line can still have the one of the branch before. So a number that the pane holds for
one branch and folder is not taken for another. `tui/src/data/pull.rs` has the rules, and [board.md](../board.md) says what the board shows.

The name is one the user gave with `--name` or `/rename`, the pane's name, which cockpit gives the session
(#3151, "A session has its pane's name" below), or a title Claude Code generates from the first prompt
(https://code.claude.com/docs/en/sessions, "Name your sessions"). Claude Code generates none for a session that
has a name. The verb takes the name cockpit gave, the one in `@cockpit_titled`, as no title, and so any title that
is the pane's name in other letters or with spaces, since the pane shows it already. So a pane with a name and no description shows its folder on the status line and the border. The board shows the name alone.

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
`tmux-cockpit/accounts/<name>` under the state folder, by the same verb.
The account is the one the board names for the pane, from `@cockpit_cfg` and the config
folders the accounts are (docs/accounts.md, "Accounts"). With a single account the tile names
none, but the reading is still kept under it, so the accounts picker shows it. A pane on no account
keeps nothing there. Nor does any pane while `accounts/` is a link, another user's folder or one
open to others (`store::own_leaf`, #1921).

The accounts picker writes the same file from `claude -p /usage`. A reset of `-` there is a window of which nothing is
used yet. `accounts/<name>.model` beside it is the limit of one model: the second it was read, the share, the reset and the
model's name. `accounts/<name>.ask` is the lock by which two pickers ask an account once.

`accounts/<name>.closed` beside it is the account's plan limit, which the account mod saw answered on
a billed pane (#3089): the unix second it opens again, then the organization and the email of the
login the account's folder had then, a line each, 0600 and written whole. It closes nothing once the
folder has another login. Nor does a time past, or more than 8 days ahead. Nor does a file that
cannot be read or lacks a line, and the log says so. Nothing removes it, and the next limit writes
it again.

Claude Code runs one `statusLine`, so `install.sh --hooks` sets cockpit's (the
`statusLine` key of `examples/claude-hooks.json`) only in a `settings.json` that has
none. One that is there stays, and the run says so. Only `scripts/agent-context`
writes the usage reading and the title, so a status line of your own writes them only if it runs
that script. `install.sh --hooks --wrap-statusline` makes it do so: `agent-context --pass` runs
first and hands the payload on to your command's stdin (#2115, [install.md](../install.md)).
`install.sh --check` warns on a folder with no `statusLine`, and its row is a skip, no fault, for
one of your own that is not wrapped. `--hooks --remove` takes cockpit's out again, or the wrap (#1813). Once wired,
both example configs show an `NN%` warning on a window's tab once its active
pane crosses 80% fill, ahead of the compaction that would otherwise land
unannounced.

## Which commands count as an agent

One option, read by every format:

```tmux
set -g @cockpit_agents "^(claude|codex|aider|cursor|opencode|gemini|crush)$"
```

That is the list when you set none, so there is nothing to do
unless you run a CLI it does not know. Then set your own **before** the
`run-shell` line and everything follows, from the next reload on.

Under the hood the formats match a derived **glob list**
(`@cockpit_agents_glob`, `|claude|codex|…|`), not the regex: tmux recompiles a
`#{m/r:}` regex on every evaluation, measured at 32 to 36 µs per test, 25 tests
per config, and switching to glob matching cut the whole status redraw by
2 to 3×, with byte-identical rendering. Each load makes the glob list from
`@cockpit_agents` and overwrites it, so set only the option (#3114): a
glob list from your config is replaced, and the load says so. A plain
`^(a|b|c)$` value converts. Anything fancier gets a message, and cockpit's own
list counts. The one
semantic difference: a `pane_current_command` containing a literal `*` would
false-match under glob. No real process name does. Every match is `#{m/i:}`,
so an entry matches the command in any case (#508).

An empty `@cockpit_agents` counts as unset.

## Stale state

Hooks cannot fire if an agent is killed or crashes, so `@panestate` can outlive
the agent it describes. The formats therefore believe it only while the pane runs an agent,
by the command that tmux names it by (`@cockpit_is_agent`).

The one exception is a question. A `needs-input` shows behind any program when the pane's hooks
named a claude there (`@cockpit_claude_pid`), as after ^Z or behind `less` (#3036). When that claude
was killed, its question stays until a poller's tick or a sweep ends it. That is up to 10 seconds by default, or the
seconds that `@cockpit_bg_poll` sets. With `@cockpit_bg_poll off` it stays until the next prompt,
`Stop` or session start of a claude in any pane, or the next sweep, which has no upper limit.

The review state is per-pane for the same reason. `@cockpit_review`
(`pending` or `sent`), `@cockpit_review_queued`, `@cockpit_title` and
`@cockpit_session` are all pane options, so a killed pane takes them with it
and no `◆` can outlive the agent it counted. An agent that merely exits leaves
its pane behind, so the `SessionEnd` hook clears the two review ones itself, and
deletes the tmux buffer the queued review waits in: a queued review nobody can
drain, or a pending mark on a pane with no agent in it, would otherwise keep
counting toward `◆N` forever.

A Stop whose `tmux-review --delta` cannot tell leaves the `◆` as it was and says why in
the pane option `@cockpit_review_err`, as the poller does in `@cockpit_poll_err`
([Agent view and background jobs](#agent-view-and-background-jobs)): `the diff cannot be
read` (exit 2: the diff, the pane's work dir or its repo),
`cockpit-tui failed: <why>. Try again, or press prefix R` (exit 2: cockpit-tui's pane listing
failed, or `cockpit-tui is too old. Run make tui in <folder>` for a board with no listing, #2718), `tmux-review cannot load` (exit 3), `tui_refusal`'s line (exit 5: no
board that runs, or one below `TUI_MIN`, #2146),
or `tmux-review cannot run (exit N)` (4 with no state folder, 126, 127 or a
signal). With such a board the `◆` no longer follows the pane's tree from `@cockpit_dir` or
its cwd: it stays as it was, and the reason is said once. A message
on the status line says it once per new reason, and the next Stop that reads the diff unsets the
option (#960). Nothing is written while the reason stays the same.

## States

Exact text. All lower case, no exclamation marks. The `cockpit:` prefix appears
only on `display-message` output, never inside the board, where the frame
already says who is talking.

**An agent with no state yet:** a pane the board counts as an agent (its
command, a version-shaped name, its process tree) that no hook has marked and
whose transcript says nothing draws `· idle`, with no age, since unknown is never
drawn as done or running. Its row says `idle`. A program other than a shell in front of a
claude, or an agent after one that ended, says `no known state` in its place (#2976, #3009).

**An agent Esc stopped:** `@panestate` says running, since Esc fires
no hook, but the transcript's newest turn row is the interrupt marker, a user
row whose text starts `[Request interrupted by user`.
The board draws it `· idle` as well, and `--json` and `--rows` say the same, without
writing to tmux. A newer prompt, assistant row, tool_result or `<task-notification>` in the
transcript makes it running again, and so does a message from another Claude
session. A caveat, an attachment, a system row, a local command or shell mode
does not. Enter after an interrupt sets `running` before Claude Code writes the
prompt row, so the pane reads idle until that row lands: at most the transcript's
write lag plus the board's 1 s tick.
Needs-input, error and done stay the hooks', and a pane bound to a background job keeps
the poller's state.

**No agent panes:** in place of the rows the board says
`No agents yet. Start claude in any pane, and it shows up here.`

**tmux not answering**, in two stages, never an instant blank screen. A read
that fails, or none arriving for 3 s, keeps the last-known rows and the line above them
says `not updated for 34s`, counted from the last good read. A tmux call that does
not answer in 2 s (`TMUX_WAIT`) is killed and fails its read, so a tmux
that is hung when a read starts fails it at 2 s, and the reader is free for the
next one. The tile previews, which the same worker reads right after the panes,
wait the same 2 s: a preview call past it is killed, its tiles show a
failed capture for that read, and the worker is free for the next one. After
30 s or three consecutive failures these lines cover the last rows. `^L` asks again.
It names the tmux call the newest read failed on: `tmux did not answer
list-panes in 2 s` when the call was killed at its wait, `tmux list-panes failed:
<tmux's words>` when tmux refused it or could not be reached, and `tmux cut the pane listing
three times` when tmux's format time limit cut each of the read's three listings (#2718). After a
cut listing the second line ends at the age, `The rows are from 34s ago.`, as tmux answered every
read. A failed read leaves the board as it was: the last agents in their order, a confirm with its
rows held, and an open question popup. While a read hangs
and none has failed since the last good one, it says `tmux is not answering`:

```
  tmux did not answer list-panes in 2 s
  The rows are from 34s ago. The server may have exited.

  ^L retry  ? keys  esc close
```

When no read has worked since the board opened, there is no age and no tile
to vouch for. The lines come as soon as the first read fails, at 2 s for a hung
tmux, or after 3 s if the read hangs elsewhere, and say only that, after the
same cause:

```
  tmux list-panes failed: error connecting to <socket> (No such file or directory)
  No read has worked yet.
```

**Run outside tmux** (`$TMUX` unset and no `COCKPIT_TMUX`): no TUI at all, one
line on stderr, exit 1. A usage error must not raise a full-screen app you then
have to work out how to leave.

```
cockpit-tui: no tmux server — run this from inside tmux, or set COCKPIT_TMUX
```

**Loading:** a frame is drawn *before* the first fetch, so the popup is never a
black rectangle while `claude agents --json` takes its measured 380 ms.

```
  Reading the agents…
```

**No transcript for a pane:** the tile still renders, the preview is the
fallback. `doing` reads `—`, `said` is omitted rather than printed empty. Never
the word "unknown".

**A transcript that cannot be read:** `doing` reads `transcript unreadable`,
once, for that tile only, and the errno goes to the log. One unreadable file
must never take the screen.

**Under the floor:** below 40 usable columns or 8 rows the board refuses to draw the
rows. Better than a row that lies about which agent it names. It draws the card that all
of cockpit's screens share: `Make the window larger or rotate`, and `esc close`. Under it
only `q`, `esc` and `^L` act. Any other key is dropped, since nobody can see what it would do.

**`a` on a tile that is not waiting for you:** one line in the footer row for
2 s, replacing the key hints.

```
 work:2 is not waiting for you — Enter opens it, /btw asks it while it works
```

**No binary, or a non-zero exit:** one `display-message`, exit 0, never a broken
popup. `prefix r` opens the same board.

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
fleet) until its first tool call, 6 s on a live team. The wake flips `done` or `behind` (or
no state) to `running` and leaves a blocked or errored lead exactly as it is.
It writes none of the pane's own part, such as `@cockpit_fg`: the lead's next
tool call's hook does. A state call tmux refuses or does not answer is shown on
the client, as `hook_run` shows any failed hook verb.
Measured with in-process teammates (the default). In split-pane team mode the
hook lands on the teammate's own pane, so an idle teammate may read `running`
until its next turn.

## Subagent count

At every `Stop` in a pane, the pane-state plugin writes `@cockpit_subs`, the number of
`background_tasks` entries of type `subagent`. At 0 the option is unset. It is written whether or not the
pane's state changes, so a sticky `needs-input` pane still takes it.

- **Cleared** by the pane-state plugin's `off` at `SessionStart` (`startup`, `resume` or
  `clear`, as a new process runs no subagent) and by its end at `SessionEnd`, under `sub-end`.
- **Not cleared** at `UserPromptSubmit`. A background subagent reporting back
  fires one while the others still run, and so does a prompt you type while
  they run. It is not cleared at the idle notification either, because the lead
  idles while its subagents work.
- `compact` keeps it: compaction does not stop a subagent, and the next `Stop`
  rewrites the count.

## What still runs

Three pane options say what the state word cannot. `tui/src/behind.rs` has their forms.

`@cockpit_turn` is `<start> <end>` in unix seconds. The end is `-` while the turn runs, and the start is
`-` when no hook saw it. A prompt writes a new start. The wake by a task that ended keeps the old one,
as the work goes on. `Stop`, `StopFailure` and an interrupt write the end. In `behind` the circle and the time of the tabs, the
borders and the board count from that end, or from the newest start in `@cockpit_behind` where that is later or the end isn't known.

`@cockpit_opened` is the unix second when a terminal last came to the pane, from another pane, window or session or from
the board. It is written only while the pane is `behind`. The board and the tabs stop the blinking of a circle by it.

`@cockpit_unseen` is the unix second at which the person's last turn ended, for as long as they have not looked at the
pane. The `unseen` plugin of the hooks writes it at the `Stop` (`tui/src/hook/plugins/unseen.rs`). It goes when

- someone opens the pane, comes back to a terminal that has it in front, or closes the board over it (`@cockpit_seen_mark` in cockpit.tmux).
  A pane that comes in front as another one ends by itself counts only with a key in that session in the last 10 minutes
- someone marks it on the board, or has the agent's screen there for 2 seconds, with a key or a tap on that board in the last 10 minutes (`Looked` in tui/src/board.rs)
- the person sends a prompt
- a new session starts in the pane, but not when an old one goes on

The board brings the agent up by it 5 hours after its last turn (`Pane::calls_back` in tui/src/data.rs).

It is not written when the person looks as the turn ends: the pane is in front in a terminal with the focus, where they
pressed a key in the last 10 minutes. It is not written either for a turn that is another agent's work. `@cockpit_asked` is
`agent` during such a turn and after it, until the next prompt. `@cockpit_agent_tasks` has the helpers and
commands that such turns started, as `<id>` or `<id>/<name>`, the newest 1000 bytes. The same entry with a `=` after it, later in the
list, says that a helper is the person's since.

Someone who reads the answer where it stands, without a key for 10 minutes before the turn ended and none there after it,
and then opens another pane keeps the mark, as the hooks name the pane they come to. That agent comes up once.

| The turn began with | Whose work it is |
|---|---|
| a prompt of the person's, typed or sent from the board or the panel | the person's |
| another agent's message, or cockpit's word that such messages wait | the other agent's |
| such a message while a turn of the person's runs | stays the person's |
| a prompt of the person's while another agent's turn runs | the person's |
| another agent's message, and in that turn the person answers a question or a plan, or refuses a call | the person's from then on |
| a review of the person's that waited for the end of a turn | the person's |
| a report of its own subagent or teammate, or the end of a background command | that of the turn that started it |
| the same, and a turn of the person's wrote to that helper since | the person's. Another agent's message to a helper of the person's does not take it over, as the person may still wait for its answer |
| the same with an id that no such turn is known to have started | the person's |
| a schedule, `/loop` or anything else | the person's |

`@cockpit_behind` is what still runs, with `|` between two entries: `<kind> <start or -> <id> <words>`. A `+` after the
start says that no hook saw it, and that it is when cockpit first saw the entry. The kind
is `shell`, `agent`, `teammate`, `monitor`, `workflow` or, during a turn, `call`. The words are the task's description as
Claude Code gives it, cut to 40 characters, with secrets hidden. The entries stand in the order of time, and one with no
start after the one that the `Stop` lists before it. It holds the 16 newest or 1000 bytes, and `more - - <number>` before them for the older ones. After such a cut the next `Stop`
gives a task that the record doesn't name no start, as it can be an old one.

- A tool call that starts a background shell and a `SubagentStart` add an entry with its start at the end while the
  turn runs. Past 2500 bytes the oldest entry goes for it, and `more` says so. The `Stop` rewrites the whole list from its `background_tasks` and takes the starts from there.
- An agent is a `call`, one that the turn waits for, until the result of its `Agent` call says that it is a
  subagent in the background (`async_launched`) or a teammate (`teammate_spawned`).
- `SubagentStop`, `TeammateIdle`, a `StopFailure` that names an agent and a `TaskStop` take their task out, and so does the poller for a task stopped
  in the tasks dialog. When a teammate's end or the poller empties the list, `behind` becomes `done`. After a
  subagent's own end the pane waits for the wake.
- `SessionStart`, `SessionEnd` and a restart by `accounts switch` clear it.
- Esc fires no `Stop`, so no hook lists what is left. It ends the `call`s. Shells, teammates and subagents in the
  background live on: in recorded sessions (2.1.358) shells and subagents that ran at an Esc reported their end later.
  Each task whose end the transcript already holds goes too, and the pane is `behind` when an entry is left, else idle.
  With no mod to tell of the Esc, the idle notification does the same.

`@cockpit_mates` holds the ids of the session's teammates. Claude Code lists a teammate at every `Stop`, idle or not and
under another id, so only a `teammate` entry of `@cockpit_behind` counts as one at work.

In a turn it is a note for the next `Stop`, and it may still name work that has ended. Only the board reads it then, for
what runs in the background, and takes out what the transcript says has ended (`tui/src/data/fold.rs`).

`@cockpit_quiet` is the unix second of the last thing a running turn did, once that is 12 minutes ago. Only a pane whose own claude runs in front has one: not one that shows a job or the agent view, or that runs another agent. The poller writes it
and unsets it. A new state unsets it too. It goes by the time in the newest `user` or `assistant` row of the pane's transcript and
its subagents', not by the file's time: Claude Code also writes rows of its own while one command runs.

The idle notification (`idle_prompt`), which Claude Code sends 60 s after a `Stop` also while a shell runs,
leaves `behind` as it is. A review for a pane in `behind` is typed at once, as no turn runs. Auto mode restarts no pane
in `behind`, and the switch by hand asks first.

## The board's list of subagents

The board's list of an agent's subagents reads Claude Code's own files, not the hooks:
`<session>/subagents/agent-<id>.meta.json` and `agent-<id>.jsonl`, beside
`@cockpit_transcript` (`<sid>.jsonl` -> `<sid>/subagents/`, used when it still
resolves to a file in the projects tree), else beside the transcript the board
reads for `@cockpit_session`. `data::subagents` caches each file on (mtime,
length), and a pane with no such dir costs one failed `opendir`. A transcript
on a new stamp is read for its first row and its tail: the last 8 KB, read again
as the last 32 KB and then 256 KB while it lacks the newest assistant
row or row timestamp (#2876).

| field | from |
|-------|------|
| `ty`, `desc` | `agentType`, `description`, cleaned by `pick::clean`: a tab is a space, and control, bidi, line separator and paragraph separator characters are dropped (#1887) |
| `kind` | `isFork: true` is a fork. A `teamName` is a teammate. Else a subagent |
| `state` | `stoppedByUser: true` is stopped, even when the newest assistant row is an API error (the user's action wins). Else a TaskStop the [hook log](#subagent-event-log) recorded after the agent's last `start` is stopped, and so is an agent the log has running (a `start` its newest event) that the newest Stop's in-flight set leaves out. Else, when the hook log has the agent, its newest event: `start` is running, but `end-unknown` when its transcript has not been written for 15 minutes (an agent waiting on a permission prompt or a long tool call reads so too). `stop` is done (failed when the newest assistant row is an API error), but idle for a teammate. `idle` is idle. Else (no log, no `start` in its tail, or a `finished: true` written at or after the last `start`): for a finished agent, failed when the newest assistant row is an API error, done otherwise. For any other, `end-unknown` after the same 15 quiet minutes, else running. Finished is `finished: true` |
| `started` | the first transcript row's `timestamp` |
| `active_at` | the newest of the newest transcript row's `timestamp` (else the transcript's mtime) and the agent's last hook event. The age of an idle or end-unknown agent. Not part of the hash |
| `finished_at` | none while running, idle or end-unknown, and for a finished agent with no transcript. Else the `timestamp` of the newest transcript row that has one, else the transcript's mtime. Rows win: a copy or restore moves the mtime, not the rows. A stopped agent takes the later of that and the meta file's mtime (the write that set `stoppedByUser`), since a stop during a long tool call comes after the newest row. With no transcript it is the meta file's mtime alone. On a live session the two agree to the second. Not part of the hash |

Claude Code 2.1.317 sets `finished` when a task leaves `running`, for success and
failure alike, so a failed run that left no API error row reads as done.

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
no server answers within 2 s they write nothing, say `agent-state <verb>: `, hook.sh's
`SCRUB_NO_STATE` and what they did not do on stderr and on the hook's client, and exit 0 (#2358,
#2901). A stalled server shows the line once it goes on. A payload whose `hook_event_name`
names another event than its verb's makes any `sub-*` verb write
nothing, and `hook_run` shows why on each call in tmux (#2119).
A `sub-*` verb whose plugin fails, panics or plans a write beyond its grant exits 0 and prints
nothing: its trace line is the fault's one record. A call appends one JSON line to
`$XDG_STATE_HOME/tmux-cockpit/trace/<session_id>.jsonl`, by `contracts/trace-line.schema.json`,
as `@cockpit_trace` asks: by default for a call with such a fault, with `on` for every call, with
`off` never, so with `off` a fault leaves no sign (docs/reference/options.md, Hook trace). The line
holds the event, the session, each plugin
with its time, folders and switch, and the fault's kind, never its text (#2119). In a tmux pane, a
`sub-*` verb whose server does not answer that read writes nothing, with the scrub off too. A
trace file past 1 MiB moves to its name with `.1` added, and `sub-end` deletes the trace files
unwritten for 7 days. With `@cockpit_plugin_subagent-log` `off` or `observe` the log is not
written (docs/reference/options.md, Plugin switches).

Two more rows say how an agent ended (#403), from `PostToolUse` on `TaskStop` (`post-tool`'s
subagent-log plugin, #2112), and a file beside the log from `Stop` (`sub-reconcile`):

| row | written when |
|-----|--------------|
| `<epoch>\tkill\t<agent_id>` | the model's TaskStop of a plain agent (`task_type` `local_agent`): `tool_response.task_id` is the agent id |
| `<epoch>\tkill-tm\t<name>\t<description>` | a TaskStop of a teammate (`in_process_teammate`, and a shell's or any other task's TaskStop writes nothing): its `task_id` is a task id no file holds, so the row keeps `tool_input.task_id` (the name the model gave, when plain) and `tool_response.command` (the description) |

| file | written when |
|------|--------------|
| `<session_id>.live`: one line, `<epoch>\t<id>,<id>...\t<description>...` | every `Stop`, replacing the last: the payload's `background_tasks`, subagents by agent id, teammates by description (their id is a task id too). Shells are left out |

A description is the JSON string's body as the payload has it, escapes kept, so it holds no
tab, newline or raw quote. One with a control byte is dropped, and so is one longer than Claude
Code sends whole: 1000 UTF-16 units, as JavaScript counts them, each escape one (#1466). A
longer one arrives cut, with `… [+N chars]` after it, and matches no teammate's meta file.

- **Why both.** Claude Code 2.1.318 fires no `SubagentStop` when TaskStop ends a plain
  background agent mid-turn (anthropics/claude-code#92716). For a teammate it does, but that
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
- **Undocumented shape.** The TaskStop payload's `tool_response` is not documented. A change to
  it drops the `kill` rows, and `end-unknown` covers the gap again.

- **Append-only.** One write under `PIPE_BUF` is atomic, so hooks firing side by side lose
  nothing, and a reader takes the newest line per `agent_id`. It is not a counter: `SubagentStart`
  also fires for a resumed subagent and for every message an in-process teammate handles, and
  `SubagentStop` for every turn a teammate ends (#317).
- **What an event says.** The newest event is what the agent did last. A teammate's `stop` ends
  a turn, not the agent, so by itself it cannot tell an idle teammate from an ended one. A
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
  id Claude Code 2.1.331 builds) is written. A malformed or missing id drops the event. The
  dir is made 0700, and one found that is a link, another user's or open to others gets no
  write (`store::own_leaf`, #1921), and the board puts the first such folder on its footer,
  once per run (`hook::refused_dir`). The log is 0600 whatever the umask, a symlink in the
  way is never followed, the payload is read up to the close of its JSON value, on one line or
  pretty-printed (#2340), for 2 s and 256 KB at most, a `Stop`'s for 10 s with no byte bound
(#310, #743), and the hook always exits 0. A
  `cockpit-tui` that cannot run the verb (missing, or older than the scripts) writes nothing,
  and the hook says so on the client on each call in tmux.
- **Install.** The entries come with `install.sh --hooks`. An update needs it rerun
  (the TaskStop row and `sub-reconcile` came with #403), and `install.sh --check`'s `hooks` row warns
  when any is missing. It names, sorted, each event of examples/claude-hooks.json that lacks one of
  its (event, command) pairs ("none for: Stop", "re-run '<checkout>/install.sh' --hooks"), and a checkout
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
  where that config dir is there, and its hint says that agents won't show their state, or that
  `jq` is missing, when no other load hint holds the slot (#1740). `--check` names the events. It reads no
  account folder (`~/.claude-<name>`). `--hooks` adds the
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
`.live` file, each cached on (mtime, len) like every other file. A missing or malformed `.live`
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
SubagentStop). An older one is a resume, and the `start` wins. Seen on 2.1.318 (#387): a
resume (SendMessage to a finished subagent) rewrites the meta without `finished` in the second
of its `start`, and sets `finished: true` again when it ends, so no meta says finished while a
resume runs.

A `kill` row ends its agent as stopped until a later `start` (a resume) of it. The `stop` a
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
An idle teammate that the set leaves out is left alone. Claude Code 2.1.358 lists teammates
between their turns too, but whether it always does is not known. An agent with no record that never
finished ages into `end-unknown` the same way, so a teammate ended before the hooks were
installed does not read as running for good.

## A goal that will not be met

Claude Code's `/goal` is a Stop hook: after every turn an evaluator reads the
transcript and, unless it judges the condition met, sends the agent back in.
There is no cap, and the agent has no way to give up. The only exits are the
evaluator's own "impossible" verdict, which it is told to grant only after
confirming that itself, and your `/goal clear`. An agent that hit a permission
it will not route around ends its turn, is told the goal is unmet, ends it
again, and the pane sits on `running` until you notice (issue #52).

Cockpit-tui's review-gate plugin, under `sub-reconcile`, takes two things off that loop, per
turn (#2112). Each Stop the goal hook causes carries `stop_hook_active:true`. The plugin counts
those per pane in `review/` and at
`@cockpit_rewake_cap` (`set -g @cockpit_rewake_cap 10` is the default, `0`
disables) ends the turn with `continue:false`, which Claude Code honours ahead
of the goal hook's block (2.1.246: the Stop handler returns on a hook's
`preventContinuation` before it looks at any blocking error). And the agent
can concede:

```
review-gate --concede "push denied by the permission classifier; it is your turn"
```

ends its next turn with that line as the stop reason, whatever the count, while the concession is
younger than an hour: an older one is removed and ends nothing. A turn ended either way hands over
no queued review, which waits for the next `Stop`. The plugin makes `review/` 0700 when it creates
it, and keeps no count in one the store refuses. `review-gate --concede` refuses with exit 1 and the
line `review-gate --concede: <why>; nothing recorded` when `lib/tui.sh` or `lib/hook.sh` cannot
load, when the env scrub is on and no tmux server answers for the state folder, and when the board
is one the plugin refuses or older than the plugin. `cockpit-tui concede`'s own refusals pass
through as `cockpit-tui concede: <why>; nothing recorded`, exit 1. Both the count and the concession
are keyed on the pane *and* its tmux server, its socket and its pid, so neither a private `tmux -L`
socket nor the server before a restart can fire either on a same-numbered pane (#3428). Files under
older names, with no server or no pid, are ignored, and the `rm -rf
~/.local/state/tmux-cockpit/review` purge above clears them. Re-run `install.sh` after upgrading:
the `cockpit-concede` skill is a symlink, and a box installed before it has none. That skill tells
the agent when to concede. The goal itself stays set either way, since only Claude Code can clear
it: your next prompt resumes it, `/goal clear` ends it.

`review-gate --concede` hands the line to `cockpit-tui concede`, which names the file by the key the
plugin reads it by (#2112). So it needs the board: a board that is missing, too old or has no
`concede` gets the fix on stderr and records nothing, as does a call out of a tmux pane, one with no
line, no state folder, or a `review/` that is a link, another user's or open to others (the store's
private-folder rule, `store::own_leaf`). Each says why on stderr and exits 1. The line is cut to its
first 400 characters.

`sub-reconcile` walks to the claude above the hook first (#1992), and a nested `claude -p`'s Stop
runs none of it. When that walk cannot read a process, the verb fails with why, which `hook_run`
shows on each such Stop in tmux, and it still runs the review-gate plugin alone for the count and
the concession, since an uncapped chain is the costly failure. The drain, the ◆ and the session id
wait for a Stop whose walk answers. A nested `claude -p` whose walk faults is then taken for the
pane's own: its Stop counts toward the cap, or resets the count with `stop_hook_active:false`, and
reads a concession. A board that is missing, too old or on another hook ABI runs no verb, so the
count and the concession wait for it too.

## Agent view and background jobs

What the poller is, and why a background job needs one, is in
[how-it-works.md](../how-it-works.md#background-jobs-and-the-poller).

A worker's hook exits 0. A job's
`state` maps `blocked` to `needs-input` (the ask is `<name> is waiting for you`), `failed` to
`error`, `working` to `running`, `done` to `done`. Anything else is idle.

**The worker's wake (#2255).** A job's start, each of its prompts and each turn's end run the
`wake` plugin in its worker, with no tmux call: out of a pane the hook reads no option.
`SessionStart` and `UserPromptSubmit` run it through `agent-state session` (#2112), and `Stop`
through `sub-reconcile`. The plugin pokes each poller's FIFO in `tmux-cockpit/wake/` under the
worker's state folder (docs/contributing/tui-code.md, "The poller's wake"), so the poller reads
the job at once and not at its next tick.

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
prints the line's first `·`, or one before a line that has none, as an OSC 8 link to `cockpit-job:<session_id>`, only for an id that is
`[A-Za-z0-9_-]{1,64}` whole (`job_mark` in `tui/src/poll/tick.rs`). agent-context takes a run for a
worker's when `CLAUDE_JOB_DIR` is set and `TMUX_PANE` is not. A spike on Claude Code 2.1.340
(#2255) found `CLAUDE_JOB_DIR` set, with `TMUX_PANE` unset, in the status line run of a
`claude --bg` job, of one shown by `claude attach`, of one sent from agent view and of a
spare, and unset in a pane's session, in a session outside tmux and in one under tmux with
`TMUX_PANE` unset. A pane on a tmux server started from a worker's shell inherits
`CLAUDE_JOB_DIR`, so a run with a pane is a pane session's. A run that is not a worker's
prints no marker, and one with no pane prints nothing. A worker with no usable board prints no line:
it may not touch tmux to say why. The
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
the pane has no `@cockpit_session`. The board reads J's session in its place and shows J's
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
pane change (`window-linked`, `pane-moved`, `pane-exited`, `session-closed` and the rest), after the
debounce, so a burst starts one. An agent-view notification starts it too. A start is a
compare-and-set on the slot, so a second one exits. It stays for as long as the server
does and leaves when the server goes, unless a start replaces it (below). It does not leave
when no job exists, because
nothing a job does can start it again, and an agent that begins a viewer in a shell
fires no window event. `@cockpit_bg_poll` is the seconds between its ticks, 10 when
unset. An empty, invalid or `0` value, or one past 2^64 - 1, is 10. `@cockpit_bg_poll off`
never starts it, and neither does a sweep or notification run with `COCKPIT_NO_AUTOSTART`
set, the switch for tests and probes
(docs/contributing/testing.md, #1111). No foreground hook starts it, so a plain `Stop` costs what it did.
The start runs it with `COCKPIT_LOG` set to the log `tui_log` names (`scripts/lib/xdg.sh`,
read from `TMUX_COCKPIT_DIR`, the plugin's folder that the config load sets in the server's
environment), so its lines go where the board's go: `COCKPIT_LOG` when the server's environment
holds it, else `tmux-cockpit/tui.log` in the server's state folder (#2544). With no lib there,
or no state folder, it runs no poller and says why in `@cockpit_poll_err` (below).
The default poller also runs the timed layout save every `@cockpit_layout_interval` minutes
(docs/layouts.md, "Layout saves"), from the same one tmux read a tick.
A start also replaces a poller that runs a board an update replaced (#2844). Such a poller's
`/proc/<pid>/exe` names a file with no name left on disk, as the update put a new file at the
board's path. The start counts it only when the file at `COCKPIT_TUI_BIN` is
the one the start itself runs, so a board still being written, or a path that names no file,
replaces nothing. A board at another path, as another checkout's, leaves a poller alone while
its file is still on disk. No signal is sent: the new poller's claim takes the slot, and the old
one sees another pid there at its next tick and leaves, within `@cockpit_bg_poll` seconds.
Its release leaves the new poller's slot and wake FIFO alone, and takes back a read error it
wrote, which the new poller never wrote (#2009). That take-back is the old binary's own code, so
it holds from the update after this one on. The two can overlap for longer than those seconds.
A tick whose interval read or pane list gets no answer from tmux ends before it reads the slot,
so an old poller whose reads keep getting no answer runs on until one is answered. The leaving
holds for a poller built since #2361, whose tick reads its slot. A board on a file system that
keeps an open file's name after its removal, as NFS does with its `.nfs` files, keeps a link,
so a poller of it is not seen as replaced.

**One poller per config dir.** A pane's hooks run with the `CLAUDE_CONFIG_DIR` its `claude`
uses, so each hook records it on the pane as `@cockpit_cfg`, and a pane on another dir is
polled against that dir's agents by a poller of its own, in `@cockpit_poll_pid_<cksum>` beside
`@cockpit_poll_dir` with the same `_<cksum>` suffix. The dir is compared as `claude` got it, never normalised or
resolved: two spellings of one dir give two pollers, which is harmless. A dir that ends in `;`
is recorded whole. One with a control character in it, a byte 0x00-0x1F or 0x7F in any locale,
cannot be: its pane is left on the default dir, and the default poller polls it, which
`@cockpit_poll_err` says. The hook also marks that pane `@cockpit_cfg_unseen bad`, so the board
names no account for it (#1601). A dir that is not UTF-8 cannot be recorded either: cockpit-tui's
hook refuses it as it refuses a control character, and the pane is marked the same way
(`tui/src/panestate.rs`, `Own::from_env`, #2401). A UTF-8 locale's wider control class, which adds
C1 and U+2028/U+2029, does not count: since #2404 a dir holding one of them is recorded and polled
in any locale, where under a UTF-8 locale it was not. A relayed agent notification starts that
poller if none runs (#685). A dir's poller leaves after three ticks with none of its panes, and
a sweep takes back the slot of one that is gone. A start whose run-shell tmux refuses takes
back the dir option it published, unless a poller claimed the slot meanwhile (#2421). One tmux
does not answer in 2 s keeps it, as the poller may still start and claim the slot (#2695). Two dirs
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
any session. When no server answers within 2 s they keep none: each `agent-state` hook verb runs no hook,
says so on stderr and on its client with hook.sh's `SCRUB_NO_STATE` and exits 0 (#2358, #2901), and
`review-gate --concede` says so and records nothing.
`tmux-review` takes the folder the same way, so a review an agent asks for with `--request`
keeps its base where the Stop's ◆ check reads it, and with no server answering it exits 4.
A hook that sees the scrub on and no dir says so in `@cockpit_poll_err`, but only when that
holds nothing else, so it replaces no other message.
Since that option is global, a later hook in any pane that sees the scrub off, or sees a dir,
takes the message back. It takes back only that message (#1429). A hook that sees the scrub on
and no dir also marks its pane, `@cockpit_cfg_unseen 1`, in the same call, and a hook in that
pane that sees the scrub off or a dir takes the mark back: the board then says `account ?` for the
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
read nobody waits on that cannot run, with no `claude` on the server's PATH, says nothing. One a
marked pane waits on is said once in `@cockpit_poll_err`. While it is set, `install.sh --check`
warns with it on its `poller` row and points here, the line above the board's list says
`✕ cockpit: agents may show an old state. Press prefix R. Why: <log>`, and that log has the message (#1738).

**What `@cockpit_poll_err` holds.** One message at a time, from these writers:

- `no claude on PATH`: a read a pane waits on (the list above) found no `claude` on the tmux
  server's PATH. The poller also says it once in a message.
- `COCKPIT_CLAUDE names no program`: the same read, when `COCKPIT_CLAUDE` is set in the tmux
  server's environment and the program it names is not there. The poller also says it once in
  a message.
- `claude agents failed`: `claude agents --json --all` failed or ran past 5 s, on a read a pane
  waits on. The poller also says it once in a message.
- `claude agents gave unreadable json`: its output was not a list the poller could read. The
  poller also says it once in a message.
- `tmux could not read the claude panes' screens`: the one `capture-pane` call that reads the
  job markers failed while a pane waited on it (#2255). That tick binds and unbinds nothing, and the
  next good read takes it back. The poller also says it once in a message.
- `tmux was slow to answer the poller`: a tick's `list-panes` gave no answer in 2 s
  (`TMUX_WAIT`, #2364), or came back cut by tmux's 100 ms format time limit at three reads in a
  row (#2700), while a pane waited on it at the last good scan (#2372). That tick ends, and the
  poller keeps its slot and lists again at its next tick or poke. The next good tick takes it
  back. The poller also says it once in a message.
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
- `the poller cannot read scripts/lib/xdg.sh in TMUX_COCKPIT_DIR`: a start found no lib to name
  the poller's log by, as `TMUX_COCKPIT_DIR` is unset in the server's environment or names a
  folder without it (#2544). No poller runs. It is not said in a message.
- `no state folder for the poller to log in`: a start found neither an absolute
  `XDG_STATE_HOME` nor an absolute `HOME` in the server's environment, and no `COCKPIT_LOG`,
  so `tui_log` names no log (#2544). No poller runs. It is not said in a message.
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
  2 s or coming back cut three times, or listed no pane (#2356). The poller ends, as it did
  before #2356, now says so once in a message and gives the failure on stderr: tmux's words, how
  tmux exited, or that tmux is not reachable. When the tmux server is gone, nothing is written.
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
  leaves after a tick, the slot its own or another's (#2009, #2844). A poller whose read still
  fails puts its read error back, not said again, at its next failing tick if the slot is empty
  then, and never over another writer's message (#1997). So a read error whose cause lasts comes back at the next
  failing tick when another poller takes the same text back, by a good read or by leaving, a dir
  poller that took on the default poller's at its start among them. One left by a poller killed
  with no release stays until a poller started later takes it on and reads well. A read error
  is said only while a pane waits on a read, a marked agent view or a bound pane, so it also
  goes at the first tick where none waits, whether that tick reads or not (#2272). One whose
  cause lasts is said again when a pane waits once more.
- `no wake FIFO for the poller in the state folder`, `tmux gave the poller no server pid`,
  `cockpit-tui could not claim the slot for the poller`, `tmux did not give the poller
  @cockpit_poll_err`, `tmux gave the poller no panes` and the start's two texts above, for a lib it
  cannot read and for no state folder, stay when their poller leaves or none runs. The next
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

Each also goes when the server ends, or by hand with `tmux set -gu @cockpit_poll_err`, and the
board's line goes with it at the board's next good read. A read error whose cause lasts
comes back at its poller's next failing tick.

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

With `@cockpit_switch auto` (docs/accounts.md, "Auto mode"), a `done` or `error` from the
pane's own claude has tmux run `agent-state account-auto <pane>` through `run-shell` (#1604).
That runs outside claude's process tree, so the restart it may make cannot end the hook that
asked for it. The start is a tmux call of its own, made after the state's write is checked, so
`cockpit-tui accounts auto` reads the state this hook wrote. The hook reads `@cockpit_switch` and
`@cockpit_state_cmd` in its one read of the options, and with either unset it makes no such call.

tmux gives up on a format after 100 ms and can then run an empty command with no error, so a
start could be lost and nothing said (#2955). So the text it gets holds no format, and the job
puts `agent-state` in its background and answers `started`. With no answer the board asks again, three
times in all, and then logs `auto mode did not start for <pane>: tmux ran none of it, 3 times`. A
tmux that fails is not asked again, and its words follow the colon. One that does not answer in
2 s may still start it: `auto mode's start for <pane>: tmux did not answer run-shell in 2 s; it may
still do it`. A state write that gets no answer in 2 s may still land, so the start is made after
that too. When tmux has stopped answering, the start so adds up to 2 s to the Stop hook. A hook then
says `cockpit: auto mode may not have started. Look at the agent's account on the board`. The poller,
which starts it after a killed background task, only logs it. `start_job` in tui/src/data.rs does this for each start of auto mode.

A StopFailure whose
`error` is `rate_limit` (<https://code.claude.com/docs/en/hooks>, "StopFailure input") adds
`limit`, so a reading that does not close the account at that point is logged with what it said.
A failed tool's `error` is `running` by then (#1331), a subagent's StopFailure writes nothing
(#1704), and a Stop that holds the pane for background work (a subagent, shell, monitor or
workflow task, #1561) writes no state, so none of them runs it.

`agent-state account-auto %N [limit]` exits 0 whatever happens, as nothing reads its output or its
exit. A second argument that `lib/pane.sh`'s `is_pane`
refuses (`%` then digits only, so `%1x` too) runs nothing: the client reads `cockpit: no agent changed
its account. Why: <log>`, and the log gets `agent-state account-auto: <value> is no pane id, so auto mode moved
nothing` (#2530). It runs the board only after `tui_state` accepts it and `tui_log` names a
log: `COCKPIT_LOG` when it is set, else `tmux-cockpit/tui.log` under the state folder. It runs the
verb with `COCKPIT_LOG` set to that log and its output dropped. Otherwise it says the stale line or
the missing state folder through `hook_fault`. A lib that does not load is said as for the other
verbs. An answer `tui_stale`
reads as a board older than the plugin says the stale line the same way. Any exit but 0 and 1 says
`cockpit: no agent changed its account: <first stderr line>. Change it on the board`. Exit 1 is the
verb's own refusal, in the log alone. Exit 5, `auto-all`'s first failure for one closing edge, says
`cockpit: no agent changed its account yet: <first stderr line>. It tries again by itself` (#2952).
`agent-state account-auto-all <name>` runs
`accounts auto-all` the same way and passes any word on as one argument.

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
switch's subagent count is `@cockpit_subs`, which `done`'s tmux call writes before auto mode starts, so
it is this Stop's. With files to read, `sub-reconcile` may not have written the Stop's in-flight set yet.
An old set can only keep an ended subagent reading as running, never the other way (SubState's
`Stopped`), so the switch refuses and logs why, and the next turn end tries again.

## Auto mode at an account's closing edge

A pane that is idle when its account closes ends no turn. The status line keeps
each account's newest reading, and reads the kept one before it writes (#1603). When the new
reading closes the account and the kept one did not, both read as `cockpit-tui accounts` reads
them (`Said::closed`), it first writes the edge to `accounts/<account>.due`: the time of the try,
whether a failure was said, and its own pid (#2952). Then it keeps the reading. With
`@cockpit_switch` on `auto` it has tmux run `agent-state account-auto-all <account>`, started as at
a turn's end. With the mode off, or on a server cockpit.tmux has not loaded, which has no
`@cockpit_state_cmd`, it removes the file and starts nothing.

`account-auto-all` runs `cockpit-tui accounts auto-all`,
whose first act is to remove the file. It goes on only if it removed it, so of two runs one alone
moves panes. While the file is there and the account is closed, a status line 60 s or more after the
last try starts the run again, also one with no new answer, as a closed account gives none. A new reading that leaves the account open removes the file. Claude Code
cancels a status line still running when it draws the next (<https://code.claude.com/docs/en/statusline>).
A start cancelled so leaves the file, so a later reading goes on from there. When `accounts/` takes
no write, neither the edge nor the reading is kept.

The run takes each pane the board names the account for through the per-pane move. A first reading,
with nothing kept before it, counts as an edge when it closes the account. The status line keeps
a reading with each new answer. A turn's end runs
`account-auto` while `@cockpit_switch` and `@cockpit_state_cmd` are set (above, #1604).
The limits are in docs/accounts.md, "Auto mode".

The status line reads `@cockpit_switch` only at a try, after the reading is kept. A value
other than unset, `key` or `auto`, a read of it that tmux does not answer
(`tmux gave no @cockpit_switch: <why>`), a start that was cut three times or that tmux refused
(`account <name> closed, but its switch did not start: <why>; a later reading tries again`), or one
it did not answer (`the switch of closed account <name>: tmux did not answer run-shell in 2 s; it may
still do it`), is
said once for each edge, as `cockpit: auto mode didn't start for account <name> yet. Why: <log>`, with
that reason in the log. A `TMUX_PANE` that is no pane id, before the
reading is kept (#2358), ends the hook with exit 1, and so does a clock before 1970, with
`the clock is before 1970, so the hook writes nothing`, the dispatched verbs' line, before the
reading is kept (#2351). An unset or empty
`TMUX_PANE` draws no line. With any other value that is no pane id, `%1x` too, the run still draws its
line (#2521). agent-context exits 0 whatever the verb's exit is.

Both decide the mode with the same function, `accounts::is_auto`: the status line before its start, and
a turn's end in the `cockpit-tui accounts auto` it starts.

## Names and projects

A pane's name is unique in its project (#3110), so two projects can each have an `Orchestrator`. A
second one in the same project gets a number. In `tui/src/name.rs`, `holders` is the rule for a
message and for `cockpit-tui pane`, and `beside` with `one_project` the one for a new name.

A pane's project is that of its program's folder, `#{pane_current_path}`: the one a Claude was started in, and
for a shell the one its last `cd` went to. It is the repo's
shared git folder, so all worktrees of a repo are one project, or outside a repo the folder itself
(`project_at` in `tui/src/data/fleet.rs`, no git started). Its name is its last folder, the repo's or the
folder's own. The board shows the project of the folder a Claude works in now, which follows each `cd`, so the
two can differ. A pane's address does not follow it.

- Two folders with the same last name are two projects. `shop/Builder` then fits two panes, nothing is
  sent, and the refusal gives their ids.
- A folder that is gone has no project. Such a pane's name counts in every project when a name is given,
  so it hides no second holder. A message reaches it by its bare name, when no other pane fits.
- A pane keeps its name when its project changes. When two then share one, a message to it is refused.
- A name you typed can hold a `/`. A text that is one pane's whole name and another's
  `<project>/<name>` fits both, so it is refused too.

## A pane an agent named

Each Claude has a name and a description (#3112), and no Claude is asked for them (#3230). A Claude may give
both with `scripts/cockpit-msg name <Name> "<description>"` (#3064), as when the user tells it to. At the end
of a turn that left one out, the `Stop` hook gives the pane one of its own, with no model call:

- The description is the session's title, `@cockpit_title`, cut at a word to 45 columns, else the folder and its
  branch, as `shop on main`. A title that holds a secret is not used. While the description is cockpit's, a
  title that comes later or changes replaces it.
- The name is the first words of the title in CamelCase, up to 16 characters, without small words such as `the`:
  `Fix the checkout tests` gives `FixCheckoutTests`. A word with a letter outside a-z is left out. With no
  word left, or no title, it is the folder's name. It gets a number as a Claude's own does, and stays when
  the title changes, as other sessions write to it.

`@cockpit_role_auto` and `@cockpit_desc_auto` mark the two as cockpit's. The Claude's own takes the mark off,
and so does a name you type. The write tests in its own tmux call that the value is still missing or
cockpit's, so one given meanwhile stays. A failed one is in tui.log, and the next `Stop` tries again. An older
session gets both at the end of its next turn. A layout save leaves cockpit's own out, and after a restore they are
filled in anew.

In some permission modes the command asks you first. An allow rule ends the question
([pickers-and-menus.md](../pickers-and-menus.md)).

The start note says the name an agent or the user set, at a start, a resume, a `/clear`, a fork and after a
compaction, and the description, but not one of cockpit's, which can hold a branch's name. It also says when
another pane of the project has the same name (#3110). These words on the name ask for no command, as the input of
`SessionStart` has no `permission_mode` in the hooks page's example (#3404). After a resume or a `/clear` the note can still
name `cockpit-msg list` for unread mail (#2672). A `claude -p` and a claude another agent started get
no such words and no name, and the command refuses them. A subagent runs its commands in the same claude with
the same environment, so the command cannot tell it apart.

`@cockpit_role_by` marks a name an agent set, with the claude that set it as `@cockpit_claude_pid`
names it. A name with no mark is the user's, and no agent replaces it. The menu's Name this pane is the
way to name a pane by hand: it takes the mark off with the write, which a `set-option` over an agent's
name does not. An empty name there clears both, so the agent may name the pane again. The name and its mark live as long as that claude:

- `/clear`, `/resume` in the same process and a compaction keep them.
- A restart by R or an account switch sets the mark to `kept` before the respawn, and the claude that
  resumes writes its own. A layout save keeps whether an agent set the name (`role_agent`), and a
  restore sets `kept` too, or the claude itself when its start hook ran before the restore named the
  pane. A save from before #3064 does not say, so its names are the user's.
- The `SessionEnd` of the claude the mark names takes both off. So do the poller, for a claude that
  is gone with no `SessionEnd`, one that was idle too, and the start of another claude in the pane.

After a restart whose claude never starts, the name stays until another claude starts there.

The description is what the claude does now, in `@cockpit_desc`, with a mark of its own,
`@cockpit_desc_by`, as the name may be the user's. It lives as an agent's name does. Its text has one
rule, `described` in `tui/src/name.rs`, which the command, the start note and a layout restore go
through: letters and digits of any language with their marks, spaces and `. , : - _ / ( ) + & ? ! '`, on one line of up
to 120 characters. Any other character is taken out, so no tmux style, format or job is in it. What a claude gives
has up to 45 columns. A text with
no word left, or a longer one, is refused, and the old description stays. A restore keeps a longer one of an
older save.

A prompt carries one line that shows the claude its description and asks for a new one if it no longer fits, in two cases,
and only when its own `permission_mode` is `auto` or `bypassPermissions` (`runs_unasked` in `tui/src/hook/event.rs`,
#3404). By Claude Code's [page on the modes](https://code.claude.com/docs/en/permission-modes), read 2027-01-01, those two
run the command with no question. `default` and `acceptEdits` ask the user, and `dontAsk` refuses it. In `plan` it hangs on
settings that the hook does not get. So these, a mode it does not know and a missing field get no line, and a description
can go out of date there. The hook does not know the user's allow rules either. The line comes at the next prompt in one of
the two modes.
Another agent's message and the end of a background task start a turn with a prompt too. A long turn gets no line until the next one.

**The description is old.** The claude wrote it, or got such a line, 30 minutes ago or more. `@cockpit_desc_at` holds that
second. The line starts it anew, so it comes once in 30 minutes at most. A description with no time, as after a restore, is old.

**The branch changed.** The pane's folder is on another branch than it was when the description was written.
`@cockpit_desc_branch` holds a sum of that branch's name. The hook reads HEAD's file and starts no git. A detached HEAD, a rebase under way, a HEAD
that cannot be read and a reftable repo count as no change. The new branch is stored
after the line is printed, so a hook that ends between the two says it once more at the next prompt. An
agent that works in another worktree than its pane's folder gets no line for its branch.

**PR and issue numbers.** After the description the command takes up to 4 of them (#3439), in digits or as `owner/repo#12`. Each call
states all of them, and none given means none. They are kept in `@cockpit_numbers`, and the [board](../board.md) shows them. Cockpit
checks the form alone and never asks GitHub. In a project with a remote `origin` the line above ends with words on them:
which ones the claude named, that they are optional, and that it should look none up. With no such remote it has no word on them.
Besides the command's own answer, no other text for an agent names them.

They belong to the conversation that named them, so its id is kept with them:

| Start | The numbers |
|---|---|
| `/clear`, a fork, `/resume` into another conversation | go, and do not come back with the first one |
| a compaction, a restart by R or an account switch, a layout restore | stay |
| another claude in the pane, or the end of this one | go with the description |

### A session has its pane's name

Claude Code calls a session by a title of its own in its messages and its list of sessions. Cockpit gives it the
pane's name (#3151), so both say `PanelBuilder` for one session. The hook of `UserPromptSubmit`, and of a
`SessionStart` at a startup, a resume or a fork, prints it as `sessionTitle`. The hooks page says of that field:
"Sets the session title, with the same effect as `/rename`" (https://code.claude.com/docs/en/hooks). So a new
name counts from the next prompt on, and so does one after a `/clear`, at which Claude Code takes no title.

The payload's `session_title` is there "when one is set, for example with `--name`, `/rename`, a hook's
`sessionTitle` output", and does not say which. A title Claude Code generated "doesn't appear in
`session_title`". So `@cockpit_titled` on the pane holds the session's id and its title as cockpit left it: the
name cockpit gave, or for a title the user gave a sum of it and one of the pane's name then. The hook reads it:

- No `session_title`, or the one cockpit gave this session: cockpit gives the pane's name, when it is another one.
  When another live session on the machine has the name, Claude Code makes a "`name-word-word` variant" of it (its
  changelog, 2.1.232), as with one `Builder` in each of two projects. `Builder-quiet-otter` still counts as the
  `Builder` cockpit gave. So a `/rename` that only adds two words in small letters that way does not name the pane.
- A new title is one the user just gave, and names the pane as Name this pane does: it is the user's, and no
  agent replaces it. Its words are joined, each from a capital letter, so `login bug` names the pane `LoginBug`.
  The title itself stays as the user wrote it. One that can't be a name, by its letters or its length, or
  that another pane of the project has, leaves the pane's name. Claude Code then shows why, once.
- A title of the user's that the pane met before stays, until the user gives the pane a name in tmux. So the later
  of the two typed names wins. When both came between two prompts, the one from `/rename` does.
- At a resume and a fork a new title is an old one. A fork's stays and names no pane. A resumed session's names the
  pane, unless it has a name the user gave or one that a restart or a layout restore kept. Then both stay. A pane with
  no name gets the title at each resume. One that cockpit gave comes back as the agent's name, which its end took off.
- At a prompt or a `/clear` with nothing kept of the session, as after an update of cockpit, a name the user gave
  the pane stays, and so does the title.
- A `/clear` and a fork give the session a new id, under which the hook writes the option again, also when the
  payload of the `/clear` has no title.
- A payload that was cut before its end, or a title that is no string, does not tell. Nothing is printed.

A name the agent gave and one you typed go at the next prompt. One of cockpit's own waits until
`@cockpit_title` holds a title, as Claude Code generates none after a name, and the pane's description comes
from it. That description then stays as it is. A pane with no name gives none, and
taking a pane's name away leaves the title. A `claude -p` and a claude another agent started get none, and name
no pane. The option is the pane's, for one session, and a layout save does not carry it. So a session that comes
back in another pane, or in its own after another session ran there, has a title that counts as the user's, by the
rule for a resume. It follows no agent's new name, only one the user gives.

## Session identity

`agent-state session` runs at `SessionStart` (`startup|resume|clear|fork`: each can start a
new `session_id`. `compact` keeps it, and runs the verb for the start note, #3064, and the pane's own part), at `UserPromptSubmit` and at `CwdChanged`. It changes no
state. cockpit-tui's hook does the work (`hook session`, #1624), which `agent-state` calls
through `hook_run` with the pane in `TMUX_PANE`. It calls it before its pane checks, as the
`sub-*` verbs, so it runs out of a pane too, as in an agent-view worker, whose start and prompt
then wake the poller (#2112, see [Agent view and background jobs](#agent-view-and-background-jobs)).
A pane argument that is no pane id (`%` then digits only, `lib/pane.sh`'s `is_pane`, so `%1x`
too) is refused: one line on stderr, exit 0, and no hook runs (#2521).
The hook types the payload by its
`hook_event_name`. One that names no event, or an event other than these three, is the verb's
error: it writes nothing, and `hook_run` shows the fault on the client (#2112). The dispatcher
then runs the `session` plugin (`tui/src/hook/plugins/session.rs`, #2112), as it runs the sub
verbs' plugins, so `@cockpit_trace` and `@cockpit_plugin_<name>` (for `session`) hold for it
(docs/reference/options.md, "Hook trace" and "Plugin switches"). Its grant is the pane's options
on these three events, and on
`Stop`, which `agent-state sub-reconcile` hands it: a `Stop` saves `session_id` alone, by the same
rules, and no folder or transcript (#2112). On `SessionStart` it may write `msg/` too, where a
`/clear` links the new session's inbox to the old one's (see
[Messages between sessions](#messages-between-sessions), #2676). It
writes on the pane only when `TMUX` is set too, as in a tmux pane, so a hook outside tmux reaches
no server (#2069). With no state folder it still writes on the pane, and the hook writes no file
and no trace line. Its one read of the pane's options carries the pane's own id, and it writes only
when that id is the pane asked for: tmux answers that read for a pane it cannot find as for no
pane (#2336). Each pane read of a hook ends in the server's pid, which tmux fills for a pane it
cannot find too, while a read its 100 ms format limit cuts loses its end. A read with no pid at its
end was cut, so the hook makes the whole read again, up to three reads in all, each answer taken
on its own (#2704). Only when the third is cut too does the verb write nothing and say `tmux cut
the pane read of %N`. An empty id with the pid whole is a pane that is gone: it is not read again,
and stays unsaid (#2414). The options in that read
(`@cockpit_trace`, each plugin's switch) come from one `show-options -g` that names no option,
a record for every global option: tmux expands a name as a format, and a cut there prints no
record, which would read as unset (#2608). Each record ends in the pid too, and any line without
it, an empty one too, is cut and read again the same way. A third cut is the verb's error `tmux cut
the option read of <names>`, every option asked, so no plugin runs (#2596, #2608, #2704). Each cut
read and each failed verb leaves a line in cockpit-tui's log, `tui.log`, which
[docs/troubleshooting.md](../troubleshooting.md#hooks-and-states) reads (#2699). A read
that fails or is of no pane writes nothing and is the plugin's fault, which the trace line names.
A state write that sets `@panestate` (running, needs-input, error or done) prints a mark right after
the set, `cockpit-mark:<n>:` with `@panestate` as it stands, the pane's id and the server's pid, `:`
apart, `<n>` its place among the call's marks. A mark with the pid whole and no pane id is a pane
gone before the call: the hook says `tmux has no pane %N` and sends nothing again (#810). The
hook reads tmux's answer, so the mark never reaches Claude Code or the board. A cut on
`@panestate`'s own name ends only that set, so the mark shows the old
state. The hook then sends that state's guarded call again on its own, without the pane writes or
the auto-mode run after it. Its test also needs `@panestate` to hold the state the mark showed, so
a newer hook's write of a different state in between stays. It writes only on a test read whole as
1. Its else body only shows: nothing for a test read whole as 0, and for a cut test a mark with
`@panestate` and no pid, so a cut test writes nothing and the call is sent again. Over needs-input the test also needs the asks and the text unset,
as the first call had just unset them: a newer hook's ask writes them before its own needs-input,
which its guard refuses as already there, and its `!` stays. A newer write of the state the mark
showed, as running again after a lost done, is covered, and the next hook puts it right. A mark
with no pid at its end was cut and is sent again the same way. A guard that refuses prints no
mark, and that write is done. Only a third cut is the verb's error `tmux cut the state write of %N
3 times` (#2719). Two cuts in one call, one on the set and one on the mark before its state, are
not healed: such a mark, or a mark cut whole, which prints an empty line, cannot tell whether the
set landed. The hook sends nothing again, and the verb's error is `tmux cut the state write of %N
and its report, so it may not have landed`, a false alarm when only the mark was cut. A cut on
`@panestate_msg`'s own name, written before the guarded call, keeps the older ask's text under
the new `!` (#2719). When the set's name and the unset of the asks or the text are both cut in
one call, the old text still stands, the call sent again refuses, and the `!` stays with no word:
two cuts in one call, accepted. So is a cut on `@cockpit_fg`'s own name in the first call, which
the call sent again does not write: the next hook writes it. A write the mark reports as maybe not landed, and a call sent
again that tmux refuses or does not answer, ends nothing: the hook still sends its other state
calls, the put back and the poller start, then fails. The
poller's writes print no mark, as it writes again on each good read. The
writes that unset `@panestate` (off, a session's end, idle, interrupted, input-ended and gone)
carry no `-q`, so a cut there fails the whole call, and the verb says so.
It reads these fields of the hook payload and writes them with `set-option -p`, which does not
expand formats:

| option | from | saved when |
|--------|------|------------|
| `@cockpit_session` | `session_id` | it is a UUID in lower-case hex, the form the board's resume takes (#1589) |
| `@cockpit_transcript` | `transcript_path` | it is an absolute UTF-8 path with no `..` component, `#`, control character or backslash, and resolves (symlinks followed) to a regular file under `$CLAUDE_CONFIG_DIR/projects`, else `~/.claude/projects`, by a path that passes the same test. `tests/fixtures/transcript-rule.tsv` holds the cases, and the board's reader takes them alike (#1623) |
| `@cockpit_dir` | `CwdChanged`'s `new_cwd`, else `cwd` | it is a whole JSON string naming an existing directory by an absolute UTF-8 path with no control character or backslash, and the agent moved or a new session began (see [Working tree](#working-tree)) |
| `@cockpit_claude_pid` | the hook's own `CLAUDE_PID`, not the payload, as the pid the hook's `/proc` shows for it (#3037), and that process's start time, field 22 of its `/proc` stat, as `<pid>:<start>`, or `sandbox:<pid>:<start>` where the hook's `/proc` does not show the pane's process under the tmux server, as in a container (#3009) | it is a `SessionStart` of a process other than the one it names, or another hook of one that gives the pane a new `@cockpit_session` or finds this unset, as a prompt in a claude that `fg` brought back in front of another in the same shell (#2969), so the two options name one claude. One with no `CLAUDE_PID`, or with one that names no process whose start time can be read, unsets it. Either first unsets `@cockpit_bill`, `@cockpit_bill_file`, `@cockpit_bill_mod` and `@cockpit_bill_said`, which were written for the claude before, but keeps a `loaded <pid>:<start>` mark that names this claude, which its mod may write before this hook runs (#2646). A mark dropped at a prompt is written again by the mod of the claude in front, at its next model request (#2969). The account mod's `loaded` mark names its own claude by its `CLAUDE_PID` and does not read this (#2646). A `SessionEnd` that is not a `clear` or `resume` unsets it, and so does a sweep, a poller tick or a hook at a turn's edge that ends a gone claude's state (#2711), and a state request from another agent in the pane, as codex's hooks send, once that claude has ended (#2976) |
| `@cockpit_agent_cmd` | `#{pane_current_command}`, not the payload | it is a `SessionStart` or a prompt, or none is saved, `@cockpit_claude_pid` names a claude, the claude is not seen behind, and the command is no other agent of `scripts/lib/agent-names`. Every reader asks it whose state the pane holds (`@cockpit_lent`, #3009) |
| `@cockpit_sandboxed` | whether the claude that the hook runs under runs in a sandbox ([accounts.md](../accounts.md#auto-mode)), not the payload: `1` yes, `0` no, unset when the hook cannot tell, as when it cannot name its claude | the hook asks which claude it runs under, as for `@cockpit_claude_pid`, and the answer changed. A `SessionEnd` and a sweep keep it, so the board's `o` can ask before it resumes the session outside a sandbox (#3043). The start of the next claude, or a restart by cockpit, ends it |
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
the event bump the `window-linked`, `pane-moved` and `after-split-window` hooks run, so the session is in a
layout save a second later (docs/layouts.md "Layout saves"). A prompt, a cd or a `compact` in the
same session runs none. The bump is in cockpit-tui's hook, the one place that decides an id is
new or claude launched. It comes after `@cockpit_resume_dir`, so the save
keeps that folder even when the hook stalls past that second. The save at `Stop`
(below) runs the bump too. A missing or refused field leaves the option as it was. The reader
(`data::transcript::file`) takes `@cockpit_transcript` if it still passes that test under a
projects tree, then `@cockpit_session`, then `claude agents --json`. `last_assistant_message`
is never stored: free text in an option is the #289 hazard. `Stop` still refreshes
`@cockpit_session` through `agent-state sub-reconcile` and the same plugin, with the same UUID
test and transcript drop (#315, #2112), and saves only when the pane read is of that pane
(#2336), a cut one failing the verb first (#2414). An id with a control byte inside is refused
there as on `session` (#1624).

A `claude -p` that a pane's claude runs, from its Bash tool or a `!` line, inherits the pane's
`TMUX_PANE`, and its hooks run as an interactive session's do: `claude -p` loads them "as an
interactive session would" ([headless](https://code.claude.com/docs/en/headless), "Start faster with
bare mode"), and "A hook process inherits the parent environment"
([hooks](https://code.claude.com/docs/en/hooks), "Common input fields"). Its hooks would put its
state, its session id and its `Stop`'s ◆ on the pane, so none of them writes there:
`hook session` and `hook sub-reconcile` save nothing for it (#1750), and agent-state writes nothing
(#1992). They tell it by `CLAUDE_CODE_CHILD_SESSION`, which Claude Code sets to `1`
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

A restart (`R`) and an account switch end the pane's claude and start another in its place, and the
old one's last hooks can come after the new one's first (#3070). So the respawn's own call keeps the
process it started in `@cockpit_started`, and every tmux write of a hook, of the status line, of a
request from the pane's own process and of `account-mod` starts with a test in the same call
(`tmux_owned`, `tui/src/data.rs`): while that process is the pane's, it must be one of the writer's
parents. If it is not, tmux drops the call. A test that tmux's format time limit cut is sent again,
three times in all, and then the write fails as any other does (#3446). After a refusal a hook's
verb and the status line exit 4, and `account-mod` exits 3. A pane with no such mark, as one
respawned by hand or before this version, tests nothing.

`agent-context`, the status line, asks the same question before it writes on the pane, in the
verb itself, as a sub verb does. Claude Code sets the variable in "status line commands" too, so a
nested claude's status line, should one run, writes no context figure, allowance or title on the
pane and prints nothing (#2091). It reads its payload first, so that `--pass` hands the payload on
to the user's own status line before any guard (#2115). #2091's run on Claude Code 2.1.337 saw a
`claude -p` run no status line at all. A render starts cockpit-tui
once, for the question, the writes and the line together (#1627). Three rounds of 30 renders each, with
one payload that changes nothing and each tree's release board, took 8.7, 10.4 and 13.1 ms a render,
against 12.9, 14.1 and 23.1 ms when the script ran `jq` and asked the question in a start of its own.
An unset or relative `COCKPIT_TUI_BIN`, as a pane has it, adds one subshell more, the
`cd -P` in `lib/tui.sh` that finds the board. #2121's probe measured it at fd4499cb, with the
variable unset against absolute: 0.434 ms of the 22.411 ms render median, and 0.669 ms per load of
`lib/tui.sh`. That is about 2% of a render, so the lib keeps it (#2121). A pane whose cockpit-tui is
missing, stale or on another hook ABI gets an empty status line, with no context gauge, allowance or
title, until the binary is fixed, and `hook_run` says why on the client at each render in tmux. A
wrapped one still shows the user's own line (#2115). The hooks stop the same way.

`hook session` reads the payload up to the close of its JSON value, on one line or several, and 256
KB at most, as every typed verb but a `Stop`'s reads one (#2340, #2112). `UserPromptSubmit` carries
the whole prompt. `hook sub-reconcile` reads the `Stop` payload as `hook session` does, for the
`background_tasks` after the final message (#2112). Claude sends the ids first. One past the cap, or
cut by it, is skipped and the old value stays. The hook checks the path against the projects tree of
the `CLAUDE_CONFIG_DIR` claude runs with, else `~/.claude` under its HOME, by the reader's rule
(#1623). With `CLAUDE_CONFIG_DIR` set the hook needs no HOME (#1624). The reader uses its own
environment's (usually the tmux server's), then each account's (#1601,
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
`CwdChanged` (a `cd` in the main conversation. Subagents fire none), with `SessionStart` and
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
publishes its name in the same tmux call (`cockpit-tui workdir --set`, [review.md](../review.md),
#2118), and a prompt in the same cwd leaves that value alone. Its next `cd` replaces it.
The first hook of a session records the `@cockpit_dir` it found, empty or not, in
`@cockpit_dir_before`. At `SessionEnd`, cockpit-tui's hook under `sub-end` reads the record
in its one read, clears `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and the record in its
one write, then puts a recorded dir back by `workdir --set`'s rule and write, which publishes its
name (#323, #2118, #2112): a dir set by hand before the agent started stays, and one set during
the session, by the hooks, the agent or by hand, goes. A recorded dir that is gone, not absolute
or holds a control character is not put back: the hook says so on its client and exits 1. A
read of the record that tmux cuts short is made again, up to three reads in all, and only a third
cut writes nothing and says so (#2414, #2704). When the
reason is `clear` or `resume`, a new session follows in the same pane at once, so nothing is
restored and the record stays. That session's end puts it back.
A session killed without `SessionEnd` leaves its record, so the next session's end restores the
value the crashed session found at its start, which also undoes the crashed session's own
writes. A dir set by hand between the crash and the next session is lost, as one set mid-session
is. A session begun before this change has no record. Then the dir and its name go only if the
dir equals `@cockpit_cwd`. A hook whose read of these options was cut short reads them again, up
to three reads in all. A hook cut three times writes none of them and says so (#2414, #2704).

A value is refused, and the old option kept, when it is not a whole JSON string (a payload cut
by the 256 KB cap, or by a writer that died), not absolute, holds a control character or a
backslash, or names no directory. `#` is allowed: a directory may be named `x#y`, and
`set-option -p` stores `#(...)` as written. tmux reads an argument's trailing `;` as a command
separator, so a directory ending in `;` is passed as `\;`.

## Messages between sessions

The agents of one tmux server write to each other with the mod's `message` tool ([mod.md, Message
tool](../mod.md#message-tool)). This part is the store under it and `scripts/cockpit-msg`, which the
mod and a person at a shell run (#1575, #2670, #3406). It runs the board's `cockpit-tui msg`. A session id
here is the UUID in `@cockpit_session`, in the one form the hooks save (lower case,
`board::is_session_id`, #1589), with its dashes dropped: 32 hex digits. A pane whose value has another
form publishes no session. The command runs in a pane of a tmux server: `$TMUX` must be set, `$TMUX_PANE`
must be a pane id, `%N`, and `--session` must be the session that pane publishes.

| Command | What it does |
|---|---|
| `cockpit-msg who` | the sessions that can receive, below |
| `cockpit-msg list --session <id>` | the unread messages, oldest first, and those of one second in the order their envelopes were written: `<msg_id>`, the sender's name and the summary, split by tabs |
| `cockpit-msg read --session <id> <msg_id>` | the body, and marks the message read |
| `cockpit-msg send --session <id> <to> <summary>`, the body on stdin | stores the message. It wakes nobody, as only the mod can |
| `call`, `back`, `seen`, `told`, `untold`, `heard`, `full` | the mod's own: one call of the tool, the line for what waits, which marks each message it names as told (`back notices`: notices alone), whether a message needs no wake any more, the messages it told, those whose line did not get in, the notices a turn took, its limit |

`<to>` is a name or a session id that `who` lists (#1668, #3064). An id wins over a name of that form. Names
are compared as when a pane gets one: without regard to case, spaces, hyphens and underscores. A bare name
means the pane of that name in the sender's own project, and `<project>/<name>`, as `shop/Builder`, the
one in another project ([Names and projects](#names-and-projects), #3110). When the sender's project has
no such name, a bare one reaches the only pane of another project that has it, and the answer says so. The
message is stored for the session the name means at that moment, never for a pane, so a name that moves
later takes no message with it. A send is refused, with nothing stored and the names that can receive, when
no pane has the name, when the name fits two panes, which the refusal lists as `<project>/<name>` with
their ids, and when its pane publishes no session or one that another pane runs too. The summary is one line
of UTF-8, not empty, at most 200 bytes, with no tab, control or bidi character and no line or paragraph
separator (U+2028, U+2029). The body is at most 16384 bytes. A longer one is refused whole. Bodies that were
stored before that limit stay readable.

A read prints the body each time it is asked, and once the body is printed it leaves the empty marker
`msg/<id>/read/<msg_id>`. The envelope must be a regular file, not a symbolic link, of at most 65536 bytes,
and an agent-message version 2: the eight keys the schema requires and no other, and a payload with none but
its own three. Its `msg_id` must be `<msg_id>`, its `to` must be `<id>`, and its `body_ref` must be
`<msg_id>.md`, so an envelope copied under another name, or one that names another message's body, is
refused. The list holds each envelope to the same checks. One that fails is a refusal that names it, and the
list prints no line.

Three options on the receiver's pane tell a sender and the board where it stands. Each but the count starts
with the name of the claude that wrote it, as in `@cockpit_claude_pid`, and counts for that one alone.

| Option | What it holds |
|---|---|
| `@cockpit_socket` | the path of the socket on which that claude takes messages, from its SessionStart hook and, when the pane has another or none, its next prompt's |
| `@cockpit_mail` | `open` when its mod takes wakes, `full` at the limit of 3. Not there: the mod is older or missing |
| `@cockpit_unread` | how many messages it has not read, written after each send and each read |

A `/clear` gives the pane's claude a new session with a new id, so the old session's unread
messages stay in the old id's inbox (#2676). The hook's SessionStart for a clear links the two:
`msg/<new id>.prev` holds the old id as the pane's `@cockpit_session` held it, and a newline. A
link already there stays. A link the hook cannot make, as in a `msg/` the store refuses, is the
session verb's error, said after the pane writes that save the new id, as no later event makes it.
List and read follow the links from the session's own inbox to each
older one. List shows the unread messages of each with its own, and read finds a message in the
inbox that holds it and leaves its marker there. An envelope in an older inbox must have that
inbox's session as its `to`. The walk stops at an inbox with no link, at an id it has seen
already, and at a session a pane of who's list publishes, which owns its inbox again, as after
`claude --resume`. That list holds the panes of the one tmux server the command asks, while the
store is one for every tmux server the user runs, so a session alive on another server counts as
gone here. The walk also stops after 16 links, and a 17th link gets one line on stderr that names
it, as the mail past it is left out. A session a pane of that server publishes shows in no other
session's list. Two chains can reach one gone session, as when a session resumed in a second pane
is cleared there too. Both new sessions then list its unread messages, and a read from either
leaves the marker in that session's inbox, so the message leaves both lists. A link that is a symbolic link, is not a regular file,
cannot be read, or holds anything but one session id in the form the hooks save is a refusal
that names it. A read of a message that is not in the session's own inbox needs who's list of
panes to know which older inboxes are its own. When tmux fails that list or cuts it, the read
says so and reads no older inbox.

A session started again is told of its mail at its start (#2672). Claude Code fires a
`SessionStart` of `resume` for `--resume`, `--continue` and an interactive `/resume`, and only the
first two start a new claude process. So the note speaks of the process only when the hook's
`CLAUDE_PID` names a claude process other than the one the pane's `@cockpit_claude_pid` names. Then
the session plugin's start note reaches Claude Code as `additionalContext` on the session verb's
stdout: `Cockpit, <time>: this session was resumed in a new claude process. Background shells and
sub-agents of the earlier process are not running in this one.` After a restart by `cockpit-tui
resume restart`, the board's R or the command run by a person, an agent or a script, it goes on
`Cockpit restarted it in place.` (#2671). The restart sets the pane's `@cockpit_restarted` to the new
process's `#{pane_pid}`, after the respawn in the same tmux call, behind the same draft gate, so
a respawn that does not run sets none. The session plugin's read says yes only while the mark
equals the pane's `#{pane_pid}`, so it holds for that one process: a mark left on an older
process, or by a resume whose claude never started, says no to the next one. Any `SessionStart`
unsets the mark, whatever process it names. Auto mode restarts through `accounts switch`, which
sets none. The time is UTC to the second, so
Claude Code does not drop a later note as a repeat. A resume in the same process, a resume whose hook names
no process, and a `/clear` get no such sentence, nor do `startup`, `compact` and `fork`. Messages that wait are
not in the note: the mod tells of them in one line ([mod.md](../mod.md#when-an-agent-is-told)). The
dispatcher makes the note once the writes are in, while the pane publishes the new id. When it cannot be
made, the session verb fails with why.

`cockpit-tui msg who` lists the sessions that can receive: one line for each pane that publishes a
session, `<name>`, its description, its project, its work folder and its session id split by tabs, in
the order tmux lists the panes (#3064). A session two panes publish has a line for each. The panes are
the ones the board lists, from one `list-panes`, so a pane of cockpit's own is none of them (#1248), and
`send` looks its `<to>` up in the same list (#1668). `$TMUX_PANE` must be in that list. A pane with no
name or description has an empty field. So has one whose name or description, set by hand, fails the
check a summary has. The project is the one its name is unique in, by
[Names and projects](#names-and-projects), so it is what `<project>/<name>` takes.
The folder is the pane's work folder by the board's rule (`data::workdir::choose`, #1343) on the
fields of that one read. For an agent pane with
no `@cockpit_dir` that holds, the rule also reads the session's transcript file, and its agent test
reads the server's `@cockpit_agents_glob`. Each field that can hold a newline turns it into a space,
so no newline cuts a row short. A row with no end, as tmux's format time limit leaves it, makes the
whole listing read again, up to three times, and a listing cut at each read is refused with
`cannot list the panes of this tmux server: tmux cut the pane listing three times` (#2718). A
tab in a field prints as a space, and a newline or other control, bidi, line separator or paragraph
separator character is dropped. The list is written once every line is known, so a refusal before
that write prints none of it. A write that fails partway, on a full disk say, can leave part of the
list out, and exits 1 with `cannot print the list`.

Exit 0 is done. A refusal exits 1 with one line on stderr, `cockpit-tui: msg: <reason>`. The line
never repeats a `<to>` that failed its check: it shows only in a path under `msg/<to>/`, once it
passed as a session id. A path in the line has its control, bidi, line separator and paragraph
separator characters dropped. When tmux fails, that line says tmux failed, never that no session is
there. With no list of the panes, who, send and list say why:
`cannot list the panes of this tmux server: <why>`, tmux's own words for a call that failed, or
`tmux cut the pane listing three times` (#2718). When the read of the caller's own pane fails, the
line is `cannot read pane %5: <why>`, tmux's own words or `tmux cut the read of pane %5 three times`
(#2325). A usage error exits 2. The mod's `call` answers a refusal as JSON and exits 0. A verb that this
version does not know, as the one an older mod runs, says to run `/reload-plugins` and exits 1. A read writes its marker only after the body is
printed. A read that cannot print the body exits 1 and leaves no marker, and one that cannot write
the marker exits 1 after the body.

The store is `tmux-cockpit` in the state folder: `$XDG_STATE_HOME/tmux-cockpit`, else
`$HOME/.local/state/tmux-cockpit`. As in `store::xdg_dir` (#1508), a relative value is ignored,
and with neither home an absolute path there is no store.

scripts/cockpit-msg sets that folder for `send`, `read` and `list` before the board runs, by
`scrub_state` in scripts/lib/hook.sh, the hooks' rule (#1622). With Claude Code's
`CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the folder is the tmux server's global `XDG_STATE_HOME`, or
HOME's when the server has none. With it off, the caller's own stands. So a session under the scrub
and one without it keep one store, as long as cockpit-msg sees the variable (#1751). With the scrub
on and no server answering within 2 s, cockpit-msg prints hook.sh's `SCRUB_NO_STATE` on stderr after
`cockpit-msg: ` and exits 1, the code of a refusal, and the board
does not run. `who` sets no folder, so it runs as it is. Measured on Claude Code 2.1.332 in two real
runs on 2026-12-01 (#1751): the scrub takes `XDG_STATE_HOME` out of a mod's `$.process.run` child and out of the
Bash tool, and with this rule a sender without the scrub and a receiver under it kept one store. CI tests the
rule with a tmux stub and on a private server.

- `refs/<msg_id>.txt` holds the summary line and `refs/<msg_id>.md` the body: refs, in the folder
  and the shape `contracts/README.md` names.
- `msg/<to>/<msg_id>.json` is the envelope, one line with the keys
  `contracts/agent-message.schema.json` version 2 requires: ids and refs only.
- `msg/<to>/read/<msg_id>` is the empty marker of a message `<to>` has read. Each message has
  its own, since messages are read by id in any order.
- `msg/<to>/told/<msg_id>.<claude>` is the empty marker that the message was told to one claude
  process, so that two wakes for it wake once. It goes when the line that told it did not get in.
- `msg/<to>/name/<msg_id>` holds the name that the message was sent to, for a notice when that agent is closed.
- `msg/<to>/notice/<msg_id>` marks a message as such a notice: how many messages were unread and the closed agent's name.
- `msg/<new>.prev` is a `/clear`'s link from the new session's inbox to the old one's: the old
  session id and a newline (#2676).

The store's own folders, `refs/`, `msg/`, `msg/<to>/` and `msg/<to>/read/`, are made 0700. One
already there must be a folder of this user, not a symbolic link, with no group or other bits, or
the command refuses and names it. A read makes none of them but `read/`, and a missing `msg/`,
`msg/<to>/` or `refs/` means it finds no message. The root, `tmux-cockpit`, holds other files of
the plugin too and keeps the mode it has. A missing one is made 0700, with any missing parent.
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

The SessionEnd hook takes out what is old: a message 7 days after it was first read, an unread one 30 days
after it was sent, and after 30 days what a killed send left, old markers and links that lead nowhere. An
inbox goes once it is empty.
