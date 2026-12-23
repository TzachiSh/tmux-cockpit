// The draft mark's contract (draft.js, #2673): what the mod has agent-state's account-mod draft
// write into its pane's @cockpit_draft as the person's prompt box fills and empties, for auto mode's switch,
// which restarts a pane only while the mark reads 0 for the claude the pane runs. Each test drives
// the module through a stand-in for the mods API: the pane's TMUX_PANE, the claude's CLAUDE_PID,
// the box at the start, and the verb's runs, which it keeps. No tmux and no verb run.
import { expect, test } from 'claude-code/testing'

import { draft, draftEnd, draftStart, draftTurn, draftWait, mark } from '../hooks/draft.js'

const OK = { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false }
const VERB = ['/mod/../../scripts/agent-state', 'account-mod', '%3', 'draft']
// Lets every promise that can settle settle: a hook module has no timers, as account.test.ts says.
const settle = async () => {
  for (let i = 0; i < 1000; i++) await Promise.resolve()
}

type Hook = (...args: unknown[]) => unknown
type Init = { env?: Record<string, string>; timeoutMs?: number }

// A pane %3 whose verb keeps each run's argv and init and answers with `answer` (OK when it gives
// none), a box that holds `box` at the start, in `state` so a test can change it, and the hooks
// draft() registers, by event, with the matcher each was given. Its clock keeps each wait asked
// for, which a test ends by hand.
function world(answer: (n: number) => unknown = () => OK, pane: string | undefined = '%3', box = '') {
  const runs: { argv: readonly string[]; init: Init }[] = []
  const env = { CLAUDE_PID: '42' }
  // `read`, when set, holds each box read until it settles, and `fail` makes each one reject
  const state: { box: string; read?: Promise<void>; fail?: boolean } = { box }
  const waits: { ms: number; fn: () => void }[] = []
  const said: { text: string; to: string }[] = []
  const $ = {
    plugin: { root: '/mod' },
    ui: { log: (text: string, o: { to: string }) => void said.push({ text, to: o.to }) },
    clock: {
      after: (ms: number, fn: () => void) => {
        waits.push({ ms, fn })
        return { cancel: () => {} }
      },
    },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? pane : undefined) },
    prompt: {
      read: async () => {
        const text = state.box
        await state.read
        if (state.fail) throw new Error('read refused')
        return { text, cursor: text.length }
      },
    },
    process: {
      hookEnv: async () => env,
      run: async (argv: readonly string[], init: Init) => {
        runs.push({ argv, init })
        return answer(runs.length)
      },
    },
  }
  const hooks: Record<string, Hook> = {}
  const matchers: Record<string, unknown> = {}
  draft((name: string, ...rest: unknown[]) => {
    hooks[name] = rest[rest.length - 1] as Hook
    if (rest.length > 1) matchers[name] = rest[0]
  })
  // each draft run's value, each checked to be the verb for %3 with this claude's CLAUDE_PID,
  // bounded
  const marks = () =>
    runs.filter(({ argv }) => argv[1] === 'account-mod').map(({ argv, init }) => {
      expect(argv.slice(0, 4)).toEqual(VERB)
      expect(argv).toHaveLength(5)
      expect(init).toEqual({ env: { CLAUDE_PID: '42' }, timeoutMs: 1500 })
      return argv[4]
    })
  // a prompt the person sends at this terminal, with the id of the turn it was typed over or none
  const send = (turnId?: string, text = 'go') =>
    hooks['prompt.submit'](
      $,
      { text, ...(turnId ? { turnId } : {}), origin: { kind: 'composer' } },
      async (e: { text: string }) => ({ text: e.text }),
    )
  // a main turn's end as register.js hands it over: noted, then the wait once its hooks ran
  const end = () => draftWait($, draftEnd())
  // every run in order: a draft run's value, or auto for the auto request, checked to be
  // agent-state's request auto for %3, bounded
  const order = () =>
    runs.map(({ argv, init }) => {
      if (argv[1] === 'account-mod') return argv[4]
      expect(argv).toEqual(['/mod/../../scripts/agent-state', 'request', 'auto', '%3'])
      expect(init).toEqual({ timeoutMs: 1500 })
      return 'auto'
    })
  return { $, runs, hooks, matchers, marks, order, env, state, waits, said, send, end }
}

