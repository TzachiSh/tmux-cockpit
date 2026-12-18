# Adding an agent

This page is for adding a CLI agent to cockpit, and says who owns each path an adapter touches.

## Adding a CLI agent

1. Add `adapters/<agent>/`, or `mods/<name>/` if the agent has an in-process
   plugin API. A plugin name must not start with `claude-`, which is reserved:
   the Claude mod is `mods/cockpit-events/`. It turns the agent's own signals into agent-event
   lines with `agent: "<agent>"`. `agent` is the adapter's fixed name, a
   constant in that adapter's code, never derived from a session, project, path
   or user input. `tests/adapters/fake/adapter.sh` is a worked example.
2. The adapter provides:
   - the pane id and a session id. Ids are opaque lowercase hex. Strip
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
6. Change nothing in `scripts/cockpit-event`, `scripts/agent-state`,
   `tui/src/panestate.rs` or the schema. A new kind or field bumps
   `schema_version`: a request to the core's owner.

## Who owns what

| path | job | owner |
|------|-----|-------|
| `contracts/agent-event.schema.json`, `contracts/examples/agent-event/` | the schema and its examples | the core |
| `scripts/cockpit-event` | reads, checks and maps each line to a request | the core |
| `scripts/agent-state` | the request verb, which runs `cockpit-tui state` | the core |
| `tui/src/panestate.rs` | the requests' guards and bodies, `interrupted` included | the core |
| `tests/adapters/fake/` | a test-only second adapter | the core |
| `mods/cockpit-events/` | the Claude mod adapter and its contract tests | the Claude adapter |
| [The agent-event line, v2](../reference/cli.md#the-agent-event-line-v2), [What the core does with each kind](../reference/states.md#what-the-core-does-with-each-kind), `docs/contributing/adding-an-agent.md` | the line format, what the core does with each kind, and this page | the core |

An adapter codes against the merged schema and never edits it. A change goes to
the core's owner as a request.
