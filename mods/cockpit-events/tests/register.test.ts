// The mod's contract with the core: what it hands scripts/cockpit-event, and when.
// Each hook a test registers stands for the engine beneath the mod. A test that
// expects no line ends with a control turn and waits for its line, so "nothing" is
// a count and never a guess about timing.
import type { On } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, test } from 'claude-code/testing'

import { register } from '../hooks/register.js'

const SID = '0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0'
const HEX = '0f1e2d3c4b5a69788796a5b4c3d2e1f0'
const SECRET = 'SECRET-ANSWER-7f3'
// What a start whose line did not run says (register.js)
const NOT_RUNNING = 'cockpit: the turn.start line did not run, so the pane may read done while this turn runs'
const KEYS_END = ['agent', 'at', 'kind', 'outcome', 'pane', 'schema_version', 'session']
const KEYS_ENDED = ['agent', 'at', 'kind', 'pane', 'schema_version', 'session']
const UTC = /^[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(\.[0-9]{1,9})?Z$/
const OK = {
  exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false,
}
// What core answers for each: the approved call ran and failed, the refused one never ran.
const FAILED = { isError: true, result: undefined, text: 'Exit code 1' }
const REFUSED = { isError: true, result: undefined, text: 'The user refused this call.' }

type Run = { argv: readonly string[]; stdin: string; timeoutMs: number | undefined }
type World = {
  pane?: string | undefined
  run?: 'ok' | 'throw' | 'throw-once' | 'hang' // how the core's process.run answers
  id?: 'throw' // the session id read rejects
}

// The world beneath the mod: pane %7, one session, the core's runs, and tool calls
// that ask the person and end in error, approved (the tool ran) or refused (it did not).
function world($: Engine, on: On, w: World = {}) {
  const runs: Run[] = []
  const waits: [number, () => void][] = []
  const answers: string[] = []
  const approvals: boolean[] = []
  const pane = { now: 'pane' in w ? w.pane : '%7' }
  const how = { run: w.run, id: w.id } // w's answers, which a test may change between events
  const held = { release: () => {}, settled: false } // a hung run, until the test lets it go
  const marks: (readonly string[])[] = [] // what the account mod told agent-state (account.js)
  const logs: { text: string; to: string }[] = [] // what the mod said with $.ui.log
  on('ui.log', (_, e) => {
    logs.push({ text: e.text, to: e.to })
    return { value: undefined }
  })
  on('env.get', (_, e) => ({ value: e.name === 'TMUX_PANE' ? pane.now : undefined }))
  on('session.id', () => {
    if (how.id === 'throw') throw new Error('no session id here')
    return { value: SID }
  })
  on('process.run', (_, e) => {
    if (e.argv[0]?.endsWith('/scripts/agent-state')) {
      marks.push(e.argv.slice(1))
      return { value: OK }
    }
    // the account mod's read of the pane's bill: none
    if (e.argv[0] === 'tmux') return { value: { ...OK, stdout: '\x1f\x1f\x1f\n' } }
    runs.push({ argv: e.argv, stdin: e.init?.stdin ?? '', timeoutMs: e.init?.timeoutMs })
    for (const [n, done] of waits) if (runs.length >= n) done()
    if (how.run === 'throw-once') {
      how.run = 'ok'
      throw new Error('no core here')
    }
    if (how.run === 'throw') throw new Error('no core here')
    if (how.run !== 'hang') return { value: OK }
    return new Promise<{ value: typeof OK }>(done => {
      held.release = () => {
        held.settled = true
        done({ value: OK })
      }
    })
  })
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', (_, e) => {
    answers.push(e.answer)
    return { text: 'beneath' }
  })
  // The kit raises its own check for the call, with no approver: let that pass, so the
  // call reaches the hook below, which raises the person's ask as a session does.
  on('tool.check', (_, e) => ({ decision: e.approver === 'person' ? 'ask' : 'allow' }))
  on('tool.call', async (_, e) => {
    const approved = approvals.shift() ?? false
    await $.tool.check({ tool: e.tool, input: {}, tool_use_id: e.tool_use_id, approver: 'person' })
    return approved ? FAILED : REFUSED
  })
  const until = (n: number) =>
    new Promise<void>(done => (runs.length >= n ? done() : waits.push([n, done])))
  const lines = () => runs.map(r => JSON.parse(r.stdin))
  const outcomes = () => lines().map(l => l.outcome)
  const kinds = () => lines().map(l => l.kind)
  return { runs, marks, logs, how, answers, approvals, pane, held, until, lines, outcomes, kinds }
}

