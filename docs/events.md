# Agent events

An agent tells the cockpit what it is doing through an adapter. The adapter
turns the agent's own signals into **agent-event** lines and hands them to the
core, which turns each into one `scripts/agent-state` request. The core never
asks which agent sent a line: a new agent needs a new adapter and nothing else
(#1330).

The schema is `contracts/agent-event.schema.json`. Its examples, and the check
CI runs on them, are described in `contracts/README.md`.

## The line, agent-event v2

One JSON object per line, with these fields and no other:

| field | required | shape |
|-------|----------|-------|
| `schema_version` | yes | the integer `2` |
| `agent` | yes | `^[a-z][a-z0-9-]{1,23}$`, the adapter's fixed name: 2 to 24 characters, a trailing `-` allowed |
| `kind` | yes | `turn.start`, `turn.end`, `tool.start`, `tool.end`, `input.needed`, `input.ended` or `session.end` |
| `pane` | yes | the tmux pane id, `^%[0-9]{1,10}$` |
| `session` | yes | the agent's session id, 16 to 64 lowercase hex |
| `at` | yes | UTC, `2026-11-18T09:31:05Z`, an optional fraction |
| `outcome` | on `turn.end` only | `answer`, `aborted`, `refusal` or `error` |
| `failed` | optional, on `tool.end` only | `true` or `false` |

- `outcome` is required on `turn.end` and refused on every other kind.
- `failed` is refused on every kind but `tool.end`. It is information only: no
  state reads it since #1331, and a `tool.end` is `running` whether `failed` is
  true, false or absent. It is kept for a reader that logs or shows events.
- Any other key is refused (`additionalProperties: false`), so a line cannot
  carry an answer, a prompt, a tool's input or a path. `agent` is the one field
  that holds a word, at most 24 characters: the adapter's fixed name, a constant
  in that adapter's code, never derived from a session, project, path or user
  input.
- Ids are opaque lowercase hex. An adapter strips separators: a UUID such as
  Claude's session id becomes its 32 hex digits.
- Kinds are `noun.verb`, lower case, one dot.
- A change to any field bumps `schema_version`, by the rule in
  `contracts/README.md`.

Subagent kinds are left out: a subagent's start can be missing while its
end arrives, and the subagent log already comes from the settings hooks. A
`session.start` is left out too: it fires once per load, never after `/clear`.

## What the core does with each kind

The core is `scripts/cockpit-event`. It reads the lines on stdin, checks each
against the schema's rules in bash (the closed key set, `schema_version`, every
pattern and enum, `outcome` on `turn.end` alone and `failed` on `tool.end`
alone) and runs one `agent-state` request for a line that passes, for its pane,
with stdin from `/dev/null`. A line that fails writes nothing. A line holds at
most 4095 bytes before its newline: one of 4096 bytes or more fills the read and
is refused whole, and what follows the cut up to the newline is dropped, never
read as a line of its own. A string with a backslash escape is refused, since no
value the schema allows needs one. The core always exits 0 and never branches on
`agent`.

Each request keeps the guard it has: its arm in the `when` case of
`scripts/agent-state`, a test on the pane's current `@panestate`. The names in
the table are that script's, unless a row names another file.