test('a session start writes the box as it stands: 0 when empty, 1 when it holds text', async () => {
  const empty = world()
  await draftStart(empty.$)
  expect(empty.marks()).toEqual(['0'])
  // a start also comes at an enable or a reload, with the person's text in the box
  const typed = world(undefined, '%3', 'half a prompt')
  await draftStart(typed.$)
  expect(typed.marks()).toEqual(['1'])
})

test('the mark is written only when the box goes from empty to text or back', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  await mark(w.$, true)
  await mark(w.$, false)
  await mark(w.$, false)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '0', '1'])
})

test('each edit marks the box it leaves, and a change but a clear marks the box as it stands', async () => {
  const w = world()
  await draftStart(w.$)
  const edit = (text: string) => w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text, cursor: text.length }))
  const change = (text: string, kind: string) =>
    w.hooks['prompt.change'](w.$, { text, cursor: 0, origin: { kind } }, async (e: unknown) => e)
  expect(await edit('h')).toEqual({ text: 'h', cursor: 1 })
  await mark(w.$, true)
  await change('', 'clear')
  await mark(w.$, true)
  await edit('')
  await mark(w.$, false)
  await change('up', 'history')
  await mark(w.$, true)
  await change('', 'undo')
  await mark(w.$, false)
  expect(w.marks()).toEqual(['0', '1', '0', '1', '0'])
})

test('a clear keeps the 1, and the prompt the person sends writes the box once the hooks beneath ran', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  await w.hooks['prompt.change'](w.$, { text: '', cursor: 0, origin: { kind: 'clear' } }, async (e: unknown) => e)
  expect(w.matchers['prompt.submit']).toEqual({ origin: { kind: 'composer' } })
  let entered = () => {}
  const beneath = new Promise<void>(r => (entered = r))
  const sent = w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => {
    await beneath
    return { text: e.text }
  })
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  entered()
  expect(await sent).toEqual({ text: 'go' })
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("text typed while the submit's hooks run keeps the 1 the submit would have cleared", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  let entered = () => {}
  const beneath = new Promise<void>(r => (entered = r))
  const sent = w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => {
    await beneath
    return { text: e.text }
  })
  await settle()
  w.state.box = 'x'
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: 'x', cursor: 1 }))
  entered()
  await sent
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

// The ruling on the read and the mark: an edit that comes while a box read runs marks a newer box,
// and the read, which saw the box before it, writes nothing over it.
test("an edit while the submit's box read runs is not written over by that read", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => ({ text: e.text }))
  await settle()
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: 'x', cursor: 1 }))
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

test("an edit while the session start's box read runs is not written over by that read", async () => {
  const w = world()
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  const started = draftStart(w.$)
  await settle()
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: 'x', cursor: 1 }))
  done()
  await started
  await settle()
  expect(w.marks()).toEqual(['1'])
})

test("a history change while the submit's box read runs is not written over by that read", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => ({ text: e.text }))
  await settle()
  await w.hooks['prompt.change'](w.$, { text: 'up', cursor: 2, origin: { kind: 'history' } }, async (e: unknown) => e)
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

test("a clear while the submit's box read runs marks nothing, and the read still writes the 0", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => ({ text: e.text }))
  await settle()
  await w.hooks['prompt.change'](w.$, { text: '', cursor: 0, origin: { kind: 'clear' } }, async (e: unknown) => e)
  expect(w.marks()).toEqual(['0', '1'])
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("an unload while the submit's box read runs leaves the unset last", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => ({ text: e.text }))
  await settle()
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1', '-'])
})