let turns = 0
const end = (reason: 'answer' | 'aborted' | 'error', more: object = {}) => ({
  reason,
  answer: SECRET,
  durationMs: 5,
  isAborted: reason === 'aborted',
  turnId: `t-main-${++turns}`,
  ...more,
})
// A main turn with one Bash call the person was asked about, ending as an answer.
async function askedTurn($: Engine, w: ReturnType<typeof world>, approved: boolean) {
  const turnId = `t-asked-${++turns}`
  await $.turn.start({ text: '', turnId })
  w.approvals.push(approved)
  const r = await $.tool.call({ tool: 'Bash', command: 'false', tool_use_id: `toolu_${turns}` })
  expect(r).toMatchObject({ isError: true }) // the call ended in error either way
  expect(r).toMatchObject({ text: approved ? FAILED.text : REFUSED.text })
  await $.turn.complete(end('answer', { turnId }))
}

test('turn.complete aborted emits exactly one turn.end outcome aborted', async ($, on) => {
  const w = world($, on)
  await $.turn.complete(end('aborted'))
  await $.turn.complete(end('error')) // the control, so a second aborted line would show
  await w.until(2)
  expect(w.outcomes()).toEqual(['aborted', 'error'])
  expect(w.lines()[0]).toEqual({ schema_version: 2, agent: 'claude', kind: 'turn.end',
    pane: '%7', session: HEX, at: expect.stringMatching(UTC), outcome: 'aborted' })
  expect(w.runs[0]?.argv).toHaveLength(1)
  expect(w.runs[0]?.argv[0]).toEndWith('/../../scripts/cockpit-event')
  expect(w.runs[0]?.timeoutMs).toBe(1500)
})

test('turn.complete error emits exactly one turn.end outcome error', async ($, on) => {
  const w = world($, on)
  await $.turn.complete(end('error'))
  await $.turn.complete(end('aborted')) // the control, so a second error line would show
  await w.until(2)
  expect(w.outcomes()).toEqual(['error', 'aborted'])
  expect(w.lines()[0]).toEqual({ schema_version: 2, agent: 'claude', kind: 'turn.end',
    pane: '%7', session: HEX, at: expect.stringMatching(UTC), outcome: 'error' })
})

test('turn.complete answer emits exactly one input.ended, with no outcome', async ($, on) => {
  const w = world($, on)
  await $.turn.complete(end('answer'))
  await $.turn.complete(end('error')) // the control, so a second input.ended would show
  await w.until(2)
  expect(w.kinds()).toEqual(['input.ended', 'turn.end'])
  expect(w.lines()[0]).toEqual({ schema_version: 2, agent: 'claude', kind: 'input.ended',
    pane: '%7', session: HEX, at: expect.stringMatching(UTC) })
})

// #3477: an open ask has the terminal's keys, so a prompt typed there ends it. One from a phone proves nothing.
test('a prompt typed in the terminal emits prompt.typed, and one from elsewhere nothing', async ($, on) => {
  const w = world($, on)
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  on('prompt.submit', (_, e) => ({ text: e.text }))
  await $.prompt.submit({ text: SECRET, wait: false, turnId: 't-run', origin: { kind: 'bridge' } })
  await $.prompt.submit({ text: SECRET, wait: false, turnId: 't-run', origin: { kind: 'composer' } })
  await $.turn.complete(end('error')) // the control, so a second line would show
  await w.until(2)
  expect(w.kinds()).toEqual(['prompt.typed', 'turn.end'])
  expect(Object.keys(w.lines()[0]).sort()).toEqual(KEYS_ENDED)
})

