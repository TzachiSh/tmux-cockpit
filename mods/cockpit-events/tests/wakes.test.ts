// The wake limit's receiving half (hooks/wakes.js, #1583): which deliveries it counts, which it
// takes, and the count it keeps in $.store. Each hook a test registers stands for the engine
// beneath the mod: the session's id, its store, the delivery queue and the prompt.
import type { On, PromptOrigin, SessionReceiveInput } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'

const SID = '0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0'
const KEY = 'wakes/0f1e2d3c4b5a69788796a5b4c3d2e1f0'
const TAKEN = 'woken 3 times since its person last typed (limit 3)'
const NOT_A_COUNT = 'the wake count in the store is not a count'
const UNREAD = 'the wake count could not be read'
const CLAIM = { kind: 'peer', plugin: 'cockpit-events' } as const
const LINE = 'Message from a: hi. To read it, run the shell command `x`.'

// How the queue beneath answers one delivery: queued, taken by a plugin beneath, held for the
// person, which rejects in next as the engine's hold does, or pending until the test lets it go.
type Beneath = 'queue' | 'take' | 'hold' | 'pend'

// The world beneath the mod: one session, a store whose answers come a tick later (so two wakes
// at once interleave), the delivery queue and the prompt. `answers` says how the queue answers
// the next deliveries, and it queues once they run out. `sets` lists every write to the store:
// a wake queues behind a reset, so once a wake has answered, the writes before it are all in.
// `fail` makes the store's reads or writes throw, as a store that cannot be read or written.
function world($: Engine, on: On, start?: unknown) {
  const store = new Map<string, unknown>()
  if (start !== undefined) store.set(KEY, start)
  const sets: [string, unknown][] = []
  const queued: string[] = []
  const prompts: string[] = []
  const answers: Beneath[] = []
  const fail = { get: false, set: false }
  let release = () => {}
  let reach = () => {}
  const reached = new Promise<void>(done => (reach = done))
  on('session.id', () => ({ value: SID }))
  on('store.get', async (_, e) => {
    await Promise.resolve()
    if (fail.get) throw new Error('the store cannot be read')
    return { value: store.get(e.key) }
  })
  on('store.set', async (_, e) => {
    await Promise.resolve()
    if (fail.set) throw new Error('the store cannot be written')
    store.set(e.key, e.value)
    sets.push([e.key, e.value])
    return { value: undefined }
  })
  on('session.receive', (_, e) => {
    const how = answers.shift() ?? 'queue'
    if (how === 'hold') throw new Error('held for the person')
    if (how === 'take') return { consumed: 'taken beneath' }
    if (how === 'pend') {
      reach()
      return new Promise<{ text: string }>(done => {
        release = () => {
          queued.push(e.text)
          done({ text: e.text })
        }
      })
    }
    queued.push(e.text)
    return { text: e.text }
  })
  on('prompt.submit', (_, e) => {
    prompts.push(e.text)
    return { text: e.text }
  })
  const wake = (more: Partial<SessionReceiveInput> = {}) =>
    $.session.receive({ origin: CLAIM, text: LINE, ...more })
  const typed = (origin: PromptOrigin = { kind: 'composer' }) =>
    $.prompt.submit({ text: 'go on', wait: false, origin })
  const letGo = () => release()
  return { store, sets, queued, prompts, answers, fail, wake, typed, reached, release: letGo }
}

test('three wakes pass and the fourth is taken, with the limit in its words', async ($, on) => {
  const w = world($, on)
  for (let i = 0; i < 3; i++) expect(await w.wake()).toEqual({ text: LINE })
  expect(await w.wake()).toEqual({ consumed: TAKEN })
  expect(w.queued).toHaveLength(3)
  expect([...w.store]).toEqual([[KEY, 3]])
})

test('a typed prompt sets the count to 0, and the next wake passes', async ($, on) => {
  const w = world($, on, 3)
  await w.typed()
  expect(w.prompts).toEqual(['go on'])
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [KEY, 0],
    [KEY, 1],
  ])
})

test('a prompt from any other origin leaves the count', async ($, on) => {
  const w = world($, on, 3)
  const others: PromptOrigin[] = [
    { kind: 'bridge' },
    { kind: 'sdk' },
    { kind: 'task-notification' },
    { kind: 'scheduled-trigger' },
    { kind: 'peer' },
    { kind: 'peer-send-message' },
  ]
  for (const origin of others) await w.typed(origin)
  expect(w.prompts).toHaveLength(others.length)
  expect(w.store.get(KEY)).toBe(3)
  expect(await w.wake()).toEqual({ consumed: TAKEN })
})

test('a typed prompt writes no count where there is none', async ($, on) => {
  const w = world($, on)
  await w.typed()
  expect(w.prompts).toEqual(['go on'])
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([[KEY, 1]])
})

