// The send tool (hooks/send.js, #1583): what it registers at the start, which sends it refuses
// before scripts/cockpit-msg runs, what it hands cockpit-msg, the wake it sends from the four
// lines a send prints, and how each failure reads to the model. Each hook a test registers stands
// for the engine beneath the mod: the session's id, its store, its start, the tool's registration,
// the process run and the delivery to the receiver.
import type { On } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'
import { send as serve } from '../hooks/send.js'

const TOOL = 'mcp__cockpit-events__send'
const ME = '0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0'
const ME_HEX = '0f1e2d3c4b5a69788796a5b4c3d2e1f0'
const TO = '7a1b2c3d4e5f4061827394a5b6c7d8e9'
const TO_DASHED = '7a1b2c3d-4e5f-4061-8273-94a5b6c7d8e9'
const KEY_ME = 'wakes/' + ME_HEX
const KEY_TO = 'wakes/' + TO
const SUM = '/work/summary.txt'
const BODY = '/work/body.md'
const MSG_ID = 'c0ffee00c0ffee00c0ffee00c0ffee00'
// The board's fetch line names cockpit-msg's path as one shell word, and its read (#1751,
// docs/reference/states.md).
const FETCH = `'/opt/cockpit plug/scripts/cockpit-msg' read --session ${TO} ${MSG_ID}`
// The sender as the board says it: its name and always its id (#3064).
const FROM = `Scout (${ME_HEX})`
const LINE =
  `Message from ${FROM}: the tests pass. To read it, run the shell command \`${FETCH}\`.`
const NOT_STORED = 'The message was not stored.'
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
const MAY_BE = 'The message may be stored, and no notice went out.'
const IF_SAID = 'No notice went out, and the message is stored only if that line says so.'
// The whole description, cockpit-msg's path aside, which is the plugin's folder in the kit.
const esc = (s: string) => s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')
const DESCRIBED = new RegExp(
  '^' +
    esc(
      'Sends a message to another Claude Code session of this tmux server and wakes it with ' +
        'one line: who sent it, the summary, and the shell command that prints the body. To ' +
        'list the sessions that can receive, run the program ',
    ) +
    '`[^`]*/\\.\\./\\.\\./scripts/cockpit-msg`' +
    esc(
      ' with the one argument `who`. Each line it prints is a name, what that session does ' +
        'now, its project, its folder and its session id, split by tabs. Give `to` as the name, ' +
        'as project/name when it is in another project, or as the session id when the name is empty. Write the summary, one line, and the body to two files ' +
        "first. The board refuses a summary it cannot take, and the tool's error names why. A " +
        'session woken 3 times since its person last typed, or one that keeps no wake count, is ' +
        'not sent to.',
    ) +
    '$',
)

type Ran = { exitCode: number; stdout: string; stderr: string }
const STORED: Ran = { exitCode: 0, stdout: `${MSG_ID}\nthe tests pass\n${FETCH}\n${FROM}\n`, stderr: '' }
// How the world beneath answers, read at each call, so a test may change it between two sends:
// the store's values, a session id or a store that cannot be read, cockpit-msg's run or a run
// that cannot start, and the delivery: queued, not delivered, or a send that throws. `hold` keeps
// the tool's registration from answering until the test lets it go, and `refuse` makes it throw.
// A hook of the test that throws is skipped, and nothing beneath it answers, so the mod's call
// rejects with the kit's own reason, `no implementation for <event>`, not the hook's. The failure
// tests below read that reason in each error (#1583).
type How = {
  hold: boolean
  refuse: boolean
  counts: Record<string, unknown>
  id: 'ok' | 'unreadable'
  store: 'ok' | 'unreadable'
  ran: Ran | 'throw'
  found: Ran | 'throw'
  sent: 'yes' | 'no' | 'throw'
}