// The mod cannot tell a refused ask from an approved one whose call failed, and does not try:
// the core ends only an ask still waiting, and the approved call's own hook has answered it.
test('an answer after an approved ask that failed and one after a refused ask emit one line',
  { timeoutMs: 2000 }, async ($, on) => {
    const w = world($, on)
    await askedTurn($, w, true)
    await askedTurn($, w, false)
    await $.turn.complete(end('error')) // the control, so a third line would show
    await w.until(5)
    expect(w.kinds())
      .toEqual(['turn.start', 'input.ended', 'turn.start', 'input.ended', 'turn.end'])
    expect({ ...w.lines()[1], at: '' }).toEqual({ ...w.lines()[3], at: '' })
  })

// #2799: a prompt queued while a turn ran had its UserPromptSubmit at Enter, so the turn it
// starts after Stop has no settings hook: the main loop's turn.start is its line. A subagent's
// start is none. The 2000 ms bound fails a test that never gets its second line.
test('a main turn.start emits turn.start, with no prompt text, and a subagent one nothing',
  { timeoutMs: 2000 }, async ($, on) => {
    const w = world($, on)
    await $.turn.start({ text: SECRET, turnId: 't-q1', agentId: 'a1' })
    await $.turn.start({ text: SECRET, turnId: 't-q2' })
    await $.turn.complete(end('error', { turnId: 't-q2' })) // the control
    await w.until(2)
    expect(w.kinds()).toEqual(['turn.start', 'turn.end'])
    expect(Object.keys(w.lines()[0]).sort()).toEqual(KEYS_ENDED)
    for (const r of w.runs) expect(r.stdin).not.toContain(SECRET)
  })

// #2799: the core's runs go one after another, and a main turn.start's hook waits for its own,
// so the start is written before the turn's first model call and its end never lands first.
test('a turn.start waits for its run, and the turn.complete line waits behind it',
  { timeoutMs: 2000 }, async ($, on) => {
    // The queue is register.js's module state: a row that throws before the release must not leave
    // a hung run in it for the rows after, so the finally lets later runs answer first.
    const w = world($, on, { run: 'hang' })
    try {
      let started = false
      const start = $.turn.start({ text: '', turnId: 't-h1' }).then(() => (started = true))
      await w.until(1)
      await $.turn.complete(end('aborted', { turnId: 't-h1' }))
      expect(w.runs).toHaveLength(1)
      expect(started).toBe(false)
      w.held.release()
      await start
      await w.until(2)
      expect(w.kinds()).toEqual(['turn.start', 'turn.end'])
    } finally {
      w.how.run = 'ok'
      w.held.release()
    }
  })

test('subagent turns emit nothing', async ($, on) => {
  const w = world($, on)
  await $.turn.start({ text: '', turnId: 't-a1', agentId: 'a1' })
  await $.turn.complete(end('aborted', { turnId: 't-a1', agentId: 'a1' }))
  await $.turn.start({ text: '', turnId: 't-a2', agentId: 'a2' })
  await $.turn.complete(end('error', { turnId: 't-a2', agentId: 'a2' }))
  await $.turn.start({ text: '', turnId: 't-a3', agentId: 'a3' })
  await $.turn.complete(end('answer', { turnId: 't-a3', agentId: 'a3' }))
  await $.turn.complete(end('error'))
  await w.until(1)
  expect(w.outcomes()).toEqual(['error'])
})