test('a nested claude, whose write agent-state answers 3, writes no more marks', async () => {
  const w = world(n => (n === 2 ? { ...OK, exitCode: 3 } : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  await mark(w.$, false)
  await mark(w.$, true)
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  expect(w.marks()).toEqual(['0', '1'])
})

test('a prompt a hook beneath dropped writes nothing', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  expect(await w.hooks['prompt.submit'](w.$, { text: 'go' }, async () => ({ drop: 'no' }))).toEqual({ drop: 'no' })
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1'])
})

test('a write the verb refuses is tried once more at once, and not again', async () => {
  const w = world(n => (n === 2 ? { ...OK, exitCode: 1 } : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
})

test('a write that fails twice, refused or rejected, is written again at the next edit', async () => {
  const w = world(n => {
    if (n === 2) return { ...OK, exitCode: 4 }
    if (n === 3) throw new Error('no verb here')
    return OK
  })
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1'])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1'])
})

test('a hookEnv that rejects runs no verb, and the next edit tries again', async () => {
  const w = world()
  await draftStart(w.$)
  w.$.process.hookEnv = async () => {
    throw new Error('hookEnv refused')
  }
  await mark(w.$, true)
  w.$.process.hookEnv = async () => w.env
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1'])
})

test('a 1 still running holds the 0 after it until it ends', async () => {
  let release = () => {}
  const gate = new Promise<void>(r => (release = r))
  const w = world(n => (n === 2 ? gate.then(() => OK) : OK))
  await draftStart(w.$)
  const one = mark(w.$, true)
  const zero = mark(w.$, false)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  release()
  await one
  await zero
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('an unload of the plugin unsets the mark before the end goes on', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.matchers['session.end']).toEqual({ reason: 'unload' })
  let seen: string[] = []
  const r = await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => {
    seen = w.marks()
    return { sessionId: 's' }
  })
  expect(r).toEqual({ sessionId: 's' })
  expect(seen).toEqual(['0', '1', '-'])
})

test('outside tmux no verb runs', async () => {
  const w = world(undefined, undefined)
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.runs).toEqual([])
})

// #2806: a prompt sent while a turn runs waits in Claude Code's queue, and a restart would lose
// it, so the mark reads 1 for it until its turn starts, the box empty or not.
test('a prompt sent over a running turn writes 1 with the box empty, and its turn start writes 0', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("the 1 is written before the prompt goes down, as its turn may start first", async () => {
  const w = world()
  await draftStart(w.$)
  let entered = () => {}
  const beneath = new Promise<void>(r => (entered = r))
  const e = { text: 'go', turnId: 't1', origin: { kind: 'composer' } }
  const sent = w.hooks['prompt.submit'](w.$, e, async (x: { text: string }) => {
    await beneath
    return { text: x.text }
  })
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  entered()
  await sent
})

test('a turn start of another text, a notification or a peer, keeps the 1', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  draftTurn(w.$, '<task-notification>')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('two prompts sent over a running turn: the first start keeps the 1, the second writes 0', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send('t1', 'more')
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'more')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('a prompt sent at idle while one is counted is counted too, as it may queue behind it', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send(undefined, 'next')
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'next')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('a prompt sent at idle with none counted counts nothing', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send()
  await settle()
  expect(w.marks()).toEqual(['0'])
  w.end()
  expect(w.waits).toEqual([])
})

// #2806: a prompt that went into the running turn starts no turn. The Stop's auto run found the 1
// and left the pane, so once the count goes and its 0 is written, the auto request goes out, once,
// and only after that write ended.
test('an absorbed prompt: the turn ends, 10 s pass, the mark goes to 0, then one auto request', async () => {
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const w = world(n => (n === 3 ? held.then(() => OK) : OK))
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0'])
  release()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
  expect(w.said).toEqual([])
})

test('a queued prompt: its turn starts before the wait ends, and the wait asks for no auto run', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  draftTurn(w.$, 'go')
  await settle()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0'])
})

test("a turn started during a turn end's wait keeps the count that wait would let go", async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send('t1', 'more')
  w.end()
  draftTurn(w.$, 'go')
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
})

test('text typed during the wait keeps the 1 when the count goes, and no auto run goes out', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.state.box = 'more'
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: 'more', cursor: 4 }))
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
})

test('a compaction running when the wait ends, or one that ended during it, makes it wait once more', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  let done = () => {}
  const compacted = new Promise<void>(r => (done = r))
  const sub = { trigger: 'auto', agentId: 'a1', messages: [] }
  await w.hooks['session.compact'](w.$, sub, async () => ({ messages: [] }))
  const c = w.hooks['session.compact'](w.$, { trigger: 'manual', messages: [] }, async () => {
    await compacted
    return { messages: [] }
  })
  await settle()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits.map(t => t.ms)).toEqual([10000, 10000])
  done()
  await c
  expect(w.waits).toHaveLength(2)
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits).toHaveLength(3)
  w.waits[2]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

