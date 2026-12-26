// The draft mark's contract (draft.js, #2673): what the mod has agent-state's account-mod draft
// write into its pane's @cockpit_draft as the person's prompt box fills and empties, for auto mode's switch,
// which restarts a pane only while the mark reads 0 for the claude the pane runs. Each test drives
// the module through a stand-in for the mods API: the pane's TMUX_PANE, the claude's CLAUDE_PID,
// the box at the start, and the verb's runs, which it keeps. No tmux and no verb run.
import { expect, test } from 'claude-code/testing'

import { draft, draftEnd, draftStart, draftTurn, draftWait, mark } from '../hooks/draft.js'
import { PERSON } from '../hooks/wakes.js'

const OK = { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false }
const VERB = ['/mod/../../scripts/agent-state', 'account-mod', '%3', 'draft']
// Lets every promise that can settle settle: the stand-in's $ is promises alone, and a hook module
// has no timers.
const settle = async () => {
  for (let i = 0; i < 1000; i++) await Promise.resolve()
}

type Hook = (...args: unknown[]) => unknown
type Init = { env?: Record<string, string>; timeoutMs?: number }
const US = String.fromCharCode(31)
// A main turn start's line that ran, for draftTurn
const RAN = Promise.resolve(true)

// A pane %3 whose verb keeps each run's argv and init and answers with `answer` (OK when it gives
// none), a box that holds `box` at the start, in `state` so a test can change it, the hooks
// draft() registers, by event, with the matcher each was given, and each line the mod says with
// $.ui.log in `logs`, redacted by $.session.redact, which masks "sk-zz". tmux itself answers the
// mod's own calls from `tm`: @cockpit_switch as `tm.sw`, and the removal of the mark (`tm.unset`)
// as tmux that removes it, keeps it, exits 1 or rejects, held until `tm.hold` settles when set.
// `seq` lists the verb's values and tmux's calls, `unset` or `read`, in the order they started.
// An empty `pane` is no tmux. Its clock keeps each wait asked for, which a test ends by hand.
function world(answer: (n: number) => unknown = () => OK, pane = '%3', box = '') {
  const runs: { argv: readonly string[]; init: Init }[] = []
  const logs: { text: string; to: string }[] = []
  const seq: string[] = []
  const tm: { sw: string; unset: 'gone' | 'kept' | 'fail' | 'throw'; hold?: Promise<void> } = { sw: 'auto', unset: 'gone' }
  const tmux = async (argv: readonly string[]) => {
    if (argv[1] === 'set-option') {
      seq.push('unset')
      expect(argv).toEqual([
        'tmux', 'set-option', '-pqu', '-t', '%3', '@cockpit_draft', ';', 'set-option', '-pqu', '-t', '%3', '@cockpit_draft',
        ';', 'display-message', '-p', '-t', '%3', `#{@cockpit_draft}${US}#{@cockpit_switch}`,
      ])
      await tm.hold
      if (tm.unset === 'throw') throw new Error('no tmux here')
      if (tm.unset === 'fail') return { ...OK, exitCode: 1 }
      return { ...OK, stdout: `${tm.unset === 'kept' ? '0 42:1' : ''}${US}${tm.sw}\n` }
    }
    seq.push('read')
    expect(argv).toEqual(['tmux', 'display-message', '-p', '-t', '%3', '#{@cockpit_switch}'])
    return { ...OK, stdout: `${tm.sw}\n` }
  }
  const env = { CLAUDE_PID: '42' }
  // `read`, when set, holds each box read until it settles, and `fail` makes each one reject
  const state: { box: string; read?: Promise<void>; fail?: boolean } = { box }
  const waits: { ms: number; fn: () => void }[] = []
  const $ = {
    plugin: { root: '/mod' },
    clock: {
      after: (ms: number, fn: () => void) => {
        waits.push({ ms, fn })
        return { cancel: () => {} }
      },
    },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? pane : undefined) },
    ui: { log: (text: string, o: { to: string }) => void logs.push({ text, to: o.to }) },
    session: { redact: async (text: string) => text.replaceAll('sk-zz', '[masked]') },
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
        if (argv[0] === 'tmux') return tmux(argv)
        runs.push({ argv, init })
        seq.push(argv[4] ?? '')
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
  // every run in order: a draft run's value, or a request's verb, auto or retry, checked to be
  // agent-state's request of that verb for %3, bounded
  const order = () =>
    runs.map(({ argv, init }) => {
      if (argv[1] === 'account-mod') return argv[4]
      expect(['auto', 'retry']).toContain(argv[2])
      expect(argv).toEqual(['/mod/../../scripts/agent-state', 'request', argv[2], '%3'])
      expect(init).toEqual({ timeoutMs: 1500 })
      return argv[2]
    })
  return { $, runs, hooks, matchers, marks, order, env, state, waits, logs, seq, tm, send, end }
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