test('no emitted line contains the answer text', async ($, on) => {
  const w = world($, on)
  await $.turn.complete(end('aborted'))
  await $.turn.complete(end('error'))
  await $.turn.complete(end('answer'))
  await w.until(3)
  expect(w.answers.filter(a => a === SECRET)).toHaveLength(3)
  for (const r of w.runs) expect([...r.argv, r.stdin].join(' ')).not.toContain(SECRET)
})

test('every emitted line has exactly the agent-event keys of its kind', async ($, on) => {
  const w = world($, on)
  await $.turn.complete(end('aborted'))
  await $.turn.complete(end('error'))
  await $.turn.complete(end('answer'))
  await w.until(3)
  expect(w.kinds()).toEqual(['turn.end', 'turn.end', 'input.ended'])
  for (const r of w.runs) {
    const l = JSON.parse(r.stdin)
    expect(r.stdin.split('\n')).toEqual([expect.any(String), ''])
    expect(Object.keys(l).sort()).toEqual(l.kind === 'input.ended' ? KEYS_ENDED : KEYS_END)
  }
})

// No claim about the mod's .catch: the kit skips a hook that rejects (docs/mod.md).
// The next line still runs: a refused run does not stop the queue (#2799).
test('a refused process.run still ends the turn', { timeoutMs: 2000 }, async ($, on) => {
  const w = world($, on, { run: 'throw' })
  const r = await $.turn.complete(end('aborted'))
  await w.until(1)
  expect(r).toMatchObject({ text: 'beneath' })
  expect(w.outcomes()).toEqual(['aborted'])
  await $.turn.complete(end('error'))
  await w.until(2)
  expect(w.outcomes()).toEqual(['aborted', 'error'])
})

// A main turn's start whose line did not run leaves the pane done while the turn runs, where m or
// auto mode may restart it: its run is tried once more, and a second failure is said, on the
// transcript once and then in the debug log until a start's line runs again (#2799). The first two
// tests first run a start that lands, so the mod's said-once mark starts clear; the third wants no
// line at all, so the mark's state does not matter to it.
test('a turn.start run refused twice says the pane may read done, once until a start lands', async ($, on) => {
  const w = world($, on)
  await $.turn.start({ text: '', turnId: 't-ok-1' })
  w.how.run = 'throw'
  await $.turn.start({ text: '', turnId: 't-lost-1' })
  expect(w.kinds()).toEqual(['turn.start', 'turn.start', 'turn.start'])
  await $.turn.start({ text: '', turnId: 't-lost-2' })
  w.how.run = 'ok'
  await $.turn.start({ text: '', turnId: 't-ok-2' })
  w.how.run = 'throw'
  await $.turn.start({ text: '', turnId: 't-lost-3' })
  expect(w.logs).toEqual([
    { text: NOT_RUNNING, to: 'transcript' },
    { text: NOT_RUNNING, to: 'debug' },
    { text: NOT_RUNNING, to: 'transcript' },
  ])
})

test('a turn.start whose line was never queued says the pane may read done', async ($, on) => {
  const w = world($, on)
  await $.turn.start({ text: '', turnId: 't-ok-3' })
  w.how.id = 'throw'
  await $.turn.start({ text: '', turnId: 't-unread' })
  expect(w.runs).toHaveLength(1)
  expect(w.logs).toEqual([{ text: NOT_RUNNING, to: 'transcript' }])
})

test('a turn.start run refused once runs again and says nothing', async ($, on) => {
  const w = world($, on, { run: 'throw-once' })
  await $.turn.start({ text: '', turnId: 't-again' })
  expect(w.kinds()).toEqual(['turn.start', 'turn.start'])
  expect(w.logs).toEqual([])
})

// A hook that waited for the run would never return here: the test's 2000 ms bound
// fails it instead of hanging the file. The run is let go at the end either way.
test('the hook does not wait for the push', { timeoutMs: 2000 }, async ($, on) => {
  const w = world($, on, { run: 'hang' })
  try {
    const r = await $.turn.complete(end('aborted'))
    await w.until(1)
    expect(r).toMatchObject({ text: 'beneath' })
    expect(w.runs).toHaveLength(1)
    expect(w.held.settled).toBe(false)
  } finally {
    w.held.release()
  }
})