| kind | request | guard |
|------|---------|-------|
| `turn.start` | `wake` | Lifts `done` or an unset state to `running` (the `wake)` arm, and the body writes `running` for `wake`), and keeps the review mark: only a human prompt clears it, which stays UserPromptSubmit's job (the `@cockpit_review` unset on entering `running` skips `wake`). |
| `tool.start` | `running` | Refused when already `running` (the `running)` arm). Entering `running` clears the review mark (the `@cockpit_review` unset on entering `running`). |
| `tool.end` | `running` | The same as `tool.start`, whether `failed` is true, false or absent: a tool's failure is not the turn's (#1331). |
| `input.needed` | `needs-input` | Refused when already `needs-input` (the `needs-input)` arm). |
| `input.ended` | `input-ended` | An ask that ended with no answer (#1332). Only over `needs-input` whose `@panestate_ask` is the main thread's, `/<tool>` (#1403, the `input-ended)` arm): it then leaves the pane unset as `interrupted` does (the body for `off` and `interrupted`), its ask, key and stamp with it (the `@panestate_msg`, `@panestate_ask` and `@panestate_since` unsets), and keeps the review mark, the review spool and `@cockpit_subs` (the body's `$idle` test). It never writes `done`, so the #310 hold stays `Stop`'s. Any other state stays, and so does an ask with another agent's key or none. So `input.ended` cannot end an `input.needed` of the fake adapter or any other adapter: that ask has no key. |
| `turn.end`, `answer` | `done` | Refused on `done`, `needs-input` or `error` (the `done)` arm). With stdin from `/dev/null`, the Stop-payload read (`read_stop` in `scripts/lib/hook.sh`, which `done` calls) finds no background task that holds the pane (a subagent, shell, monitor or workflow), so it writes `done`, and it clears `@cockpit_subs` and `@cockpit_bg`. |
| `turn.end`, `refusal` | `done` | The same as `answer`. |
| `turn.end`, `error` | `error` | Refused on `error` or `needs-input` (the `error)` arm). The one kind that writes `error`: a failed tool is `running` (#1331). |
| `turn.end`, `aborted` | `interrupted` | Allowed from any state (the `interrupted)` arm), no colour: it unsets the state as `off` does (the body for `off` and `interrupted`), clears `needs-input`'s ask and stamp (the `@panestate_msg`, `@panestate_ask` and `@panestate_since` unsets), and keeps the review mark, the review spool and `@cockpit_subs`, as the idle body does (the body's `$idle` test). |
| `session.end` | `off` | The ended-session body: clears the state, the review mark, the review spool and `@cockpit_subs` (the `off)` arm, then the body's unsets when `$idle` is empty). |

`session.end` is not all of an agent's SessionEnd hook. `off` does two more
things only when its stdin holds that hook's payload (the read that sets
`ended`): it puts `@cockpit_dir` back to the value the session found (the
`ended` block, which reads `@cockpit_dir_before`), and it drops `@cockpit_fg`
(`fgset`'s SessionEnd form). A recorded folder that is gone is not put back: the dir stays
unset, and the client gets one held message instead (#2118).
The core gives it `/dev/null`, so after a `session.end` both stay until the
pane's next session writes them. The core sends no made-up payload.

The Claude mod emits `turn.end` with `aborted` and with `error`, and `input.ended`
at a main turn's answer (docs/mod.md). The settings hooks keep the rest, until
#1330 T7 decides whether to move them.

## Adding a CLI agent

1. Add `adapters/<agent>/`, or `mods/<name>/` if the agent has an in-process
   plugin API. A plugin name must not start with `claude-`, which is reserved:
   the Claude mod is `mods/cockpit-events/`. It turns the agent's own signals into agent-event
   lines with `agent: "<agent>"`. `agent` is the adapter's fixed name, a
   constant in that adapter's code, never derived from a session, project, path
   or user input. `tests/adapters/fake/adapter.sh` is a worked example.
2. The adapter provides:
   - the pane id and a session id. Ids are opaque lowercase hex; strip
     separators.
   - `turn.start`, and `turn.end` with an `outcome`
   - `tool.start` and `tool.end` if the agent has tools
   - `input.needed` if it can block on the user
   - `session.end` when it exits
3. It never puts agent text in a line. It hands each line to
   `scripts/cockpit-event` on stdin.
4. Add the agent's process name to the default agent list (`cockpit.tmux:60`)
   if it is missing.
5. Add contract rows: the native signal in, the expected agent-event lines out,
   and each line valid against the schema. Add one end-to-end row on a private
   socket.
6. Change nothing in `scripts/cockpit-event`, `scripts/agent-state` or the
   schema. A new kind or field bumps `schema_version`: a request to the core's owner.

## Who owns what

| path | job | owner |
|------|-----|-------|
| `contracts/agent-event.schema.json`, `contracts/examples/agent-event/` | the schema and its examples | the core |
| `scripts/cockpit-event` | reads, checks and maps each line to a request | the core |
| `scripts/agent-state` | the requests, `interrupted` included | the core |
| `tests/adapters/fake/` | a test-only second adapter | the core |
| `mods/cockpit-events/` | the Claude mod adapter and its contract tests | the Claude adapter |
| `docs/events.md` | this page | the core |

An adapter codes against the merged schema and never edits it. A change goes to
the core's owner as a request.
