// The name tool of the cockpit-events mod (#3112, docs/mod.md "Name tool"): with it a Claude names its
// own pane and says what it does now, through scripts/cockpit-msg name, which holds every rule and
// makes the write. The schema says the form of both, so a Claude need not try to learn it.
const RUN_MS = 10000
const SCHEMA = {
  type: 'object',
  properties: {
    name: {
      type: 'string',
      pattern: '^[A-Za-z0-9][A-Za-z0-9_/-]*$',
      maxLength: 32,
      description:
        'CamelCase letters and digits, up to 16: a role first (Builder1), else the work ' +
        '(DockerInstall). A name the user gave: that name, as it is.',
    },
    description: {
      type: 'string',
      minLength: 1,
      maxLength: 60,
      description: 'What you do now, in plain words on one line.',
    },
  },
  required: ['name', 'description'],
  additionalProperties: false,
}
const DESCRIPTION =
  "Names this session's tmux pane, so the user and other sessions can tell who does what. Call it " +
  'once you know your work, and again with the same name when your task changes. Subagents never ' +
  'call it.'

// The first line of a failure's words, or that it had none.
const said = err => (typeof err?.message === 'string' ? err.message : 'the failure named no reason')

// In front, with no search: a Claude that never searches for the tool never names its pane.
export function nameTool($) {
  return $.tool.register({
    name: 'name',
    description: DESCRIPTION,
    inputSchema: SCHEMA,
    isDeferred: false,
  })
}

export const name = (on, launcher) => {
  on('tool.run', { tool: 'mcp__cockpit-events__name' }, ($, e) =>
    run($, e, $.plugin.root + launcher),
  ).catch(($, e, next) => ({ deny: `Not named: the name tool failed: ${said(next.error)}.` }))
}

async function run($, e, program) {
  if (e.agentId !== undefined) return { deny: 'Not named: a subagent does not name the pane.' }
  // The API types do not say Claude Code checks a call's input against inputSchema.
  if (typeof e.name !== 'string' || typeof e.description !== 'string')
    return { deny: 'Not named: name and description must each be a string.' }
  // cockpit-msg names the pane only for its own claude, by the CLAUDE_PID a Bash tool has and a plain
  // run has not (API types, $.process.hookEnv).
  const { CLAUDE_PID = '' } = await $.process.hookEnv()
  const r = await $.process
    .run([program, 'name', e.name, e.description], { env: { CLAUDE_PID }, timeoutMs: RUN_MS })
    .catch(err => ({ failed: said(err) }))
  if ('failed' in r)
    return { deny: `cockpit-msg could not run or did not finish in 10 s: ${r.failed}.` }
  if (r.exitCode !== 0)
    return { deny: `Not named: ${r.stderr.split('\n')[0] || `cockpit-msg exited ${r.exitCode}`}` }
  const [name, description] = r.stdout.split('\n')
  return { result: `This pane is named ${name}: ${description}` }
}