test('outside tmux nothing is run', async ($, on) => {
  const w = world($, on, { pane: undefined })
  await $.turn.complete(end('aborted'))
  w.pane.now = '%7' // the pane is read per event: the control turn finds one
  await $.turn.complete(end('error'))
  await w.until(1)
  expect(w.outcomes()).toEqual(['error'])
})

// The account mod's mark at a main turn's end (account.js, accountTurn), on a pane of its own: the
// mod keeps its last mark per pane for as long as it is loaded. The kit's $ carries no http.fetch,
// so no engine request reaches the mod and an answered turn is held.
test('a main turn the model answered tells the account mod held, and a subagent turn tells nothing',
  async ($, on) => {
    const w = world($, on, { pane: '%71' })
    await $.turn.complete(end('answer', { agentId: 'a-sub' }))
    expect(w.marks).toEqual([])
    await $.turn.complete(end('answer'))
    expect(w.marks).toEqual([['account-mod', '%71', 'held']])
    await w.until(1)
    expect(w.kinds()).toEqual(['input.ended'])
  })

// register.js's session.start hook, called by hand: register() with an on of the test's own keeps
// that hook, as account.test.ts keeps account()'s. Its $ holds only what the start's four parts
// read (wakes.js countAtStart, message.js messageTool, account.js accountStart, draft.js draftStart,
// whose write fails on the same read and says so through $.ui.log). A failure of the
// account mod's start is not caught there, so the hook rejects and Claude Code reports it by name
// (API types, "the failure is reported by name").
test('a session start whose TMUX_PANE read rejects makes the start hook reject, uncaught', async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  let start: Hook | undefined
  register((event: string, ...rest: unknown[]) => {
    if (event === 'session.start') start = rest[rest.length - 1] as Hook
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const mod = {
    plugin: { root: '/mod' },
    env: {
      get: async (name: string) => {
        if (name === 'TMUX_PANE') throw new Error('env.get refused TMUX_PANE')
        return undefined
      },
    },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: '', cursor: 0 }) },
    ui: { log: () => {} },
  }
  const e = { cwd: '/' }
  expect(start).toBeDefined()
  await expect(start!(mod, e, async (x: unknown) => x)).rejects.toThrow('env.get refused TMUX_PANE')
})

// #2673: register.js's two draft lines, through register() with an on of the test's own: its one
// session.start hook writes the draft mark for the box as it stands, and draft(on) registers the
// edit hook, whose edit then marks the box it leaves. The start's $ holds what its four parts
// read (wakes.js countAtStart, message.js messageTool, account.js accountStart, draft.js draftStart).
test('register() starts the draft mark at the session start and hooks the edits', async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  const hooks: Record<string, Hook> = {}
  register((event: string, ...rest: unknown[]) => {
    if (event === 'session.start' || event === 'prompt.edit') hooks[event] = rest[rest.length - 1] as Hook
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const runs: (readonly string[])[] = []
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: 'half', cursor: 4 }) },
    // the edit below empties the box over the 1, which starts the retry's wait (#2673)
    clock: { after: () => ({ cancel: () => {} }) },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: readonly string[]) => {
        runs.push(argv)
        return { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false }
      },
    },
  }
  const drafts = () => runs.filter(a => a[1] === 'account-mod' && a[3] === 'draft').map(a => a.slice(2).join(' '))
  expect(hooks['session.start']).toBeDefined()
  await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
  // the start waits for none of the draft write, which settles through promises alone
  for (let i = 0; i < 1000 && drafts().length < 1; i++) await Promise.resolve()
  expect(drafts()).toEqual(['%9 draft 1'])
  expect(hooks['prompt.edit']).toBeDefined()
  await hooks['prompt.edit']!(mod, { text: 'half' }, async () => ({ text: '', cursor: 0 }))
  // a hook module has no timers: the write settles through promises alone
  for (let i = 0; i < 1000 && drafts().length < 2; i++) await Promise.resolve()
  expect(drafts()).toEqual(['%9 draft 1', '%9 draft 0'])
})

