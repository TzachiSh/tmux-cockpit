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
alone) and runs one request for a line that passes, for its pane,
with stdin from `/dev/null`. A line that fails writes nothing. A line holds at
most 4095 bytes before its newline: one of 4096 bytes or more fills the read and
is refused whole, and what follows the cut up to the newline is dropped, never
read as a line of its own. A string with a backslash escape is refused, since no
value the schema allows needs one. The core always exits 0 and never branches on
`agent`.

Each request runs as `agent-state request <request> <pane>`, which runs
`cockpit-tui state <request> <pane>`: its guard, a test on the pane's current
`@panestate`, and its body are `request_call`'s arm for it in
`tui/src/panestate.rs` (#2112). The names in the table are that file's.

| kind | request | guard |
|------|---------|-------|
| `turn.start` | `wake` | Lifts `done` or an unset state to `running` (`Req::Wake`), and keeps the review mark: only a human prompt clears it, which stays UserPromptSubmit's job. |
| `tool.start` | `running` | Refused when already `running` (`Req::Running`). Entering `running` clears the review mark. |
| `tool.end` | `running` | The same as `tool.start`, whether `failed` is true, false or absent: a tool's failure is not the turn's (#1331). |
| `input.needed` | `needs-input` | Refused when already `needs-input` (`Req::NeedsInput`, the poller's call, `poll_call`), and stamps `@panestate_since`. |
| `input.ended` | `input-ended` | An ask that ended with no answer (#1332). Only over `needs-input` whose `@panestate_ask` is the main thread's, `/<tool>` (#1403, `Req::InputEnded`): it then leaves the pane unset as `interrupted` does (`off_unset`), its ask, key and stamp with it (`ask_unset`, `since_clear`), and keeps the review mark, the review spool and `@cockpit_subs`. It never writes `done`, so the #310 hold stays `Stop`'s. Any other state stays, and so does an ask with another agent's key or none. So `input.ended` cannot end an `input.needed` of the fake adapter or any other adapter: that ask has no key. |
| `turn.end`, `answer` | `done` | Refused on `done`, `needs-input` or `error` (`Req::Done`). A request carries no payload, so no background task holds the pane (a subagent, shell, monitor or workflow): it writes `done`, and it clears `@cockpit_subs` and `@cockpit_bg` first (`subs_clear`). |
| `turn.end`, `refusal` | `done` | The same as `answer`. |
| `turn.end`, `error` | `error` | Refused on `error` or `needs-input` (`Req::Error`). The one kind that writes `error`: a failed tool is `running` (#1331). |
| `turn.end`, `aborted` | `interrupted` | Allowed from any state (`Req::Interrupted`), no colour: it unsets the state as `off` does (`off_unset`), clears `needs-input`'s ask and stamp (`ask_unset`, `since_clear`), and keeps the review mark, the review spool and `@cockpit_subs`, as the idle body does. |
| `session.end` | `off` | The ended-session body (`Req::Off`): clears the state, the review mark, the review spool, `@cockpit_subs` and `@cockpit_bg` (`off_unset`, `ended_unset`). |

No request writes the pane's own part (the agent view's mark, `@cockpit_fg`, the
config dir and the scrub's note) or starts auto mode: the pane's hooks write those.
So `interrupted` and `input-ended`, which no hook sends, no longer refresh
`@cockpit_fg` at that transition, and the pane's next hook does.

`session.end` is not all of an agent's SessionEnd hook. That hook's `sub-end`
reads its payload, and puts `@cockpit_dir` back to the value the session found
and drops `@cockpit_fg`. A request reads no payload, so after a `session.end` both
stay until the pane's next session writes them. The core sends no made-up
payload.

The Claude mod emits `turn.end` with `aborted` and with `error`, and `input.ended`
at a main turn's answer (docs/mod.md). The settings hooks keep the rest, until
#1330 T7 decides whether to move them.

Adding a CLI agent, and who owns each path, is in [contributing/adding-an-agent.md](contributing/adding-an-agent.md).