let calls = 0
function world($: Engine, on: On, more: Partial<How> = {}) {
  const counts = { [KEY_ME]: 0, [KEY_TO]: 2 }
  const how: How = {
    hold: false,
    refuse: false,
    counts,
    id: 'ok',
    store: 'ok',
    ran: STORED,
    found: { exitCode: 0, stdout: `${TO}\n${TO}\n`, stderr: '' },
    sent: 'yes',
    ...more,
  }
  let letGo = () => {}
  let reach = () => {}
  const reached = new Promise<void>(done => (reach = done))
  const registered: unknown[] = []
  const runs: { argv: readonly string[]; timeoutMs: number | undefined }[] = []
  const sends: { to: string; text: string }[] = []
  const asked: string[] = []
  on('session.id', () => {
    if (how.id === 'unreadable') throw new Error('no session id here')
    return { value: ME }
  })
  on('store.get', (_, e) => {
    if (how.store === 'unreadable') throw new Error('the store cannot be read')
    return { value: how.counts[e.key] }
  })
  on('store.set', (_, e) => {
    how.counts[e.key] = e.value
    return { value: undefined }
  })
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  // What register()'s draft mark reads at the start (draft.js): an empty box, outside tmux, so it
  // runs no verb and says nothing.
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  on('env.get', () => ({ value: undefined }))
  on('tool.register', async (_, e) => {
    registered.push(e)
    if (how.refuse) throw new Error('the tool cannot be registered')
    if (how.hold && e.name === 'send') {
      reach()
      await new Promise<void>(done => (letGo = done))
    }
    return { value: { tool: `mcp__cockpit-events__${e.name}` } }
  })
  on('process.run', (_, e) => {
    if (e.argv[1] === 'to') {
      asked.push(e.argv[2] ?? '')
      if (how.found === 'throw') throw new Error('cockpit-msg cannot start')
      return { value: { ...how.found, isStdoutTruncated: false, isStderrTruncated: false } }
    }
    runs.push({ argv: e.argv, timeoutMs: e.init?.timeoutMs })
    if (how.ran === 'throw') throw new Error('cockpit-msg cannot start')
    return { value: { ...how.ran, isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('session.send', (_, e) => {
    sends.push({ to: e.to, text: e.text })
    if (how.sent === 'throw') throw new Error('no socket for that session')
    if (how.sent === 'no') return { isDelivered: false as const, reason: 'the session is gone' }
    return { isDelivered: true as const }
  })
  // A tool.run the mod does not answer ends here, so a hook on another name reads as this deny.
  on('tool.run', () => ({ deny: 'beneath' }))
  const started = () => $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  const send = (input: Record<string, unknown> = {}) =>
    $.tool.run({
      tool: TOOL,
      tool_use_id: `toolu_${++calls}`,
      to: TO,
      summary_file: SUM,
      body_file: BODY,
      ...input,
    } as never)
  return { how, registered, runs, sends, asked, started, send, reached, letGo: () => letGo() }
}

test('session start registers the send tool, with how to list who can receive', async ($, on) => {
  const w = world($, on)
  await w.started()
  expect(w.registered).toEqual([
    {
      name: 'send',
      description: expect.stringMatching(DESCRIBED),
      inputSchema: SCHEMA,
      isDeferred: true,
    },
    expect.objectContaining({ name: 'name', isDeferred: false }),
  ])
})

// The registration is held: once the mock clock's settle lets what is under way run, the start
// has not answered, and once the registration is let go it does.
test('a session start waits until the send tool is registered', { timeoutMs: 2000 },
  async ($, on) => {
    const w = world($, on, { hold: true })
    const clock = mock.clock(on)
    let isStarted = false
    const start = w.started().then(done => {
      isStarted = true
      return done
    })
    void start.catch(() => undefined)
    try {
      await w.reached
      await clock.settle()
      expect(isStarted).toBe(false)
    } finally {
      w.letGo()
    }
    expect(await start).toEqual({ cwd: '/' })
  })

// The test kit hands a raised tool.run its input as given (#1583), so each field that is no
// string is refused, with the receiver's count at 2, and nothing runs.
test('input that is not three strings is refused before anything runs', async ($, on) => {
  const w = world($, on)
  for (const input of [{ to: 5 }, { summary_file: 1 }, { body_file: true }]) {
    expect(await w.send(input)).toEqual({
      deny: `Not sent: to, summary_file and body_file must each be a string. ${NOT_STORED}`,
    })
  }
  expect(w.runs).toEqual([])
  expect(w.sends).toEqual([])
})

// The start hook queues the count's write before it waits for the registration. A registration
// that throws then fails the hook before next, which is skipped as a session skips it, and the
// write already queued lands once the mock clock's settle lets it run.
test('a session start whose tool registration fails still starts, and its count starts at 0',
  async ($, on) => {
    const w = world($, on, { counts: {}, refuse: true })
    const clock = mock.clock(on)
    expect(await w.started()).toEqual({ cwd: '/' })
    await clock.settle()
    expect(w.how.counts).toEqual({ [KEY_ME]: 0 })
  })

// The receiver's count, as its own hook judges it (wakes.js). The sender's own count is 0 in
// each, so a read of the wrong key would let the send through.
test('a send to a session that keeps no wake count is refused before cockpit-msg runs',
  async ($, on) => {
    const w = world($, on, { counts: { [KEY_ME]: 0 } })
    expect(await w.send()).toEqual({
      deny: `Not sent: the session keeps no wake count. ${NOT_STORED}`,
    })
    expect(w.runs).toEqual([])
    expect(w.sends).toEqual([])
  })

test('a send at the limit, or to a count that is no count, is refused before cockpit-msg runs',
  async ($, on) => {
    const w = world($, on, { counts: { [KEY_ME]: 0, [KEY_TO]: 3 } })
    expect(await w.send()).toEqual({
      deny: `Not sent: woken 3 times since its person last typed (limit 3). ${NOT_STORED}`,
    })
    w.how.counts[KEY_TO] = '2'
    expect(await w.send()).toEqual({
      deny: `Not sent: the wake count in the store is not a count. ${NOT_STORED}`,
    })
    expect(w.runs).toEqual([])
    expect(w.sends).toEqual([])
  })

test('a send below the limit gives cockpit-msg send, the sender, the receiver and the two files',
  async ($, on) => {
    const w = world($, on)
    await w.send()
    expect(w.runs).toHaveLength(1)
    expect(w.runs[0]?.argv[0]).toEndWith('/../../scripts/cockpit-msg')
    expect(w.runs[0]?.argv.slice(1)).toEqual(['send', '--session', ME_HEX, TO, SUM, BODY])
    expect(w.runs[0]?.timeoutMs).toBe(10000)
  })

test('a send that went through wakes the receiver with exactly the line from its four lines',
  async ($, on) => {
    const w = world($, on)
    expect(await w.send()).toEqual({
      result: `Sent ${MSG_ID} to ${TO}. Its notice is queued there.`,
    })
    expect(w.sends).toEqual([{ to: TO_DASHED, text: LINE }])
  })

test('a name is asked for its session once, and the count, the send and the wake take that id',
  async ($, on) => {
    const w = world($, on, { found: { exitCode: 0, stdout: `${TO}\nshop/Builder\n`, stderr: '' } })
    expect(await w.send({ to: 'builder' })).toEqual({
      result: `Sent ${MSG_ID} to shop/Builder (${TO}). Its notice is queued there.`,
    })
    expect(w.asked).toEqual(['builder'])
    expect(w.runs[0]?.argv.slice(1)).toEqual(['send', '--session', ME_HEX, TO, SUM, BODY])
    expect(w.sends).toEqual([{ to: TO_DASHED, text: LINE }])
    const no = 'cockpit-tui: msg: 2 panes have that name'
    w.how.found = { exitCode: 1, stdout: '', stderr: no + '\n' }
    expect(await w.send({ to: 'builder' })).toEqual({
      deny: `Not sent: cockpit-msg exited 1: ${no}. ${NOT_STORED}`,
    })
    expect(w.runs).toHaveLength(1)
    expect(w.sends).toHaveLength(1)
  })

test("a non-zero exit is the tool's error with its code and first line, and no notice goes out",
  async ($, on) => {
    const w = world($, on)
    const no = 'cockpit-tui: msg: no pane of this tmux server publishes the session given as <to>'
    w.how.ran = { exitCode: 1, stdout: '', stderr: no + '\n' }
    expect(await w.send()).toEqual({ deny: `cockpit-msg exited 1: ${no}. ${IF_SAID}` })
    w.how.ran = { exitCode: 2, stdout: '', stderr: 'usage: cockpit-tui msg send ...\n  msg who\n' }
    const usage = `cockpit-msg exited 2: usage: cockpit-tui msg send .... ${IF_SAID}`
    expect(await w.send()).toEqual({ deny: usage })
    expect(w.sends).toEqual([])
  })

test("a non-zero exit with nothing on stderr is the tool's error, and the message may be stored",
  async ($, on) => {
    const w = world($, on, { ran: { exitCode: 1, stdout: '', stderr: '' } })
    expect(await w.send()).toEqual({ deny: `cockpit-msg exited 1 and printed no line. ${MAY_BE}` })
    expect(w.sends).toEqual([])
  })

// "Exit 0 is done" (docs/reference/states.md, "Messages between sessions"): the message is stored.
test("an exit 0 without the four lines of a send is the tool's error, and the message is stored",
  async ($, on) => {
    const w = world($, on)
    const outs = [
      `${MSG_ID}\n`,
      STORED.stdout + 'one more\n',
      `${MSG_ID}\n\n${FETCH}\n${FROM}\n`,
      STORED.stdout.slice(0, -1),
    ]
    for (const stdout of outs) {
      w.how.ran = { exitCode: 0, stdout, stderr: '' }
      expect(await w.send()).toEqual({
        deny:
          'cockpit-msg exited 0 without the four lines of a send. Exit 0 is done: the message ' +
          'is stored, but no notice went out. Do not send it again.',
      })
    }
    expect(w.runs).toHaveLength(outs.length)
    expect(w.sends).toEqual([])
  })

test("a cockpit-msg that could not run or finish is the tool's error, and no notice goes out",
  async ($, on) => {
    const w = world($, on, { ran: 'throw' })
    expect(await w.send()).toEqual({
      deny:
        'cockpit-msg could not run or did not finish in 10 s: no implementation for ' +
        `process.run. ${MAY_BE}`,
    })
    expect(w.sends).toEqual([])
  })

test("a notice not delivered is the tool's error, and says the message is stored",
  async ($, on) => {
    const w = world($, on, { sent: 'no' })
    expect(await w.send()).toEqual({
      deny:
        `Message ${MSG_ID} is stored, but its notice was not delivered: the session is gone. ` +
        'Do not send it again.',
    })
  })

test("a notice whose send throws is the tool's error, and says the message is stored",
  async ($, on) => {
    const w = world($, on, { sent: 'throw' })
    expect(await w.send()).toEqual({
      deny:
        `Message ${MSG_ID} is stored, but its notice was not delivered: no implementation for ` +
        'session.send. Do not send it again.',
    })
  })

// The registration's .catch answers for a hook that threw before cockpit-msg ran.
const caught = (event: string) =>
  'Not sent: the send tool failed before cockpit-msg ran (throw: no implementation for ' +
  `${event}). ${NOT_STORED}`
test('a sender id or a receiver count that cannot be read refuses the send, and nothing runs',
  async ($, on) => {
    const w = world($, on, { id: 'unreadable' })
    expect(await w.send()).toEqual({ deny: caught('session.id') })
    w.how.id = 'ok'
    w.how.store = 'unreadable'
    expect(await w.send()).toEqual({ deny: caught('store.get') })
    expect(w.runs).toEqual([])
  })

// What a $ call rejects with has no shape in the API types, and HookFailure's message is optional
// (#1583). The kit's calls always reject with a message, so this test hands the tool's hooks a $
// of its own, whose run and send reject with none, and a failure with none.
test('a failure that names no reason says so', async () => {
  type Hook = (...args: unknown[]) => unknown
  let served: Hook = () => undefined
  let caught: Hook = () => undefined
  serve((_event: string, _match: unknown, hook: Hook) => {
    served = hook
    return { catch: (handler: Hook) => void (caught = handler) }
  }, '/cockpit-msg')
  const found = { exitCode: 0, stdout: `${TO}\n${TO}\n`, stderr: '' }
  const bare = (run: () => Promise<unknown>, send: () => Promise<unknown>) => ({
    plugin: { root: '/mod' },
    session: { id: async () => ME, send },
    store: { get: async () => 2 },
    process: { run: (argv: string[]) => (argv[1] === 'to' ? Promise.resolve(found) : run()) },
  })
  const e = { tool: TOOL, tool_use_id: 'toolu_bare', to: TO, summary_file: SUM, body_file: BODY }
  const none = 'the failure named no reason'
  const queued = async () => ({ isDelivered: true })
  expect(await served(bare(() => Promise.reject({}), queued), e)).toEqual({
    deny: `cockpit-msg could not run or did not finish in 10 s: ${none}. ${MAY_BE}`,
  })
  expect(await served(bare(async () => STORED, () => Promise.reject(undefined)), e)).toEqual({
    deny:
      `Message ${MSG_ID} is stored, but its notice was not delivered: ${none}. Do not send it ` +
      'again.',
  })
  expect(caught({}, e, { error: { kind: 'throw', budget: 0 } })).toEqual({
    deny: `Not sent: the send tool failed before cockpit-msg ran (throw: ${none}). ${NOT_STORED}`,
  })
})