// #2806: register.js's turn hooks hand the draft mark a main turn's start and end, and a
// subagent's start and end nothing: a prompt the person sent over a running turn holds the 1
// through a subagent's start of the same text, a subagent's end asks for no wait, the main turn's
// end asks for its wait, and the main start it began writes 0.
test('a main turn start ends the 1 of a prompt sent over the turn, and a subagent start and end keep it',
  async () => {
    type Hook = (...args: unknown[]) => Promise<unknown>
    const hooks: Record<string, Hook> = {}
    register((event: string, ...rest: unknown[]) => {
      if (['session.start', 'prompt.submit', 'turn.start', 'turn.complete'].includes(event)) {
        // the first hook of each: wakes.js hooks prompt.submit too, after draft.js
        hooks[event] ??= rest[rest.length - 1] as Hook
      }
      return { catch: () => undefined }
    })
    const store: Record<string, unknown> = {}
    const runs: (readonly string[])[] = []
    const waits: number[] = []
    const mod = {
      plugin: { root: '/mod' },
      env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
      session: { id: async () => SID },
      store: {
        get: async (key: string) => store[key],
        set: async (key: string, value: unknown) => void (store[key] = value),
      },
      tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
      prompt: { read: async () => ({ text: '', cursor: 0 }) },
      clock: {
        after: (ms: number) => {
          waits.push(ms)
          return { cancel: () => {} }
        },
      },
      ui: { log: () => {} },
      process: {
        hookEnv: async () => ({ CLAUDE_PID: '42' }),
        run: async (argv: readonly string[]) => {
          runs.push(argv)
          return { ...OK, stdout: argv[0] === 'tmux' ? '\x1f\x1f\x1f\n' : '' }
        },
      },
    }
    const drafts = () =>
      runs.filter(a => a[1] === 'account-mod' && a[3] === 'draft').map(a => a.slice(2).join(' '))
    const settled = async (n: number) => {
      for (let i = 0; i < 1000 && drafts().length < n; i++) await Promise.resolve()
    }
    await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
    await settled(1)
    const sent = { text: 'go', turnId: 't-run', origin: { kind: 'composer' } }
    await hooks['prompt.submit']!(mod, sent, async (e: { text: string }) => ({ text: e.text }))
    await settled(2)
    await hooks['turn.start']!(mod, { text: 'go', turnId: 't-sub', agentId: 'a-sub' }, async () => ({}))
    const subEnd = end('aborted', { turnId: 't-sub', agentId: 'a-sub' })
    await hooks['turn.complete']!(mod, subEnd, async () => ({ text: '' }))
    expect(waits).toEqual([])
    await hooks['turn.complete']!(mod, end('aborted', { turnId: 't-run' }), async () => ({ text: '' }))
    expect(waits).toEqual([10000])
    for (let i = 0; i < 1000; i++) await Promise.resolve()
    expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1'])
    await hooks['turn.start']!(mod, { text: 'go', turnId: 't-next' }, async () => ({}))
    await settled(3)
    expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1', '%9 draft 0'])
  })