test('a compaction that starts and ends inside the wait keeps the 1 for one more wait', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  await w.hooks['session.compact'](w.$, { trigger: 'auto', messages: [] }, async () => ({ messages: [] }))
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits).toHaveLength(2)
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

test("a compaction whose next(e) rejects still ends, and the wait after it lets the count go", async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  const failed = w.hooks['session.compact'](w.$, { trigger: 'auto', messages: [] }, async () => {
    throw new Error('compaction failed')
  })
  let said = ''
  try {
    await failed
  } catch (x) {
    said = String(x)
  }
  expect(said).toContain('compaction failed')
  w.waits[0]!.fn()
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

test('a prompt sent at idle during the wait is not emptied by it, and the next wait lets both go', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  await w.send(undefined, 'next')
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits).toHaveLength(2)
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

test('a 0 write that fails twice at the let-go asks for no auto run, and says so once', async () => {
  const w = world(n => ([3, 4].includes(n) ? { ...OK, exitCode: 1 } : OK))
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', '0'])
  expect(w.said.map(s => s.to)).toEqual(['transcript'])
})

test('a let-go whose write an unload stopped says nothing', async () => {
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.state.read = held
  w.waits[0]!.fn()
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  release()
  await settle()
  expect(w.order()).toEqual(['0', '1', '-'])
  expect(w.said).toEqual([])
})

test('two counted prompts of the same text: each start takes one off', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send('t1')
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('a prompt a hook beneath rewrote is counted by the text its turn proceeds with', async () => {
  const w = world()
  await draftStart(w.$)
  const e = { text: 'go', turnId: 't1', origin: { kind: 'composer' } }
  await w.hooks['prompt.submit'](w.$, e, async () => ({ text: 'go, with context' }))
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go, with context')
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('an auto request that fails is tried once more at once, and two failures are said once', async () => {
  // agent-state request exits 0 on its own failures: what fails is the run, rejected at its bound
  const w = world(n => {
    if ([4, 8, 9].includes(n)) throw new Error('timed out')
    return OK
  })
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto'])
  expect(w.said).toEqual([])
  await w.send('t2')
  w.end()
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto', '1', '0', 'auto', 'auto'])
  expect(w.said.map(s => s.to)).toEqual(['transcript'])
  expect(w.said[0]!.text).toContain('auto mode was not asked to move %3')
})

test('a box read that rejects at the let-go asks for no auto run, and says so', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.state.fail = true
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.said.map(s => s.to)).toEqual(['transcript'])
})

test('a reload during the wait ends the count, and the wait asks for no auto run', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  await draftStart(w.$)
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0'])
})

test('a nested claude, whose write agent-state answers 3, asks for no auto run', async () => {
  const w = world(n => (n === 1 ? { ...OK, exitCode: 3 } : OK))
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0'])
})

test('an unload ends the count: a later mark of an empty box writes 0', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await settle()
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  await mark(w.$, false)
  expect(w.marks()).toEqual(['0', '1', '-', '0'])
})

test('a turn end with no prompt counted asks for no wait', async () => {
  const w = world()
  await draftStart(w.$)
  w.end()
  expect(w.waits).toEqual([])
})

test('text in the box keeps the 1 when the counted prompt starts its turn', async () => {
  const w = world(undefined, '%3', '')
  await draftStart(w.$)
  await w.send('t1')
  w.state.box = 'more'
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: 'more', cursor: 4 }))
  draftTurn(w.$, 'go')
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

test('a prompt sent over a running turn that a hook beneath dropped is counted no more', async () => {
  const w = world()
  await draftStart(w.$)
  const e = { text: 'go', turnId: 't1', origin: { kind: 'composer' } }
  expect(await w.hooks['prompt.submit'](w.$, e, async () => ({ drop: 'no' }))).toEqual({ drop: 'no' })
  await settle()
  await mark(w.$, false)
  expect(w.marks()).toEqual(['0', '1', '0'])
})
