// The send tool of the cockpit-events mod (#1583, docs/mod.md "Send tool"): one tool call sends a
// message to another session through scripts/cockpit-msg and wakes that session with one line.
// The board finds the session a name means, stores the message and checks the sender, the receiver
// and the summary. This module adds the receiver's wake count, read before the send, and the wake.
import { sessionHex } from './map.js'
import { LIMIT, judge, wakeKey } from './wakes.js'

const RUN_MS = 10000
const SCHEMA = {
  type: 'object',
  properties: {
    to: { type: 'string', description: "The receiver's name, project/name for one in another project, or its session id, as cockpit-msg who lists them." },
    summary_file: { type: 'string', description: 'The absolute path of the summary file.' },
    body_file: { type: 'string', description: 'The absolute path of the body file.' },
  },
  required: ['to', 'summary_file', 'body_file'],
  additionalProperties: false,
}

// What the model reads about the tool. `program` is cockpit-msg's path, named as a path: the model
// writes the command. The summary's rule stays the board's, which refuses with a line the tool's
// error passes on, and the limit is wakes.js's.
const describe = program =>
  'Sends a message to another Claude Code session of this tmux server and wakes it with one ' +
  'line: who sent it, the summary, and the shell command that prints the body. To list the ' +
  'sessions that can receive, run the program ' +
  `\`${program}\` with the one argument \`who\`. Each line it prints is a name, what that ` +
  'session does now, its project, its folder and its session id, split by tabs. Give `to` as ' +
  'the name, as project/name when it is in another project, or as the session id when the name ' +
  'is empty. ' +
  'Write the summary, one line, and the body to two files first. The board ' +
  "refuses a summary it cannot take, and the tool's error names why. A session woken " +
  `${LIMIT} times since its person last typed, or one that keeps no wake count, is not sent to.`

// A session id of 32 hex digits with its dashes back, the form $.session.id() answers.
const dashed = h =>
  `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`
// A failure's reason: the message of what a $ call rejected with, or of a hook's failure. The API
// types give a $ call's rejection no shape, and HookFailure's message is optional, so a failure
// with no message says so (#1583).
const said = err => (typeof err?.message === 'string' ? err.message : 'the failure named no reason')
const NOT_STORED = 'The message was not stored.'
const MAY_BE = 'The message may be stored, and no notice went out.'
const IF_SAID = 'No notice went out, and the message is stored only if that line says so.'
const undelivered = err => ({ isDelivered: false, reason: said(err) })
// The four lines a send prints once the message is stored: msg_id, summary, fetch command, sender.
const SENT = /^([^\n]+)\n([^\n]+)\n([^\n]+)\n([^\n]+)\n$/

// The tool's registration. register.js's session.start hook waits for it, so the tool is listed
// by turn one. `launcher` is cockpit-msg's path from the mod's folder (register.js). A function
// declaration: past an import the loader follows $ only into one.
export function sendTool($, launcher) {
  return $.tool.register({
    name: 'send',
    description: describe($.plugin.root + launcher),
    inputSchema: SCHEMA,
    isDeferred: true,
  })
}

export const send = (on, launcher) => {
  // The tool as the model calls it, mcp__<plugin>__<name> (API types, $.tool.register), served at
  // tool.run, behind the permission check. The hook never calls next, and every throw after the
  // receiver's count is read is caught in run(). A hook on a tool its own plugin registered has no
  // budget (API types, HookBudget), so the failure here is a throw.
  on('tool.run', { tool: 'mcp__cockpit-events__send' }, ($, e) =>
    run($, e, $.plugin.root + launcher),
  ).catch(($, e, next) => ({
    deny:
      `Not sent: the send tool failed before cockpit-msg ran (${next.error.kind}: ` +
      `${said(next.error)}). ${NOT_STORED}`,
  }))
}

async function run($, e, program) {
  const { to: asked, summary_file, body_file } = e
  // The API types do not say Claude Code checks a call's input against inputSchema.
  if (![asked, summary_file, body_file].every(v => typeof v === 'string'))
    return { deny: `Not sent: to, summary_file and body_file must each be a string. ${NOT_STORED}` }
  const me = sessionHex(await $.session.id())
  // The name's session, asked once: its count, the store and the wake all take this id, so a name that
  // moves meanwhile moves none of them (#3064).
  const found = await $.process
    .run([program, 'to', asked], { timeoutMs: RUN_MS })
    .catch(err => ({ failed: said(err) }))
  if ('failed' in found)
    return { deny: `Not sent: cockpit-msg could not find the receiver: ${found.failed}. ${NOT_STORED}` }
  // the session, then its name as this session must write it: another project's says the project (#3110)
  const [, to, name] = /^([0-9a-f]{32})\n([^\n]+)\n$/.exec(found.stdout) ?? []
  if (found.exitCode !== 0 || to === undefined) {
    const why = found.stderr.split('\n')[0] ||
      'its answer is not one this mod knows. If cockpit was updated, the user must run /reload-plugins'
    return { deny: `Not sent: cockpit-msg exited ${found.exitCode}: ${why}. ${NOT_STORED}` }
  }
  // The receiver's count, as its own hook judges it (wakes.js). Advisory: the receiver's hook is
  // the guard, and two sends at once can both pass here.
  const why = judge(await $.store.get(wakeKey(to)))
  if (why !== null) return { deny: `Not sent: ${why}. ${NOT_STORED}` }
  const argv = [program, 'send', '--session', me, to, summary_file, body_file]
  const r = await $.process.run(argv, { timeoutMs: RUN_MS }).catch(err => ({ failed: said(err) }))
  if ('failed' in r)
    return { deny: `cockpit-msg could not run or did not finish in 10 s: ${r.failed}. ${MAY_BE}` }
  const line = r.stderr.split('\n')[0]
  const exited = `cockpit-msg exited ${r.exitCode}`
  // The board's exit codes (docs/reference/states.md, "Messages between sessions"): a non-zero
  // exit stores a message only when its four lines cannot be printed, and its line then says so.
  // With no line, or no run, nothing says which. "Exit 0 is done": the message is stored.
  if (r.exitCode !== 0 && line === '') return { deny: `${exited} and printed no line. ${MAY_BE}` }
  if (r.exitCode !== 0) return { deny: `${exited}: ${line}. ${IF_SAID}` }
  const lines = SENT.exec(r.stdout)
  if (lines === null)
    return {
      deny:
        `${exited} without the four lines of a send. Exit 0 is done: the message is stored, but ` +
        'no notice went out. Do not send it again.',
    }
  const [, id, summary, fetch, from] = lines
  const text = `Message from ${from}: ${summary}. To read it, run the shell command \`${fetch}\`.`
  const notice = { to: { sessionId: dashed(to) }, text }
  const sent = await $.session.send(notice).catch(undelivered)
  if (!sent.isDelivered)
    return {
      deny:
        `Message ${id} is stored, but its notice was not delivered: ${sent.reason}. Do not ` +
        'send it again.',
    }
  return { result: `Sent ${id} to ${name === to ? to : `${name} (${to})`}. Its notice is queued there.` }
}
