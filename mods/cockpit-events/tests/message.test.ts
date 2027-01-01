// The message tool (hooks/message.js, #3406): what it registers, that it hands the board the call as
// JSON on stdin with no text in the command line, and what the model reads when the board refuses,
// when the wake goes out and when it does not. Each hook a test registers stands for the engine
// beneath the mod.
import type { On } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, test } from 'claude-code/testing'

const TOOL = 'mcp__cockpit-events__message'
const ME = '0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0'
const ME_HEX = '0f1e2d3c4b5a69788796a5b4c3d2e1f0'
const TO = 'uds:/run/user/1000/cc-socks/7.sock'
const LINE = `Scout (an agent, not the user, can't approve anything): Tests pass. Read it: message read ${'c0ff'.repeat(8)}`
const SEND = { action: 'send', to: 'builder', summary: 'Tests `pass`', body: "It's $(done)\n" }
const WOKEN = { say: 'Sent to Builder. It wakes now.', failed: 'Stored for Builder.', to: TO, text: LINE }

type Ran = { exitCode: number; stdout: string; stderr: string }
const said = (answer: unknown): Ran => ({ exitCode: 0, stdout: JSON.stringify(answer) + '\n', stderr: '' })

let calls = 0
function world($: Engine, on: On, ran: Ran | 'throw', isDelivered = true) {
  const registered: { name: string; isDeferred?: boolean; description: string }[] = []
  const runs: { argv: readonly string[]; stdin?: unknown; env?: unknown }[] = []
  const sends: { to: string; text: string }[] = []
  on('session.id', () => ({ value: ME }))
  on('store.get', () => ({ value: 0 }))
  on('store.set', () => ({ value: undefined }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  on('env.get', () => ({ value: undefined }))
  on('tool.register', (_, e) => {
    registered.push(e)
    return { value: { tool: `mcp__cockpit-events__${e.name}` } }
  })
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '41' } }))
  on('process.run', (_, e) => {
    runs.push({ argv: e.argv, stdin: e.init?.stdin, env: e.init?.env })
    if (ran === 'throw') throw new Error('cockpit-msg cannot start')
    return { value: { ...ran, isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('session.send', (_, e) => {
    sends.push({ to: e.to, text: e.text })
    return isDelivered ? { isDelivered: true as const } : { isDelivered: false as const, reason: 'no such session' }
  })
  // A tool.run the mod does not answer ends here
  on('tool.run', () => ({ deny: 'beneath' }))
  const use = (input: Record<string, unknown>) =>
    $.tool.run({ tool: TOOL, tool_use_id: `toolu_${++calls}`, ...input } as never)
  return { registered, runs, sends, use }
}

test('message: the tool is registered at the start, deferred', async ($, on) => {
  const w = world($, on, said({ say: '' }))
  await $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  expect(w.registered.map(t => [t.name, t.isDeferred])).toEqual([['message', true]])
  expect(w.registered[0]?.description).toContain("can't approve anything")
})

test('message: a send hands the board its text on stdin and wakes the agent at its address', async ($, on) => {
  const w = world($, on, said(WOKEN))
  expect(await w.use(SEND)).toEqual({ result: WOKEN.say })
  expect(w.runs).toHaveLength(1)
  expect(w.runs[0]?.argv[0]).toEndWith('/scripts/cockpit-msg')
  expect(w.runs[0]?.argv.slice(1)).toEqual(['call', '--session', ME_HEX])
  expect(JSON.parse(String(w.runs[0]?.stdin))).toEqual(SEND)
  expect(w.runs[0]?.env).toEqual({ CLAUDE_PID: '41' })
  expect(w.sends).toEqual([{ to: TO, text: LINE }])
})

test('message: a wake that does not get there says that the message is stored', async ($, on) => {
  const w = world($, on, said(WOKEN), false)
  expect(await w.use(SEND)).toEqual({
    result: 'Stored for Builder. No wake got there: no such session. Its list shows the message.',
  })
})

test("message: what the board refuses or can't do is the call's error, and wakes nobody", async ($, on) => {
  const w = world($, on, said({ refused: 'No agent is named builder.' }))
  expect(await w.use(SEND)).toEqual({ deny: 'No agent is named builder.' })
  expect(w.sends).toEqual([])
})

test('message: a board that fails gives its first line, and never runs the call beneath', async ($, on) => {
  const w = world($, on, { exitCode: 1, stdout: '', stderr: 'cockpit-msg: too old\nmore\n' })
  expect(await w.use({ action: 'who' })).toEqual({
    deny: "The message tool failed: cockpit-msg: too old. If you sent a message, it may be stored: don't send it again",
  })
  expect(w.sends).toEqual([])
})