test("a clear keeps the 1, and the prompt the person sends writes its 0 only once its turn start's line ran", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  await w.hooks['prompt.change'](w.$, { text: '', cursor: 0, origin: { kind: 'clear' } }, async (e: unknown) => e)
  expect((w.matchers['prompt.submit'] as { origin: unknown }).origin).toBe(PERSON)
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
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("text typed while the submit's hooks run keeps the 1 its turn start would have cleared", async () => {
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
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

// The ruling on the read and the mark: an edit that comes while a box read runs marks a newer box,
// and the read, which saw the box before it, writes nothing over it.
test("an edit while the start's box read runs is not written over by that read", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.send()
  draftTurn(w.$, 'go', RAN)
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

test("a history change while the start's box read runs is not written over by that read", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.send()
  draftTurn(w.$, 'go', RAN)
  await settle()
  await w.hooks['prompt.change'](w.$, { text: 'up', cursor: 2, origin: { kind: 'history' } }, async (e: unknown) => e)
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
})

test("a clear while the start's box read runs marks nothing, and the read still writes the 0", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.send()
  draftTurn(w.$, 'go', RAN)
  await settle()
  await w.hooks['prompt.change'](w.$, { text: '', cursor: 0, origin: { kind: 'clear' } }, async (e: unknown) => e)
  expect(w.marks()).toEqual(['0', '1'])
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("an unload while the start's box read runs leaves the unset last", async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.state.box = ''
  let done = () => {}
  w.state.read = new Promise<void>(r => (done = r))
  await w.send()
  draftTurn(w.$, 'go', RAN)
  await settle()
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  done()
  await settle()
  expect(w.marks()).toEqual(['0', '1', '-'])
})

test('a box read that rejects writes no 0, leaves the 1, and says so in the debug log alone', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.$.prompt.read = async () => {
    throw new Error('no box here')
  }
  await w.send()
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  expect(w.logs).toEqual([
    { text: 'cockpit: the draft mark was left as it was, as the prompt box could not be read: no box here', to: 'debug' },
  ])
})

// The lines a write that fails says, by the mark it could not write (draft.js), before its why.
const SAID_1 =
  'cockpit: the draft mark could not say this pane holds your text, typed or queued, and this Claude has written no mark of its own yet, so a mark from before may still stand and auto mode may restart this Claude and lose that text'
const REMOVED = 'cockpit: the draft mark could not say this pane holds your text, typed or queued, so the mark was removed and auto mode leaves this Claude'
const KEPT =
  'cockpit: the draft mark could not say this pane holds your text, typed or queued, and removing it failed too, so auto mode may restart this Claude and lose that text'
const SAID_0 = 'cockpit: the draft mark could not say the prompt box is empty, so auto mode leaves this Claude'
const SAID_UNSET = 'cockpit: the draft mark could not be removed as the plugin unloads, so auto mode still reads it'
const UNSET_GONE = 'cockpit: the draft mark could not be removed through agent-state as the plugin unloads, so tmux removed it itself'
const FAIL = { ...OK, exitCode: 1 }
// what a FAIL says as its why
const WHY = 'agent-state account-mod exited 1: nothing on stderr'

test('a 1 that fails twice after a landed write removes the mark, says why, and the next edit writes again', async () => {
  const w = world(n => (n === 2 || n === 3 ? { ...OK, exitCode: 2, stderr: 'board for sk-zz is too old\nmore\n' } : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.seq).toEqual(['0', '1', '1', 'unset'])
  expect(w.logs).toEqual([
    { text: `${REMOVED}: agent-state account-mod exited 2: board for [masked] is too old`, to: 'transcript' },
  ])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1'])
})

test('a 1 that fails twice before a 0 or 1 of this claude landed removes nothing', async () => {
  const w = world(n => (n <= 4 ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.seq).toEqual(['0', '0', 'read', '1', '1', 'read'])
  expect(w.logs.map(l => l.text)).toEqual([`${SAID_0}: ${WHY}`, `${SAID_1}: ${WHY}`])
})

test('a removal that fails, or that tmux does not keep, is said', async () => {
  for (const how of ['fail', 'kept', 'throw'] as const) {
    const w = world(n => (n === 1 ? OK : FAIL))
    w.tm.unset = how
    await draftStart(w.$)
    await mark(w.$, true)
    expect(w.seq).toEqual(['0', '1', '1', 'unset', ...(how === 'kept' ? [] : ['read'])])
    expect(w.logs).toEqual([{ text: `${KEPT}: ${WHY}`, to: 'transcript' }])
    const u = world(n => (n === 1 ? OK : FAIL))
    u.tm.unset = how
    await draftStart(u.$)
    await u.hooks['session.end'](u.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
    expect(u.seq).toEqual(['0', '-', '-', 'unset', ...(how === 'kept' ? [] : ['read'])])
    expect(u.logs).toEqual([{ text: `${SAID_UNSET}: ${WHY}`, to: 'transcript' }])
  }
})

test('an unset that fails twice at an unload after a landed write removes the mark with tmux', async () => {
  const w = world(n => (n === 1 ? OK : FAIL))
  await draftStart(w.$)
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  expect(w.seq).toEqual(['0', '-', '-', 'unset'])
  expect(w.logs).toEqual([{ text: `${UNSET_GONE}: ${WHY}`, to: 'transcript' }])
})

test('a 0 asked while the removal runs lands after it', async () => {
  let release = () => {}
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  w.tm.hold = new Promise<void>(r => (release = r))
  await draftStart(w.$)
  void mark(w.$, true)
  await settle()
  void mark(w.$, false)
  await settle()
  expect(w.seq).toEqual(['0', '1', '1', 'unset'])
  release()
  await mark(w.$, false)
  await settle()
  expect(w.seq).toEqual(['0', '1', '1', 'unset', '0'])
})

test('an unload while the removal runs leaves no mark', async () => {
  let release = () => {}
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  w.tm.hold = new Promise<void>(r => (release = r))
  await draftStart(w.$)
  void mark(w.$, true)
  await settle()
  const end = w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  await settle()
  expect(w.seq).toEqual(['0', '1', '1', 'unset'])
  release()
  await end
  expect(w.seq).toEqual(['0', '1', '1', 'unset', '-'])
})

test('while @cockpit_switch is not auto a failed write goes to the debug log alone', async () => {
  const w = world(n => (n === 1 || n === 4 ? OK : FAIL), '%3', 'half')
  w.tm.sw = 'key'
  await draftStart(w.$)
  await mark(w.$, false)
  w.tm.sw = 'auto'
  await mark(w.$, true)
  await mark(w.$, false)
  w.tm.sw = 'key'
  await mark(w.$, true)
  expect(w.seq).toEqual(['1', '0', '0', 'read', '1', '0', '0', 'read', '1', '1', 'unset'])
  expect(w.logs).toEqual([
    { text: `${SAID_0}: ${WHY}`, to: 'debug' },
    { text: `${SAID_0}: ${WHY}`, to: 'transcript' },
    { text: `${REMOVED}: ${WHY}`, to: 'debug' },
  ])
})

test('a new session removes nothing until a write of its own lands', async () => {
  const w = world(n => (n === 1 ? OK : FAIL))
  await draftStart(w.$)
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.seq).toEqual(['0', '0', '0', 'read', '1', '1', 'read'])
})

test('a 1 that fails twice with no edit after says so on the transcript, then in the debug log until a 1 lands', async () => {
  const fails = new Set([2, 3, 4, 5, 8, 9])
  const w = world(n => (fails.has(n) ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  await mark(w.$, true)
  await mark(w.$, true)
  await mark(w.$, false)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1', '1', '1', '0', '1', '1'])
  expect(w.logs).toEqual([
    { text: `${REMOVED}: ${WHY}`, to: 'transcript' },
    { text: `${REMOVED}: ${WHY}`, to: 'debug' },
    { text: `${REMOVED}: ${WHY}`, to: 'transcript' },
  ])
})

test('a new session says a failed write on the transcript again', async () => {
  const w = world(n => (n === 1 || n === 4 ? OK : FAIL))
  await draftStart(w.$)
  await mark(w.$, true)
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '0', '1', '1'])
  expect(w.logs).toEqual([
    { text: `${REMOVED}: ${WHY}`, to: 'transcript' },
    { text: `${REMOVED}: ${WHY}`, to: 'transcript' },
  ])
})

test('a 0 and an unset that fail twice each say what they leave', async () => {
  const w = world(n => (n === 1 ? OK : FAIL))
  await draftStart(w.$)
  await mark(w.$, true)
  await mark(w.$, false)
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  expect(w.marks()).toEqual(['0', '1', '1', '0', '0', '-', '-'])
  expect(w.logs.map(l => l.text)).toEqual([`${REMOVED}: ${WHY}`, `${SAID_0}: ${WHY}`, `${UNSET_GONE}: ${WHY}`])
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

test('a prompt sent at idle that a hook beneath dropped is counted no more, and the box is read again', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  expect(await w.hooks['prompt.submit'](w.$, { text: 'go' }, async () => ({ drop: 'no' }))).toEqual({ drop: 'no' })
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
  expect(w.waits).toEqual([])
})

test('a write the verb refuses is tried once more at once, and not again', async () => {
  const w = world(n => (n === 2 ? { ...OK, exitCode: 1 } : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
})

test('a 0 that fails twice, refused or rejected, is written again at the next edit', async () => {
  const w = world(n => {
    if (n === 2) return { ...OK, exitCode: 4 }
    if (n === 3) throw new Error('no verb here')
    return OK
  }, '%3', 'half')
  await draftStart(w.$)
  await mark(w.$, false)
  expect(w.marks()).toEqual(['1', '0', '0'])
  await mark(w.$, false)
  expect(w.marks()).toEqual(['1', '0', '0', '0'])
  await mark(w.$, false)
  expect(w.marks()).toEqual(['1', '0', '0', '0'])
})

test('a hookEnv that rejects runs no verb, removes the mark, says why, and the next edit tries again', async () => {
  const w = world()
  await draftStart(w.$)
  w.$.process.hookEnv = async () => {
    throw new Error('hookEnv refused')
  }
  await mark(w.$, true)
  w.$.process.hookEnv = async () => w.env
  await mark(w.$, true)
  expect(w.seq).toEqual(['0', 'unset', '1'])
  expect(w.logs.map(l => l.text)).toEqual([
    `${REMOVED}: Claude Code's hookEnv was refused or failed, so no CLAUDE_PID names this claude`,
  ])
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
  const w = world(undefined, '')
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
  draftTurn(w.$, 'go', RAN)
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
  draftTurn(w.$, '<task-notification>', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('two prompts sent over a running turn: the first start keeps the 1, the second writes 0', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send('t1', 'more')
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'more', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('a prompt sent at idle while one is counted is counted too, as it may queue behind it', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send(undefined, 'next')
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'next', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

// #2862: a prompt sent at idle is counted too, so its 0 comes only from its own turn start's
// line, which writes running. The settings hooks beneath the submit write running as well, but a
// write tmux did not answer in time may land after a 0 written at the submit, and with no settings
// hook nothing writes running before that line: an auto run in between would restart the turn.
test("a prompt sent at idle writes no 0 until its turn start's line ran", async () => {
  let ran = (_: boolean) => {}
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  await w.send()
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go', new Promise<boolean>(r => (ran = r)))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  ran(true)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
  // the wait from the submit then finds the turn started and lets nothing go
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0'])
})

// #2862: the turn a prompt at idle starts may begin before next(e) resolves, as a counted one's
// may (above): the wait from the submit counts the starts from before it went down, so it finds
// that start, and a 1 that start's failed line kept stays until the turn's end, with no auto run
// asked for while the turn runs.
test('a prompt at idle whose turn starts before its submit returns: the wait asks for no auto run', async () => {
  const w = world()
  await draftStart(w.$)
  const e = { text: 'go', origin: { kind: 'composer' } }
  await w.hooks['prompt.submit'](w.$, e, async (x: { text: string }) => {
    draftTurn(w.$, 'go', Promise.resolve(false))
    return { text: x.text }
  })
  await settle()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  w.end()
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

// #2862: a prompt sent at idle may start no main turn: a built-in command such as /cost or
// /clear, an empty prompt, or one the person stopped with Escape before its turn started. Its
// count goes SETTLE_MS after the submit, and a retry is asked for once (#2673): no Stop's auto run
// left the pane, so only a spent mark of its own claude runs one.
test('a prompt at idle that starts no turn: 10 s after the submit, the 0, then one retry request', async () => {
  for (const text of ['/cost', '']) {
    const w = world()
    await draftStart(w.$)
    await w.send(undefined, text)
    await settle()
    expect(w.order()).toEqual(['0', '1'])
    expect(w.waits.map(t => t.ms)).toEqual([10000])
    w.waits[0]!.fn()
    await settle()
    expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  }
})

// #2862: /clear starts no main turn and raises no session start for the mod (register.js), so
// its count goes at the bound: the 0, then one retry request.
test('a /clear sent at idle: the wait from its submit writes the 0, then one retry request', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send(undefined, '/clear')
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
})

// #2862: a prompt stopped with Escape before its turn started has no turn start. Its turn's end,
// if one comes, waits once more beside the submit's wait, and whichever ends first writes the 0
// and asks for its own request, a retry from the submit's: the other finds the count gone.
test('a prompt stopped with Escape before its turn started: the 0, then one retry request', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send()
  w.end()
  expect(w.waits.map(t => t.ms)).toEqual([10000, 10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  const none = world()
  await draftStart(none.$)
  await none.send()
  none.waits[0]!.fn()
  await settle()
  expect(none.order()).toEqual(['0', '1', '0', 'retry'])
})

// #2862: the 1 of a prompt sent at idle never stays for good. A peer's or a notification's turn
// that starts inside the wait ends it with the count kept, and that turn's end waits again and
// lets it go. A start whose line did not run puts the prompt back, and that turn's end lets it go.
test("a prompt at idle keeps its 1 through another's turn or a start whose line failed, and that turn's end lets it go", async () => {
  const peer = world()
  await draftStart(peer.$)
  await peer.send()
  draftTurn(peer.$, '<task-notification>', RAN)
  peer.waits[0]!.fn()
  await settle()
  expect(peer.order()).toEqual(['0', '1'])
  peer.end()
  expect(peer.waits.map(t => t.ms)).toEqual([10000, 10000])
  peer.waits[1]!.fn()
  await settle()
  expect(peer.order()).toEqual(['0', '1', '0', 'auto'])
  const lost = world()
  await draftStart(lost.$)
  await lost.send()
  draftTurn(lost.$, 'go', Promise.resolve(false))
  await settle()
  lost.waits[0]!.fn()
  await settle()
  expect(lost.order()).toEqual(['0', '1'])
  lost.end()
  lost.waits[1]!.fn()
  await settle()
  expect(lost.order()).toEqual(['0', '1', '0', 'auto'])
})

// #2862: a submit whose hooks beneath reject, as at an Escape while they still run, or whose
// dispatch aborts with its next(e) never settled, still ends: its wait starts then, and lets the
// count go with one retry request, so its 1 never stays for good.
test("a submit at idle whose next(e) rejects, or whose signal aborts first, still lets its 1 go", async () => {
  const w = world()
  await draftStart(w.$)
  const e = { text: 'go', origin: { kind: 'composer' } }
  await expect(
    w.hooks['prompt.submit'](w.$, e, async () => {
      throw new Error('interrupted')
    }),
  ).rejects.toThrow('interrupted')
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  const a = world()
  await draftStart(a.$)
  const stop = new AbortController()
  const never = Object.assign(() => new Promise(() => {}), { signal: stop.signal })
  void a.hooks['prompt.submit'](a.$, e, never)
  await settle()
  expect(a.waits).toEqual([])
  stop.abort()
  expect(a.waits.map(t => t.ms)).toEqual([10000])
  a.waits[0]!.fn()
  await settle()
  expect(a.order()).toEqual(['0', '1', '0', 'retry'])
})

// #2862: a wait that ends while a later prompt's submit hooks still run waits once more, as that
// prompt's own wait starts only once its submit ends: the 0 never lands under a submit in flight.
test('a wait that ends while a later submit is still in flight waits once more', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  let entered = () => {}
  const beneath = new Promise<void>(r => (entered = r))
  const e = { text: 'next', origin: { kind: 'composer' } }
  const sent = w.hooks['prompt.submit'](w.$, e, async (x: { text: string }) => {
    await beneath
    return { text: x.text }
  })
  // the submit is let go in a finally, so a red here leaves no submit in flight for the rows after
  try {
    await settle()
    w.waits[0]!.fn()
    await settle()
    expect(w.order()).toEqual(['0', '1'])
    expect(w.waits).toHaveLength(2)
    w.waits[1]!.fn()
    await settle()
    expect(w.order()).toEqual(['0', '1'])
  } finally {
    entered()
    await sent
  }
  w.waits[w.waits.length - 1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
})

// #2862: the draft mark takes a prompt from each origin the person sends one through, typed,
// through Remote Control or a Slack ping, the one list the wake limit's reset takes (wakes.js):
// a prompt from Remote Control counts as one typed does.
test("the person's prompts from every origin count, through the wake limit's one list", async () => {
  const w = world()
  await draftStart(w.$)
  expect(PERSON.map(o => o.kind)).toEqual(['composer', 'bridge', 'slack-ping'])
  expect((w.matchers['prompt.submit'] as { origin: unknown }).origin).toBe(PERSON)
  await w.hooks['prompt.submit'](w.$, { text: 'go', origin: { kind: 'bridge' } }, async (x: { text: string }) => ({ text: x.text }))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

// #2862: two prompts sent at idle in a row, the second while the first still waits: each start
// takes its own off, and the 0 comes with the second. One that never starts a turn is let go by
// the end of the turn the first started.
test('two prompts sent at idle in a row: each start takes its own off, and one never started goes at that turn end', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send(undefined, 'a')
  await w.send(undefined, 'b')
  expect(w.waits.map(t => t.ms)).toEqual([10000, 10000])
  draftTurn(w.$, 'a', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'b', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
  const one = world()
  await draftStart(one.$)
  await one.send(undefined, 'a')
  await one.send(undefined, 'b')
  draftTurn(one.$, 'a', RAN)
  one.waits[1]!.fn()
  await settle()
  expect(one.order()).toEqual(['0', '1'])
  one.end()
  one.waits[2]!.fn()
  await settle()
  expect(one.order()).toEqual(['0', '1', '0', 'auto'])
})

test('a prompt sent at idle that a hook beneath rewrote is taken off by the text its turn proceeds with', async () => {
  const w = world()
  await draftStart(w.$)
  await w.hooks['prompt.submit'](w.$, { text: 'go', origin: { kind: 'composer' } }, async () => ({ text: 'go, with context' }))
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go, with context', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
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
  expect(w.logs).toEqual([])
})

test('a queued prompt: its turn starts before the wait ends, and the wait asks for no auto run', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  draftTurn(w.$, 'go', RAN)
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
  draftTurn(w.$, 'go', RAN)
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
  // the second prompt's own wait from its submit, and the first wait waiting once more
  expect(w.waits).toHaveLength(3)
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  // the first wait's second round finds the count gone and asks for no second run
  w.waits[2]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
})

test('a 0 write that fails twice at the let-go asks for no auto run, and says so once', async () => {
  const w = world(n => ([3, 4].includes(n) ? { ...OK, exitCode: 1 } : OK))
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', '0'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript'])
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
  expect(w.logs).toEqual([])
})

test('two counted prompts of the same text: each start takes one off', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  await w.send('t1')
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test('a prompt a hook beneath rewrote is counted by the text its turn proceeds with', async () => {
  const w = world()
  await draftStart(w.$)
  const e = { text: 'go', turnId: 't1', origin: { kind: 'composer' } }
  await w.hooks['prompt.submit'](w.$, e, async () => ({ text: 'go, with context' }))
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  draftTurn(w.$, 'go, with context', RAN)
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
  expect(w.logs).toEqual([])
  await w.send('t2')
  w.end()
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto', '1', '0', 'auto', 'auto'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript'])
  expect(w.logs[0]!.text).toContain('auto mode was not asked to move %3')
})

test('a box read that rejects at the let-go asks for no auto run, and says so in the debug log', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.state.fail = true
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.logs.map(s => s.to)).toEqual(['debug'])
  expect(w.logs[0]!.text).toContain('the prompt box could not be read')
})

test('a TMUX_PANE read that rejects at the let-go asks for no auto run, and says so', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.$.env.get = async () => {
    throw new Error('env refused')
  }
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript'])
  expect(w.logs[0]!.text).toContain('auto mode was not asked to move the pane')
})

test('while @cockpit_switch is not auto a failed auto request goes to the debug log alone', async () => {
  const w = world(n => {
    if ([4, 5, 8, 9].includes(n)) throw new Error('timed out')
    return OK
  })
  w.tm.sw = 'key'
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  w.waits[0]!.fn()
  await settle()
  expect(w.logs.map(s => s.to)).toEqual(['debug'])
  w.tm.sw = 'auto'
  await w.send('t2')
  w.end()
  w.waits[1]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto', '1', '0', 'auto', 'auto'])
  expect(w.logs.map(s => s.to)).toEqual(['debug', 'transcript'])
  expect(w.logs[1]!.text).toContain('auto mode was not asked to move %3')
})

test('a subagent compaction alone inside the wait leaves it one wait', async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  const sub = { trigger: 'auto', agentId: 'a1', messages: [] }
  await w.hooks['session.compact'](w.$, sub, async () => ({ messages: [] }))
  w.waits[0]!.fn()
  await settle()
  expect(w.waits).toHaveLength(1)
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

// #2806: a counted prompt's turn start takes it off the count at once, but its 0 waits for the
// start's line, which writes running: a 0 that landed first, with the pane still done, would let
// the Stop's auto run restart the turn the prompt just started.
test("a counted prompt's turn start writes its 0 only once the start's line ran", async () => {
  let ran = (_: boolean) => {}
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  draftTurn(w.$, 'go', new Promise<boolean>(r => (ran = r)))
  await w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text: '', cursor: 0 }))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  ran(true)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '0'])
})

test("a start whose line was never pushed, or that an unload overtook, keeps the 1", async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  draftTurn(w.$, 'go', Promise.resolve(false))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  let ran = (_: boolean) => {}
  const u = world()
  await draftStart(u.$)
  await u.send('t1')
  draftTurn(u.$, 'go', new Promise<boolean>(r => (ran = r)))
  await u.hooks['session.end'](u.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  ran(true)
  await settle()
  expect(u.marks()).toEqual(['0', '1', '-'])
})

test("a start whose line did not run puts the prompt back, and that turn's end lets it go", async () => {
  const w = world()
  await draftStart(w.$)
  await w.send('t1')
  draftTurn(w.$, 'go', Promise.resolve(false))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  w.end()
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  w.waits[0]!.fn()
  await settle()
  expect(w.order()).toEqual(['0', '1', '0', 'auto'])
})

test("a session start after an unload lets a start's line write its 0 again", async () => {
  const w = world()
  await draftStart(w.$)
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  await draftStart(w.$)
  await w.send('t1')
  draftTurn(w.$, 'go', RAN)
  await settle()
  expect(w.marks()).toEqual(['0', '-', '0', '1', '0'])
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
  draftTurn(w.$, 'go', RAN)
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

// An edit that leaves `text` in the box, and a change but a clear to `text`, as the person
// makes them
const typeIn = (w: ReturnType<typeof world>, text: string) =>
  w.hooks['prompt.edit'](w.$, { text: '' }, async () => ({ text, cursor: text.length }))
const changeTo = (w: ReturnType<typeof world>, text: string, kind: string) =>
  w.hooks['prompt.change'](w.$, { text, cursor: 0, origin: { kind } }, async (e: unknown) => e)

// Each wait the mod asked for so far, ended by hand, and every promise that can settle let settle
const fire = async (w: ReturnType<typeof world>) => {
  await settle()
  for (const t of w.waits.splice(0)) t.fn()
  await settle()
}

// #2673: the retry waits 10 s once the 0 landed, outside the write queue, and asks only while no
// edit came and the box still reads empty for the mod.
test('a box an edit or a change empties over a 1 asks for one retry 10 s after its 0 landed', async () => {
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const w = world(n => (n === 3 ? held.then(() => OK) : OK))
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  expect(w.order()).toEqual(['0', '1', '0'])
  expect(w.waits).toEqual([])
  release()
  await settle()
  expect(w.waits.map(t => t.ms)).toEqual([10000])
  expect(w.order()).toEqual(['0', '1', '0'])
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', 'retry'])
  await changeTo(w, 'up', 'history')
  await changeTo(w, '', 'undo')
  await settle()
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', 'retry', '1', '0', 'retry'])
  expect(w.logs).toEqual([])
})

test('an emptied box typed in again before the wait ends asks for no retry', async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  await typeIn(w, 'x')
  await settle()
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', '1'])
})

// the wait counts the edits from when its 0 was asked for, not from when that write ended
test("a key typed and deleted while the 0 is written ends that 0's wait", async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await settle()
  await typeIn(w, '')
  await typeIn(w, 'x')
  await typeIn(w, '')
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', '1', '0', 'retry'])
})

test('a box typed in and emptied again asks for one retry, from its last wait', async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  expect(w.waits.map(t => t.ms)).toEqual([10000, 10000])
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', '1', '0', 'retry'])
})

test("a 1 typed while a retry's run is held is written at once", async () => {
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const w = world(n => (n === 4 ? held.then(() => OK) : OK))
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  await fire(w)
  // the run is let go in a finally, so a red here leaves no held run for the rows after
  try {
    await typeIn(w, 'x')
    await settle()
    expect(w.order()).toEqual(['0', '1', '0', 'retry', '1'])
  } finally {
    release()
    await settle()
  }
  expect(w.order()).toEqual(['0', '1', '0', 'retry', '1'])
})

test('an unload during the wait asks for no retry', async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', '-'])
})

// a session start marks the box with no edit counted, so the mark the retry reads decides
test('a session start during the wait that finds text in the box asks for no retry', async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  w.state.box = 'x'
  await draftStart(w.$)
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', '1'])
})

test("a 0 that a turn start or a session start writes over a 1 asks for no retry", async () => {
  const w = world(undefined, '%3', 'half')
  await draftStart(w.$)
  w.state.box = ''
  await w.send('t1')
  draftTurn(w.$, 'go', RAN)
  await settle()
  w.state.box = 'x'
  await draftStart(w.$)
  w.state.box = ''
  await draftStart(w.$)
  await fire(w)
  expect(w.order()).toEqual(['1', '0', '1', '0'])
})

// #2673, #2862: a prompt sent at idle had no Stop's auto run to leave the pane, so its let-go asks
// for the retry, which runs only on a pane auto mode left as spent. A turn end's let-go asks for
// the Stop's own auto run, which found the 1 and left the pane.
test("a prompt at idle lets go with a retry, and a turn end's wait with the Stop's auto run", async () => {
  const idle = world()
  await draftStart(idle.$)
  await idle.send(undefined, '/cost')
  idle.waits[0]!.fn()
  await settle()
  expect(idle.order()).toEqual(['0', '1', '0', 'retry'])
  const ended = world()
  await draftStart(ended.$)
  await ended.send('t1')
  ended.end()
  ended.waits[0]!.fn()
  await settle()
  expect(ended.order()).toEqual(['0', '1', '0', 'auto'])
})

test("an edit's 0 over a 1 that failed, or a 0 that fails, asks for no retry", async () => {
  const refused = { ...OK, exitCode: 1, stderr: 'refused' }
  const one = world(n => ([2, 3].includes(n) ? refused : OK))
  await draftStart(one.$)
  await typeIn(one, 'h')
  await settle()
  await typeIn(one, '')
  await fire(one)
  expect(one.order()).toEqual(['0', '1', '1', '0'])
  const zero = world(n => ([3, 4].includes(n) ? refused : OK))
  await draftStart(zero.$)
  await typeIn(zero, 'h')
  await typeIn(zero, '')
  await fire(zero)
  expect(zero.order()).toEqual(['0', '1', '0', '0'])
})

test('a nested claude, and one outside tmux, ask for no retry', async () => {
  let release = () => {}
  const held = new Promise<void>(r => (release = r))
  const w = world(n => (n === 2 ? held.then(() => ({ ...OK, exitCode: 3 })) : OK))
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  release()
  await settle()
  await fire(w)
  expect(w.order()).toEqual(['0', '1'])
  const out = world(undefined, '')
  await draftStart(out.$)
  await typeIn(out, 'h')
  await typeIn(out, '')
  await fire(out)
  expect(out.runs).toEqual([])
})

test('a retry that fails is tried once more at once, and two failures are said once', async () => {
  const w = world(n => {
    if ([4, 5, 8, 9].includes(n)) throw new Error('timed out')
    return OK
  })
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await fire(w)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', 'retry', 'retry', '1', '0', 'retry', 'retry'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript', 'debug'])
  expect(w.logs[0]!.text).toContain('auto mode was not asked to try %3 again: the pane could not be read')
})

test('a TMUX_PANE read that rejects at the retry asks for nothing, and says so', async () => {
  const w = world()
  await draftStart(w.$)
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  w.$.env.get = async () => {
    throw new Error('env refused')
  }
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript'])
  expect(w.logs[0]!.text).toContain('auto mode was not asked to try the pane again')
})

// each request's failure is said on the transcript the first time, apart from the other's
test('a failed auto request leaves the first failed retry on the transcript', async () => {
  const w = world(n => {
    if ([4, 5, 8, 9].includes(n)) throw new Error('timed out')
    return OK
  })
  await draftStart(w.$)
  await w.send('t1')
  w.end()
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto'])
  await typeIn(w, 'h')
  await typeIn(w, '')
  await settle()
  await fire(w)
  expect(w.order()).toEqual(['0', '1', '0', 'auto', 'auto', '1', '0', 'retry', 'retry'])
  expect(w.logs.map(s => s.to)).toEqual(['transcript', 'transcript'])
  expect(w.logs[1]!.text).toContain('auto mode was not asked to try %3 again')
})