// #2806: the wait starts once the turn end's hooks beneath it ran, as the Stop hooks may still run
// while they do: a main turn's end whose next(e) is still open has asked for no wait.
test("a main turn's end asks for its wait only once the hooks beneath it ran", async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  const hooks: Record<string, Hook> = {}
  register((event: string, ...rest: unknown[]) => {
    if (['session.start', 'prompt.submit', 'turn.complete'].includes(event)) {
      // the first hook of each: wakes.js hooks prompt.submit too, after draft.js
      hooks[event] ??= rest[rest.length - 1] as Hook
    }
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const waits: number[] = []
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: '', cursor: 0 }) },
    clock: {
      after: (ms: number) => {
        waits.push(ms)
        return { cancel: () => {} }
      },
    },
    ui: { log: () => {} },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: readonly string[]) => ({
        ...OK,
        stdout: argv[0] === 'tmux' ? '\x1f\x1f\x1f\n' : '',
      }),
    },
  }
  await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
  const sent = { text: 'go', turnId: 't-run', origin: { kind: 'composer' } }
  await hooks['prompt.submit']!(mod, sent, async (e: { text: string }) => ({ text: e.text }))
  let ran = () => {}
  const beneath = new Promise<void>(r => (ran = r))
  const done = hooks['turn.complete']!(mod, end('aborted', { turnId: 't-run' }), async () => {
    await beneath
    return { text: '' }
  })
  for (let i = 0; i < 1000; i++) await Promise.resolve()
  expect(waits).toEqual([])
  ran()
  await done
  expect(waits).toEqual([10000])
})

// #2806: a counted prompt's turn start writes its 0 only once the turn.start line's run ended, as
// that run writes running: a 0 that landed while the pane still read done would let the Stop's
// auto run restart the turn the prompt just started.
test("a main turn start's 0 waits for its turn.start line's run", async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  const hooks: Record<string, Hook> = {}
  register((event: string, ...rest: unknown[]) => {
    if (['session.start', 'prompt.submit', 'turn.start'].includes(event)) {
      // the first hook of each: wakes.js hooks prompt.submit too, after draft.js
      hooks[event] ??= rest[rest.length - 1] as Hook
    }
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const runs: (readonly string[])[] = []
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: '', cursor: 0 }) },
    clock: { after: () => ({ cancel: () => {} }) },
    ui: { log: () => {} },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: readonly string[]) => {
        runs.push(argv)
        if (argv[0]!.endsWith('/cockpit-event')) await held
        return { ...OK, stdout: argv[0] === 'tmux' ? '\x1f\x1f\x1f\n' : '' }
      },
    },
  }
  const drafts = () =>
    runs.filter(a => a[1] === 'account-mod' && a[3] === 'draft').map(a => a.slice(2).join(' '))
  const settled = async (n: number) => {
    for (let i = 0; i < 1000 && drafts().length < n; i++) await Promise.resolve()
  }
  await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
  await settled(1)
  const sent = { text: 'go', turnId: 't-run', origin: { kind: 'composer' } }
  await hooks['prompt.submit']!(mod, sent, async (e: { text: string }) => ({ text: e.text }))
  await settled(2)
  const started = hooks['turn.start']!(mod, { text: 'go', turnId: 't-next' }, async () => ({}))
  for (let i = 0; i < 1000; i++) await Promise.resolve()
  expect(runs.filter(a => a[0]!.endsWith('/cockpit-event'))).toHaveLength(1)
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1'])
  release()
  await started
  await settled(3)
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1', '%9 draft 0'])
})