// A wake whose delivery beneath never answers holds the queue. A prompt that waited for it would
// never enter: the test's 2000 ms bound fails it instead of hanging. Once the prompt is in, the
// mock clock's settle lets what is under way run as far as it can: the reset must still wait
// behind the wake, so nothing is written until the delivery is let go (#1680). The reset then
// runs behind the wake, and the next wake counts from its 0.
test('a typed prompt enters while a wake waits, and its reset waits behind it', { timeoutMs: 2000 },
  async ($, on) => {
    const w = world($, on, 1)
    const clock = mock.clock(on)
    w.answers.push('pend')
    const stuck = w.wake()
    try {
      await w.reached
      expect(await w.typed()).toMatchObject({ text: 'go on' })
      expect(w.prompts).toEqual(['go on'])
      await clock.settle()
      expect(w.sets).toEqual([])
    } finally {
      w.release()
    }
    expect(await stuck).toEqual({ text: LINE })
    expect(await w.wake()).toEqual({ text: LINE })
    expect(w.sets).toEqual([
      [KEY, 2],
      [KEY, 0],
      [KEY, 1],
    ])
  })

// More deliveries than LIMIT of each kind: none is taken, and no count is written.
test('a delivery without the claim is neither counted nor taken', async ($, on) => {
  const w = world($, on)
  const origins: SessionReceiveInput['origin'][] = [
    { kind: 'peer' },
    { kind: 'peer', plugin: 'other' },
    { kind: 'coordinator', plugin: 'cockpit-events' },
    { kind: 'peer-send-message' },
  ]
  for (const origin of origins) {
    for (let i = 0; i < 4; i++) expect(await w.wake({ origin })).toEqual({ text: LINE })
  }
  expect(w.queued).toHaveLength(16)
  expect(w.store.size).toBe(0)
})

test('mailbox and agent deliveries are neither counted nor taken', async ($, on) => {
  const w = world($, on)
  const mailbox = { ...CLAIM, teammate: 'team-lead', isVerified: true }
  for (let i = 0; i < 4; i++) {
    expect(await w.wake({ origin: mailbox })).toEqual({ text: LINE })
    expect(await w.wake({ agentId: 'a1' })).toEqual({ text: LINE })
  }
  expect(w.queued).toHaveLength(8)
  expect(w.store.size).toBe(0)
})

// Whatever the kit does with the hook whose next rejected, the count must not rise for it.
test('a wake taken beneath, or held for the person, is not counted', async ($, on) => {
  const w = world($, on, 2)
  w.answers.push('take')
  expect(await w.wake()).toEqual({ consumed: 'taken beneath' })
  expect(w.store.get(KEY)).toBe(2)
  w.answers.push('hold')
  await w.wake().catch(() => undefined)
  expect(w.store.get(KEY)).toBe(2)
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.store.get(KEY)).toBe(3)
})

test('two wakes at once at a count of 2: one passes and one is taken', async ($, on) => {
  const w = world($, on, 2)
  const both = await Promise.all([w.wake(), w.wake()])
  const seen = both.map(r => JSON.stringify(r)).sort()
  expect(seen).toEqual([JSON.stringify({ consumed: TAKEN }), JSON.stringify({ text: LINE })].sort())
  expect(w.queued).toHaveLength(1)
  expect(w.store.get(KEY)).toBe(3)
})

// The .catch is the guard's path that fails closed (#1680): a count it cannot read takes the wake.
test('a count that cannot be read takes the wake', async ($, on) => {
  const w = world($, on, 1)
  w.fail.get = true
  expect(await w.wake()).toEqual({ consumed: UNREAD })
  expect(w.queued).toHaveLength(0)
  expect(w.sets).toEqual([])
})

// Once next queued the wake, the .catch hands back what next settled to: the wake stays queued
// once, and the count is not raised.
test('a count that cannot be written leaves the queued wake as it was', async ($, on) => {
  const w = world($, on, 1)
  w.fail.set = true
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.queued).toHaveLength(1)
  expect(w.store.get(KEY)).toBe(1)
})

// A wake that waits in the queue past its hook's budget is answered by the .catch. The budget is
// ten seconds of real time in the kit too, which the mock clock cannot move (types, Mock.clock),
// so this test waits that long. When the late wake's turn comes it must not call next on the
// dispatch the engine already settled (#1680): the queue beneath never sees it, and it is not
// counted.
test('a wake that waited past its budget never reaches the queue beneath', { timeoutMs: 25000 },
  async ($, on) => {
    const w = world($, on, 0)
    w.answers.push('pend')
    const stuck = w.wake()
    await w.reached
    expect(await w.wake()).toEqual({ consumed: UNREAD })
    w.release()
    expect(await stuck).toEqual({ text: LINE })
    expect(await w.wake()).toEqual({ text: LINE })
    expect(w.queued).toHaveLength(2)
    expect(w.sets).toEqual([
      [KEY, 1],
      [KEY, 2],
    ])
  })

test('a stored value that is no count takes the wake', async ($, on) => {
  const w = world($, on)
  for (const bad of ['x', '2', -1, 1.5, true, {}]) {
    w.store.set(KEY, bad)
    expect(await w.wake()).toEqual({ consumed: NOT_A_COUNT })
  }
  expect(w.queued).toHaveLength(0)
})
