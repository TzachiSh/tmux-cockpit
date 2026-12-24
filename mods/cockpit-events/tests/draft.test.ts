// The draft mark's contract (draft.js, #2673): what the mod has agent-state's account-mod draft
// write into its pane's @cockpit_draft as the person's prompt box fills and empties, for auto mode's switch,
// which restarts a pane only while the mark reads 0 for the claude the pane runs. Each test drives
// the module through a stand-in for the mods API: the pane's TMUX_PANE, the claude's CLAUDE_PID,
// the box at the start, and the verb's runs, which it keeps. No tmux and no verb run.
import { expect, test } from 'claude-code/testing'

import { draft, draftStart, mark } from '../hooks/draft.js'

const OK = { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false }
const VERB = ['/mod/../../scripts/agent-state', 'account-mod', '%3', 'draft']
// Lets every promise that can settle settle. The stand-in's $.clock.after holds each wait until
// the test calls wake(), so no row waits on real time.
const settle = async () => {
  for (let i = 0; i < 1000; i++) await Promise.resolve()
}

type Hook = (...args: unknown[]) => unknown
type Init = { env?: Record<string, string>; timeoutMs?: number }

// A pane %3 whose verb keeps each run's argv and init and answers with `answer` (OK when it gives
// none), a box that holds `box` at the start, in `state` so a test can change it, the hooks
// draft() registers, by event, with the matcher each was given, and each line the mod says with
// $.ui.log in `logs`, and each $.clock.after wait in `waits`, which wake() lets go. An empty `pane`
// is no tmux.
function world(answer: (n: number) => unknown = () => OK, pane = '%3', box = '') {
  const runs: { argv: readonly string[]; init: Init }[] = []
  const logs: { text: string; to: string }[] = []
  const waits: { ms: number; fn: () => void }[] = []
  // each wait held so far runs once, then every promise that can settle settles
  const wake = async () => {
    for (const t of waits.splice(0)) t.fn()
    await settle()
  }
  const env = { CLAUDE_PID: '42' }
  // `read`, when set, holds each box read until it settles
  const state: { box: string; read?: Promise<void> } = { box }
  const $ = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => (name === 'TMUX_PANE' ? pane : undefined) },
    ui: { log: (text: string, o: { to: string }) => void logs.push({ text, to: o.to }) },
    clock: {
      after: (ms: number, fn: () => void) => {
        waits.push({ ms, fn })
        return { cancel: () => {} }
      },
    },
    prompt: {
      read: async () => {
        const text = state.box
        await state.read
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
  // each run's value, each checked to be the verb for %3 with this claude's CLAUDE_PID, bounded
  const marks = () =>
    runs.map(({ argv, init }) => {
      expect(argv.slice(0, 4)).toEqual(VERB)
      expect(argv).toHaveLength(5)
      expect(init).toEqual({ env: { CLAUDE_PID: '42' }, timeoutMs: 1500 })
      return argv[4]
    })
  return { $, runs, hooks, matchers, marks, env, state, logs, waits, wake }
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

test('a box read that rejects writes no 0, leaves the 1, and says so in the debug log alone', async () => {
  const w = world()
  await draftStart(w.$)
  await mark(w.$, true)
  w.$.prompt.read = async () => {
    throw new Error('no box here')
  }
  await w.hooks['prompt.submit'](w.$, { text: 'go' }, async (e: { text: string }) => ({ text: e.text }))
  await settle()
  expect(w.marks()).toEqual(['0', '1'])
  expect(w.logs).toEqual([
    { text: 'cockpit: the draft mark was left as it was, as the prompt box could not be read: no box here', to: 'debug' },
  ])
})

// The lines a write that fails says, by the mark it could not write (draft.js).
const SAID_1 =
  'cockpit: the draft mark could not say you are typing, so auto mode may restart this Claude with your unsent text; it tries again every 3 s while the box holds text'
const SAID_0 = 'cockpit: the draft mark could not say the prompt box is empty, so auto mode leaves this Claude'
const SAID_UNSET = 'cockpit: the draft mark could not be removed as the plugin unloads, so auto mode still reads it'
const FAIL = { ...OK, exitCode: 1 }

test('a paste with no later edit whose 1 fails twice lands on a later try, 3 s on', async () => {
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1'])
  expect(w.waits.map(t => t.ms)).toEqual([3000])
  await w.wake()
  expect(w.marks()).toEqual(['0', '1', '1', '1'])
  expect(w.waits).toEqual([])
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1'])
})

test('a box emptied during the wait writes its 0 at once, and no late 1', async () => {
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  void mark(w.$, false)
  await settle()
  expect(w.marks()).toEqual(['0', '1', '1', '0'])
  await w.wake()
  expect(w.marks()).toEqual(['0', '1', '1', '0'])
})

test('an unload during the wait writes its unset at once, and leaves it last', async () => {
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  const end = w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  await settle()
  expect(w.marks()).toEqual(['0', '1', '1', '-'])
  await end
  await w.wake()
  expect(w.marks()).toEqual(['0', '1', '1', '-'])
})

test('a session start during the wait ends it', async () => {
  const w = world(n => (n === 2 || n === 3 ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  await draftStart(w.$)
  await w.wake()
  expect(w.marks()).toEqual(['0', '1', '1', '0'])
})

test('a 1 that fails twice with no edit after says so on the transcript, then in the debug log until a 1 lands', async () => {
  const fails = new Set([2, 3, 4, 5, 8, 9])
  const w = world(n => (fails.has(n) ? FAIL : OK))
  await draftStart(w.$)
  await mark(w.$, true)
  await w.wake()
  await w.wake()
  await mark(w.$, false)
  await mark(w.$, true)
  expect(w.marks()).toEqual(['0', '1', '1', '1', '1', '1', '0', '1', '1'])
  expect(w.logs).toEqual([
    { text: SAID_1, to: 'transcript' },
    { text: SAID_1, to: 'debug' },
    { text: SAID_1, to: 'transcript' },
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
    { text: SAID_1, to: 'transcript' },
    { text: SAID_1, to: 'transcript' },
  ])
})

test('a 0 and an unset that fail twice each say what they leave', async () => {
  const w = world(n => (n === 1 ? OK : FAIL))
  await draftStart(w.$)
  await mark(w.$, true)
  await mark(w.$, false)
  await w.hooks['session.end'](w.$, { reason: 'unload', sessionId: 's' }, async () => ({ sessionId: 's' }))
  expect(w.marks()).toEqual(['0', '1', '1', '0', '0', '-', '-'])
  expect(w.logs.map(l => l.text)).toEqual([SAID_1, SAID_0, SAID_UNSET])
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
  await settle()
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
  expect(w.waits).toEqual([])
})

test('a hookEnv that rejects runs no verb, and the wait tries the 1 again', async () => {
  const w = world()
  await draftStart(w.$)
  w.$.process.hookEnv = async () => {
    throw new Error('hookEnv refused')
  }
  await mark(w.$, true)
  w.$.process.hookEnv = async () => w.env
  await w.wake()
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
  const w = world(undefined, '')
  await draftStart(w.$)
  await mark(w.$, true)
  expect(w.runs).toEqual([])
})