// #2862: a prompt sent at idle writes its 0 only once its turn.start line's run ended, as that
// run writes running: the settings hooks' running may land late or not at all, and a 0 written at
// the submit, with the pane still done, would let an auto run restart the turn the prompt starts.
test("a prompt sent at idle writes its 0 only once its turn.start line's run ended", async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  const hooks: Record<string, Hook> = {}
  register((event: string, ...rest: unknown[]) => {
    if (['session.start', 'prompt.edit', 'prompt.submit', 'turn.start'].includes(event)) {
      // the first hook of each: wakes.js hooks prompt.submit too, after draft.js
      hooks[event] ??= rest[rest.length - 1] as Hook
    }
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const runs: (readonly string[])[] = []
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: '', cursor: 0 }) },
    clock: { after: () => ({ cancel: () => {} }) },
    ui: { log: () => {} },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: readonly string[]) => {
        runs.push(argv)
        if (argv[0]!.endsWith('/cockpit-event')) await held
        return { ...OK, stdout: argv[0] === 'tmux' ? '\x1f\x1f\x1f\n' : '' }
      },
    },
  }
  const drafts = () =>
    runs.filter(a => a[1] === 'account-mod' && a[3] === 'draft').map(a => a.slice(2).join(' '))
  const settled = async (n: number) => {
    for (let i = 0; i < 1000 && drafts().length < n; i++) await Promise.resolve()
  }
  await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
  await settled(1)
  await hooks['prompt.edit']!(mod, { text: '' }, async () => ({ text: 'go', cursor: 2 }))
  await settled(2)
  const sent = { text: 'go', origin: { kind: 'composer' } }
  await hooks['prompt.submit']!(mod, sent, async (e: { text: string }) => ({ text: e.text }))
  for (let i = 0; i < 1000; i++) await Promise.resolve()
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1'])
  const started = hooks['turn.start']!(mod, { text: 'go', turnId: 't-next' }, async () => ({}))
  for (let i = 0; i < 1000; i++) await Promise.resolve()
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1'])
  release()
  await started
  await settled(3)
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1', '%9 draft 0'])
})

// #2806: a counted prompt's turn start whose turn.start run is refused twice leaves the pane done,
// so the mark keeps its 1 and the start says so: a 0 then would let auto restart that turn.
test("a counted start whose turn.start run is refused twice writes no 0 and says so", async () => {
  type Hook = (...args: unknown[]) => Promise<unknown>
  const hooks: Record<string, Hook> = {}
  register((event: string, ...rest: unknown[]) => {
    if (['session.start', 'prompt.submit', 'turn.start'].includes(event)) {
      // the first hook of each: wakes.js hooks prompt.submit too, after draft.js
      hooks[event] ??= rest[rest.length - 1] as Hook
    }
    return { catch: () => undefined }
  })
  const store: Record<string, unknown> = {}
  const runs: (readonly string[])[] = []
  const logs: string[] = []
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? '%9' : undefined) },
    session: { id: async () => SID },
    store: {
      get: async (key: string) => store[key],
      set: async (key: string, value: unknown) => void (store[key] = value),
    },
    tool: { register: async () => ({ tool: 'mcp__cockpit-events__message' }) },
    prompt: { read: async () => ({ text: '', cursor: 0 }) },
    clock: { after: () => ({ cancel: () => {} }) },
    ui: { log: (text: string) => void logs.push(text) },
    process: {
      hookEnv: async () => ({ CLAUDE_PID: '42' }),
      run: async (argv: readonly string[]) => {
        runs.push(argv)
        if (argv[0]!.endsWith('/cockpit-event')) throw new Error('timed out')
        return { ...OK, stdout: argv[0] === 'tmux' ? '\x1f\x1f\x1f\n' : '' }
      },
    },
  }
  const drafts = () =>
    runs.filter(a => a[1] === 'account-mod' && a[3] === 'draft').map(a => a.slice(2).join(' '))
  const settled = async (n: number) => {
    for (let i = 0; i < 1000 && drafts().length < n; i++) await Promise.resolve()
  }
  await hooks['session.start']!(mod, { cwd: '/' }, async (x: unknown) => x)
  await settled(1)
  const sent = { text: 'go', turnId: 't-run', origin: { kind: 'composer' } }
  await hooks['prompt.submit']!(mod, sent, async (e: { text: string }) => ({ text: e.text }))
  await settled(2)
  await hooks['turn.start']!(mod, { text: 'go', turnId: 't-next' }, async () => ({}))
  for (let i = 0; i < 1000; i++) await Promise.resolve()
  expect(runs.filter(a => a[0]!.endsWith('/cockpit-event'))).toHaveLength(2)
  expect(drafts()).toEqual(['%9 draft 0', '%9 draft 1'])
  expect(logs).toEqual([NOT_RUNNING])
})
