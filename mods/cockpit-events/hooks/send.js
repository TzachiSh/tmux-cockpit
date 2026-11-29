// The send tool of the cockpit-events mod (#1583, docs/mod.md "Send tool"): one tool call sends a
// message to another session through scripts/cockpit-msg and wakes that session with one line.
// The board stores the message and checks the sender, the receiver and the summary. This module
// adds the receiver's wake count, read before the send, and the wake.
import { sessionHex } from './map.js'
import { judge, wakeKey } from './wakes.js'

const RUN_MS = 10000
const SCHEMA = {
  type: 'object',
  properties: {
    to: { type: 'string', description: "The receiver's session id, as cockpit-msg who lists it." },
    summary_file: { type: 'string', description: 'The absolute path of the summary file.' },
    body_file: { type: 'string', description: 'The absolute path of the body file.' },
  },
  required: ['to', 'summary_file', 'body_file'],
  additionalProperties: false,
}

// What the model reads about the tool. `program` is cockpit-msg's path, named as a path: the model
// writes the command.
const describe = program =>
  'Sends a message to another Claude Code session of this tmux server and wakes it with one ' +
  'line: who sent it, the summary, and the shell command that prints the body. To list the ' +
  'sessions that can receive, with the branch and folder of each, run the program ' +
  `\`${program}\` with the one argument \`who\`. Give \`to\` as a session id as that list ` +
  'prints it. Write the summary, one line of at most 200 bytes with no backtick, and the body ' +
  'to two files first. A session woken 3 times since its person last typed, or one that keeps ' +
  'no wake count, is not sent to.'

// A session id of 32 hex digits with its dashes back, the form $.session.id() answers.
const dashed = h =>
  `${h.slice(0, 8)}-${h.slice(8, 12)}-${h.slice(12, 16)}-${h.slice(16, 20)}-${h.slice(20)}`
const said = err => String(err?.message ?? err)
const NOT_STORED = 'The message was not stored.'
const undelivered = err => ({ isDelivered: false, reason: said(err) })
// The three lines a send prints once the message is stored: msg_id, summary, fetch command.
const SENT = /^([^\n]+)\n([^\n]+)\n([^\n]+)\n$/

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
      `${next.error.message}). ${NOT_STORED}`,
  }))
}

async function run($, e, program) {
  const { to, summary_file, body_file } = e
  // The API types do not say Claude Code checks a call's input against inputSchema.
  if (![to, summary_file, body_file].every(v => typeof v === 'string'))
    return { deny: `Not sent: to, summary_file and body_file must each be a string. ${NOT_STORED}` }
  const me = sessionHex(await $.session.id())
  // The receiver's count, as its own hook judges it (wakes.js). Advisory: the receiver's hook is
  // the guard, and two sends at once can both pass here.
  const why = judge(await $.store.get(wakeKey(to)))
  if (why !== null) return { deny: `Not sent: ${why}. ${NOT_STORED}` }
  const argv = [program, 'send', '--session', me, to, summary_file, body_file]
  const r = await $.process.run(argv, { timeoutMs: RUN_MS }).catch(err => ({ failed: said(err) }))
  if ('failed' in r)
    return {
      deny:
        `cockpit-msg could not run or did not finish in 10 s: ${r.failed}. The message may be ` +
        'stored, and no notice went out.',
    }
  const line = r.stderr.split('\n')[0]
  const exited = `cockpit-msg exited ${r.exitCode}`
  if (r.exitCode !== 0 && line === '') return { deny: `${exited} and printed no line` }
  if (r.exitCode !== 0) return { deny: `${exited}: ${line}` }
  const lines = SENT.exec(r.stdout)
  if (lines === null)
    return { deny: `${exited} without the three lines of a send, so no notice went out.` }
  const [, id, summary, fetch] = lines
  const text = `Message from ${me}: ${summary}. To read it, run the shell command \`${fetch}\`.`
  const notice = { to: { sessionId: dashed(to) }, text }
  const sent = await $.session.send(notice).catch(undelivered)
  if (!sent.isDelivered)
    return {
      deny:
        `Message ${id} is stored, but its notice was not delivered: ${sent.reason}. Do not ` +
        'send it again.',
    }
  return { result: `Sent ${id} to ${to}. Its notice is queued there.` }
}
