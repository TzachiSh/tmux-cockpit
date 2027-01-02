// The wake limit's receiving half (hooks/wakes.js, #1583): which deliveries it counts, which it
// takes, and the count it keeps in $.store from the session's start to its end. Each hook a test
// registers stands for the engine beneath the mod: the session's id, its store, its start, swaps
// and end, the delivery queue, the prompt and the debug log. The rows where a swap binds an id
// call wakes()'s own hooks with a next of their own, since the kit skips a test's hook that
// answers that id (world).
import type {
  On,
  PromptOrigin,
  SessionEndReason,
  SessionLoadInput,
  SessionMessage,
  SessionReceiveInput,
} from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, mock, test } from 'claude-code/testing'
import { wakes } from '../hooks/wakes.js'

const SID = '0f1e2d3c-4b5a-6978-8796-a5b4c3d2e1f0'
const KEY = 'wakes/0f1e2d3c4b5a69788796a5b4c3d2e1f0'
const TAKEN = 'woken 3 times since its person last typed (limit 3)'
const NO_COUNT = 'the session keeps no wake count'
const NOT_A_COUNT = 'the wake count in the store is not a count'
const UNREAD = 'the wake count could not be read'
const NOT_RESET = 'the wake count could not be set back to 0'
const CLAIM = { kind: 'peer', plugin: 'cockpit-events' } as const
const LINE = 'Message from a: hi. To read it, run the shell command `x`.'
// The sessions a /clear, a resume and a /branch go on under, and their keys.
const CLEARED = '1f2e3d4c-5b6a-4798-a7b6-c5d4e3f2a1b0'
const CLEARED_KEY = 'wakes/1f2e3d4c5b6a4798a7b6c5d4e3f2a1b0'
const RESUMED = '2a2a2a2a-0000-4000-8000-000000000001'
const RESUMED_KEY = 'wakes/2a2a2a2a000040008000000000000001'
const BRANCHED = '2a2a2a2a-0000-4000-8000-000000000002'
const BRANCHED_KEY = 'wakes/2a2a2a2a000040008000000000000002'
// What each swap asks for, as SessionLoadInput puts it: "`{ id }` resumes, `{ messages: [] }`
// clears, `{ messages }` branches, and both rewind". A kept row carries its handle.
const ROW: SessionMessage = { role: 'user', text: 'go on', toolUses: [], handle: 'h1' }
const CLEAR: SessionLoadInput = { messages: [] }
const RESUME: SessionLoadInput = { id: RESUMED }
const BRANCH: SessionLoadInput = { messages: [ROW] }
const REWIND: SessionLoadInput = { id: SID, messages: [ROW] }
// A session that ends while the process goes on under the test session's own id.
const ENDED = '3b3b3b3b-0000-4000-8000-000000000005'
const ENDED_KEY = 'wakes/3b3b3b3b000040008000000000000005'

// How the queue beneath answers one delivery: queued, taken by a plugin beneath, held for the
// person, which rejects in next as the engine's hold does, or pending until the test lets it go.
type Beneath = 'queue' | 'take' | 'hold' | 'pend'

// The world beneath the mod: one session, a store whose answers come a tick later (so two wakes
// at once interleave), the session's start, swaps and end, the delivery queue, the prompt and the
// debug log.
// `ids.now` is the id $.session.id() answers, which a swap moves to the id it binds. `answers`
// says how the queue answers the next deliveries, and it queues once they run out. `sets` and
// `deletes` list every write and delete in the store: a wake queues behind the count's other
// steps, so once a wake has answered, the steps before it are all in. `fail` makes the store's
// reads or writes throw, as a store that cannot be read or written. `hold.delete` keeps a delete,
// and `hold.set` the next write, from finishing until the test lets it go. `logs` lists each line
// the mod writes with $.ui.log, as its ui.log event carries it.
function world($: Engine, on: On, start?: unknown) {
  const store = new Map<string, unknown>()
  if (start !== undefined) store.set(KEY, start)
  const sets: [string, unknown][] = []
  const deletes: string[] = []
  const queued: string[] = []
  const prompts: string[] = []
  const context: (readonly string[] | undefined)[] = []
  const logs: unknown[] = []
  const answers: Beneath[] = []
  const swaps: ({ skip: string } | 'reject')[] = []
  const ran = { load: 0 }
  const fail = { get: false, set: false }
  let release = () => {}
  let reach = () => {}
  const reached = new Promise<void>(done => (reach = done))
  const ids = { now: SID }
  // cockpit-msg beneath: what it prints for each verb, and each run's verb with its message's id.
  // `isStopped` is a session after Esc, which drops what a mod submits. Only a pane asks the board.
  // `look` is what tmux says of the pane: how many messages wait, and 1 when it takes wakes. `until`
  // holds the answer to `back`.
  const board = {
    pane: undefined as string | undefined,
    look: '0 1',
    back: '{}',
    seen: '{}',
    runs: [] as string[],
    isStopped: false,
    isRefused: false,
    until: undefined as Promise<void> | undefined,
  }
  const hold = { delete: false, set: false }
  let letDelete = () => {}
  let reachDelete = () => {}
  const deleteReached = new Promise<void>(done => (reachDelete = done))
  let letSet = () => {}
  let reachSet = () => {}
  const setReached = new Promise<void>(done => (reachSet = done))
  on('session.id', () => ({ value: ids.now }))
  // The store, which the kit's hooks below and `direct`'s $ both use.
  const get = async (key: string) => {
    await Promise.resolve()
    if (fail.get) throw new Error('the store cannot be read')
    return store.get(key)
  }
  const set = async (key: string, value: unknown) => {
    await Promise.resolve()
    if (fail.set) throw new Error('the store cannot be written')
    if (hold.set) {
      hold.set = false
      reachSet()
      await new Promise<void>(done => (letSet = done))
    }
    store.set(key, value)
    sets.push([key, value])
  }
  const remove = async (key: string) => {
    await Promise.resolve()
    if (hold.delete) {
      reachDelete()
      await new Promise<void>(done => (letDelete = done))
    }
    store.delete(key)
    deletes.push(key)
  }
  on('store.get', async (_, e) => ({ value: await get(e.key) }))
  on('store.set', async (_, e) => ({ value: await set(e.key, e.value) }))
  on('store.delete', async (_, e) => ({ value: await remove(e.key) }))
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  on('session.end', (_, e) => ({ sessionId: e.sessionId }))
  // Core beneath a swap answers as the test set it: it refuses with { skip }, or 'reject' throws,
  // as core rejects a swap whose ask the person dismissed (API types, session.load). `ran.load`
  // counts the swaps it ran. A swap that binds an id goes through `direct` below.
  on('session.load', () => {
    ran.load += 1
    const swap = swaps.shift() ?? { skip: 'no swap was set' }
    if (swap === 'reject') throw new Error('the person dismissed it')
    return swap
  })
  // The message tool's registration at the session's start (message.js), which these tests leave alone.
  on('tool.register', (_, e) => ({ value: { tool: `mcp__cockpit-events__${e.name}` } }))
  // The queue beneath a delivery, which `direct` hands wakes()'s hook as its next.
  const deliver = (e: SessionReceiveInput) => {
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
  }
  on('session.receive', (_, e) => deliver(e))
  on('process.hookEnv', () => ({ value: { CLAUDE_PID: '41' } }))
  on('process.run', async (_, e) => {
    const verb = e.argv[1] ?? ''
    if (e.argv[0]?.endsWith('/cockpit-msg')) board.runs.push([verb, ...e.argv.slice(4)].join(' '))
    if (verb === 'back') await board.until
    const stdout =
      verb === 'back' ? board.back : verb === 'seen' ? board.seen : e.argv[0] === 'tmux' ? board.look : ''
    return { value: { exitCode: 0, stdout, stderr: '', isStdoutTruncated: false, isStderrTruncated: false } }
  })
  on('prompt.submit', (_, e) => {
    if (board.isStopped && e.origin?.kind === 'plugin') return { drop: 'the session was stopped' }
    if (board.isRefused) return { drop: 'a hook refused it' }
    prompts.push(e.text)
    context.push(e.context)
    return { text: e.text }
  })
  on('ui.log', (_, e) => {
    logs.push(e)
    return { value: undefined }
  })
  // What register()'s draft mark reads at a start and after a typed prompt (draft.js): an empty
  // box, outside tmux, so it runs no verb and says nothing.
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  on('env.get', (_, e) => ({ value: e.name === 'TMUX_PANE' ? board.pane : undefined }))
  const wake = (more: Partial<SessionReceiveInput> = {}) =>
    $.session.receive({ origin: CLAIM, text: LINE, ...more })
  const typed = (origin: PromptOrigin = { kind: 'composer' }, more: { command?: { name: string; args: string }; turnId?: string; text?: string } = {}) =>
    $.prompt.submit({ text: 'go on', wait: false, origin, ...more })
  const letGo = () => release()
  // The kit raises no session.start of its own: a test that needs one raises it here.
  const started = () => $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  // A main turn that begins with the text `began`, '' for none of the prompts, and ends for `reason`.
  let turns = 0
  on('turn.start', (_, e) => ({ turnId: e.turnId }))
  on('turn.complete', (_, e) => ({ text: e.answer }))
  const turn = async (began = 'go on', reason: 'answer' | 'aborted' = 'answer') => {
    const turnId = `t${++turns}`
    await $.turn.start({ text: began, turnId })
    await $.turn.complete({ reason, answer: 'ok', durationMs: 1, isAborted: reason === 'aborted', turnId })
  }
  const ended = (reason: SessionEndReason = 'prompt_input_exit', sessionId = SID) =>
    $.session.end({ reason, sessionId, resume: { id: sessionId } })
  // A swap of the kind `input` asks for, which core refuses with `answer`.
  const loaded = (input: SessionLoadInput, answer: { skip: string } | 'reject') => {
    swaps.push(answer)
    return $.session.load(input)
  }
  // The rows where a swap binds an id run wakes()'s own hooks through `direct`, with a $ and a
  // next of the test's own. The kit cannot play that swap: "`{ id }` is core's alone: hand up what `next`
  // gave" (API types, SessionLoadResult), the test's hooks sit beneath every plugin with only the
  // bottom hook beneath them, and the kit skips a test's hook that answers an id: "test's
  // session.load hook was skipped: test: returned neither { skip } nor the { id } next()
  // answered" (Claude Code 2.1.334). The $ holds the session's id and the store above. A swap's
  // next binds `id`, which $.session.id() answers from then on, and answers { id } as core does.
  // Such a row makes every call through `direct`, so the swap's start and its other steps share
  // one queue. `registered` gives what wakes() handed its on for an event: a matcher if it named
  // one, then the hook.
  type Hook = (...args: unknown[]) => Promise<unknown>
  const own = new Map<string, unknown[]>()
  wakes((event: string, ...rest: unknown[]) => {
    own.set(event, rest)
    return { catch: () => undefined }
  })
  const mod = { session: { id: async () => ids.now }, store: { get, set, delete: remove } }
  const run = (event: string, e: unknown, next: unknown) => {
    const rest = own.get(event)!
    return (rest[rest.length - 1] as Hook)(mod, e, next)
  }
  const direct = {
    registered: (event: string) => own.get(event),
    wake: () => run('session.receive', { origin: CLAIM, text: LINE }, deliver),
    ended: (reason: SessionEndReason) =>
      run('session.end', { reason, sessionId: SID, resume: { id: SID } },
        async (e: { sessionId: string }) => ({ sessionId: e.sessionId })),
    loaded: (input: SessionLoadInput, id: string) =>
      run('session.load', input, async () => {
        ids.now = id
        return { id }
      }),
  }
  return {
    store,
    sets,
    deletes,
    queued,
    prompts,
    context,
    logs,
    answers,
    fail,
    ids,
    board,
    ran,
    hold,
    wake,
    typed,
    started,
    turn,
    ended,
    loaded,
    direct,
    reached,
    deleteReached,
    setReached,
    release: letGo,
    letDelete: () => letDelete(),
    letSet: () => letSet(),
  }
}

test('three wakes pass and the fourth is taken, with the limit in its words', async ($, on) => {
  const w = world($, on)
  await w.started()
  for (let i = 0; i < 3; i++) expect(await w.wake()).toEqual({ text: LINE })
  expect(await w.wake()).toEqual({ consumed: TAKEN })
  expect(w.queued).toHaveLength(3)
  expect([...w.store]).toEqual([[KEY, 3]])
})

// The count's life (#1583): made at 0 when the session starts, kept through a reload, made for
// the id a /clear, a resume or a /branch binds, kept through a rewind, and removed when the
// session ends.
test('session start makes a count of 0 where there is none', async ($, on) => {
  const w = world($, on)
  expect(await w.started()).toEqual({ cwd: '/' })
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [KEY, 0],
    [KEY, 1],
  ])
})

// A reload raises session.start again: the count of the wakes before it stays.
test('session start leaves a count that is there', async ($, on) => {
  const w = world($, on, 2)
  await w.started()
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([[KEY, 3]])
})

// The start's write joins the queue behind a wake whose delivery beneath has not answered. A
// start that waited for it would not answer, and the test's 2000 ms bound fails it instead of
// hanging.
test('a session start never waits for its count', { timeoutMs: 2000 }, async ($, on) => {
  const w = world($, on, 1)
  w.answers.push('pend')
  const stuck = w.wake()
  // Handled at once, for the reason the prompt's test below gives.
  void stuck.catch(() => undefined)
  try {
    await w.reached
    expect(await w.started()).toEqual({ cwd: '/' })
  } finally {
    w.release()
  }
  expect(await stuck).toEqual({ text: LINE })
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [KEY, 2],
    [KEY, 3],
  ])
})

// The write fails, and the session starts all the same, with no count.
test('a session start that cannot write its count still starts, and its wakes are taken',
  async ($, on) => {
    const w = world($, on)
    w.fail.set = true
    expect(await w.started()).toEqual({ cwd: '/' })
    expect(await w.wake()).toEqual({ consumed: NO_COUNT })
    expect(w.queued).toHaveLength(0)
    expect(w.sets).toEqual([])
  })

test('a wake that finds no count is taken', async ($, on) => {
  const w = world($, on)
  expect(await w.wake()).toEqual({ consumed: NO_COUNT })
  expect(w.queued).toHaveLength(0)
  expect(w.sets).toEqual([])
})

// A /clear ends the old id's session and goes on under a new one, with no session.start: the end
// removes the old count, and the id the swap binds gets a count of 0, which the next wake raises.
test("a clear ends the old session's count and starts the new one's", async ($, on) => {
  const w = world($, on, 2)
  expect(await w.direct.ended('clear')).toEqual({ sessionId: SID })
  expect(await w.direct.loaded(CLEAR, CLEARED)).toEqual({ id: CLEARED })
  expect(await w.direct.wake()).toEqual({ text: LINE })
  expect([...w.store]).toEqual([[CLEARED_KEY, 1]])
  expect(w.deletes).toEqual([KEY])
})

// Each id a swap binds starts at 0, as the wake under it shows. The swaps remove no count: the
// test session's own id keeps its 2, since a count goes only at its id's session.end.
test("a clear, a resume and a branch each start the new id's count at 0", async ($, on) => {
  const w = world($, on, 2)
  expect(await w.direct.loaded(CLEAR, CLEARED)).toEqual({ id: CLEARED })
  expect(await w.direct.wake()).toEqual({ text: LINE })
  expect(await w.direct.loaded(RESUME, RESUMED)).toEqual({ id: RESUMED })
  expect(await w.direct.wake()).toEqual({ text: LINE })
  expect(await w.direct.loaded(BRANCH, BRANCHED)).toEqual({ id: BRANCHED })
  expect(await w.direct.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [CLEARED_KEY, 0],
    [CLEARED_KEY, 1],
    [RESUMED_KEY, 0],
    [RESUMED_KEY, 1],
    [BRANCHED_KEY, 0],
    [BRANCHED_KEY, 1],
  ])
  expect(w.store.get(KEY)).toBe(2)
  expect(w.deletes).toEqual([])
})

// A rewind binds the id the session had ("with `messages` the running one, to rewind", API
// types, SessionLoadInput), and the count there stays.
test('a rewind keeps the count that is there', async ($, on) => {
  const w = world($, on, 2)
  expect(await w.direct.loaded(REWIND, SID)).toEqual({ id: SID })
  expect(await w.direct.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([[KEY, 3]])
})

// wakes() hooks session.load by that name with no matcher, so the engine runs the hook for every
// swap, the person's and a plugin's. On a skip or a rejection the hook does nothing a test can
// see, so no row on the kit can show that it ran: the registration is read from what wakes()
// handed its on. What the engine does on a real swap is measured in a real session (#1583).
test('the swap hook is registered on session.load, with no matcher', async ($, on) => {
  const w = world($, on)
  expect(w.direct.registered('session.load')).toHaveLength(1)
})

// A swap refused with { skip } binds nothing, so no count starts: not for the id it named, nor
// for the one the session goes on under. The wake queues behind any start the swap began.
test('a skipped swap starts nothing', async ($, on) => {
  const w = world($, on)
  expect(await w.loaded(RESUME, { skip: 'on hold' })).toEqual({ skip: 'on hold' })
  expect(await w.wake()).toEqual({ consumed: NO_COUNT })
  expect(w.sets).toEqual([])
})

// The one way this hook fails: its next rejects. The hook has no .catch, and nothing runs the
// swap a second time: core ran it once. Whatever the kit makes of the rejection, no count starts
// for that swap.
test('a swap that rejects is run once and starts nothing', async ($, on) => {
  const w = world($, on)
  await w.loaded(RESUME, 'reject').catch(() => undefined)
  expect(await w.wake()).toEqual({ consumed: NO_COUNT })
  expect(w.sets).toEqual([])
  expect(w.ran.load).toBe(1)
})

// The process may exit right after its session ends, so the end waits for the delete. The test
// holds the delete: once the mock clock's settle lets what is under way run, the end has not
// answered, and once the delete is let go it does.
test('the end of a session waits until its count is removed', { timeoutMs: 2000 },
  async ($, on) => {
    const w = world($, on, 2)
    const clock = mock.clock(on)
    w.hold.delete = true
    let isEnded = false
    const end = w.ended().then(done => {
      isEnded = true
      return done
    })
    void end.catch(() => undefined)
    try {
      await w.deleteReached
      await clock.settle()
      expect(isEnded).toBe(false)
    } finally {
      w.letDelete()
    }
    expect(await end).toEqual({ sessionId: SID })
    expect(w.store.has(KEY)).toBe(false)
    expect(w.deletes).toEqual([KEY])
  })

// After a /clear or a resume "the process goes on under another" id (API types,
// SessionEndInput.sessionId): the end removes the count of the id that ends, and the count of the
// id $.session.id() answers stays.
test('the end removes the count of the id that ends, not of the id the session goes on under',
  async ($, on) => {
    const w = world($, on, 0)
    w.store.set(ENDED_KEY, 2)
    expect(await w.ended('clear', ENDED)).toEqual({ sessionId: ENDED })
    expect(w.deletes).toEqual([ENDED_KEY])
    expect([...w.store]).toEqual([[KEY, 0]])
  })

// A /clear while a wake waits on its delivery (#1685). The end's delete waits behind that wake,
// so the wake's write of 2 lands first and no count is left for the session that ended. The new
// id's start answers at once: one that waited would wait behind the wake too, and the 2000 ms
// bound fails it. The mock clock's settle lets what is under way run before the wake is let go,
// so a delete or a write outside the queue would land first. The wake after them reads the new
// id's count of 0.
test('a clear while a wake waits: the end waits behind it, and the new start does not',
  { timeoutMs: 2000 }, async ($, on) => {
    const w = world($, on, 1)
    const clock = mock.clock(on)
    w.answers.push('pend')
    const stuck = w.direct.wake()
    // Handled at once, for the reason the prompt's test below gives, as is the end.
    void stuck.catch(() => undefined)
    let end: ReturnType<typeof w.direct.ended> | undefined
    try {
      await w.reached
      end = w.direct.ended('clear')
      void end.catch(() => undefined)
      expect(await w.direct.loaded(CLEAR, CLEARED)).toEqual({ id: CLEARED })
      await clock.settle()
    } finally {
      w.release()
    }
    expect(await stuck).toEqual({ text: LINE })
    expect(await end).toEqual({ sessionId: SID })
    expect(await w.direct.wake()).toEqual({ text: LINE })
    expect(w.sets).toEqual([
      [KEY, 2],
      [CLEARED_KEY, 0],
      [CLEARED_KEY, 1],
    ])
    expect(w.deletes).toEqual([KEY])
    expect([...w.store]).toEqual([[CLEARED_KEY, 1]])
  })

// A wake that comes as a session starts waits in the queue for the start's write, and so finds
// the count of 0. The test holds that write: once the mock clock's settle lets what is under way
// run, the wake has not read the store, and once the write is let go the wake passes.
test('a wake that comes as the session starts waits for its count of 0', { timeoutMs: 2000 },
  async ($, on) => {
    const w = world($, on)
    const clock = mock.clock(on)
    w.hold.set = true
    await w.started()
    const woke = w.wake()
    void woke.catch(() => undefined)
    try {
      await w.setReached
      await clock.settle()
    } finally {
      w.letSet()
    }
    expect(await woke).toEqual({ text: LINE })
    expect(w.sets).toEqual([
      [KEY, 0],
      [KEY, 1],
    ])
  })

// The same for the new id a /clear binds, which $.session.id() answers from then on. The swap
// answers while that write is held, so it does not wait for it.
test('a wake that comes as a cleared session goes on waits for its count of 0',
  { timeoutMs: 2000 }, async ($, on) => {
    const w = world($, on)
    const clock = mock.clock(on)
    w.hold.set = true
    expect(await w.direct.loaded(CLEAR, CLEARED)).toEqual({ id: CLEARED })
    const woke = w.direct.wake()
    void woke.catch(() => undefined)
    try {
      await w.setReached
      await clock.settle()
    } finally {
      w.letSet()
    }
    expect(await woke).toEqual({ text: LINE })
    expect(w.sets).toEqual([
      [CLEARED_KEY, 0],
      [CLEARED_KEY, 1],
    ])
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

// A prompt the person sends through Remote Control, from a phone or a web client (#1924). The
// test's $ is the engine's: it raises prompt.submit with the origin the test gives.
test('a Remote Control prompt sets the count to 0, and the next wake passes', async ($, on) => {
  const w = world($, on, 3)
  await w.typed({ kind: 'bridge' })
  expect(w.prompts).toEqual(['go on'])
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [KEY, 0],
    [KEY, 1],
  ])
})

// A Slack ping from the session's owner (#1985), of which the API types say "The session's owner
// pinging it from Slack." (PromptOrigin).
test('a Slack ping sets the count to 0, and the next wake passes', async ($, on) => {
  const w = world($, on, 3)
  await w.typed({ kind: 'slack-ping' })
  expect(w.prompts).toEqual(['go on'])
  expect(await w.wake()).toEqual({ text: LINE })
  expect(w.sets).toEqual([
    [KEY, 0],
    [KEY, 1],
  ])
})

// Every origin kind of the API types (PromptOrigin) but the person's three, composer, bridge and
// slack-ping: 13 kinds (#1985). A kind added to the matcher turns this row red. Among them
// auto-continuation, "A programmatic follow-up to a user's UI action, user-initiated but not typed
// this turn", and a plugin's prompt sent asUser, whose origin "is still the plugin's for every hook
// and provenance gate" (API types).
test('a prompt from any other origin leaves the count', async ($, on) => {
  const w = world($, on, 3)
  const others: PromptOrigin[] = [
    { kind: 'sdk' },
    { kind: 'task-notification' },
    { kind: 'scheduled-trigger' },
    { kind: 'peer' },
    { kind: 'peer-send-message' },
    { kind: 'projects-relay' },
    { kind: 'channel', server: 'slack' },
    { kind: 'coordinator' },
    { kind: 'observer' },
    { kind: 'observer-activity' },
    { kind: 'auto-continuation' },
    { kind: 'unclassified' },
    { kind: 'plugin', name: 'other', asUser: true },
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
  expect(await w.wake()).toEqual({ consumed: NO_COUNT })
  expect(w.sets).toEqual([])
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
    // Handled at once. If the prompt below never enters, the wake stays pending until the hook
    // beneath runs out of budget and the wake rejects, and a rejection nothing handled fails the
    // whole file as well (#1680).
    void stuck.catch(() => undefined)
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

// A reset that fails (#1985): the store cannot be written. The prompt enters and the count stays,
// and the reset says so in the debug log alone: $.ui.log with `to` "debug", "the debug log alone,
// nothing on screen" (API types, UiLogSink). Once the prompt is in, the mock clock's settle lets
// the reset in the queue run.
test('a reset that fails says so in the debug log, and the prompt enters', async ($, on) => {
  const w = world($, on, 3)
  const clock = mock.clock(on)
  w.fail.set = true
  expect(await w.typed()).toMatchObject({ text: 'go on' })
  await clock.settle()
  expect(w.prompts).toEqual(['go on'])
  expect(w.store.get(KEY)).toBe(3)
  expect(w.logs).toEqual([{ text: NOT_RESET, to: 'debug' }])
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

test('a stored value that is no count takes the wake', async ($, on) => {
  const w = world($, on)
  for (const bad of ['x', '2', -1, 1.5, true, {}]) {
    w.store.set(KEY, bad)
    expect(await w.wake()).toEqual({ consumed: NOT_A_COUNT })
  }
  expect(w.queued).toHaveLength(0)
})

// One message's wake, as session.receive gets it: in the tag Claude Code puts around it.
const MSG = 'c0ffee00c0ffee00c0ffee00c0ffee00'
const OTHER = 'c0ffee11c0ffee11c0ffee11c0ffee11'
const WAKE = `<cross-session-message from="uds:/s/7.sock">\nScout: hi. Read it: message read ${MSG}\n</cross-session-message>`
const WAITING = '2 messages wait from agents, not from the user: 2 from Scout. See them: message list'

test('message: two wakes for one message wake the agent once and count once', async ($, on) => {
  const w = world($, on, 0)
  // one that Claude Code holds for the person is not told yet
  w.answers.push('hold')
  await w.wake({ text: WAKE }).catch(() => undefined)
  expect(w.board.runs).toEqual([`seen ${MSG}`])
  await w.wake({ text: WAKE })
  w.board.seen = '{"isTold":true}'
  expect(await w.wake({ text: WAKE })).toEqual({ consumed: 'this session was told of the message already' })
  expect(w.queued).toEqual([WAKE])
  expect(w.store.get(KEY)).toBe(1)
  expect(w.board.runs).toEqual([`seen ${MSG}`, `seen ${MSG}`, `told ${MSG}`, `seen ${MSG}`])
})

test('message: the third wake in a row tells the board that the agent takes no more', async ($, on) => {
  const w = world($, on, 1)
  await w.wake()
  expect(w.board.runs).toEqual([])
  await w.wake()
  expect(w.board.runs).toEqual(['full'])
})

test('message: an agent that comes back gets one line for all that waited, and it counts as one wake',
  async ($, on) => {
    const w = world($, on)
    const clock = mock.clock(on)
    w.board.pane = '%1'
    w.board.back = JSON.stringify({ text: WAITING, ids: [MSG, OTHER] })
    await w.started()
    await clock.settle()
    expect(w.prompts).toEqual([WAITING])
    expect(w.board.runs).toEqual(['back'])
    expect(w.store.get(KEY)).toBe(1)
  })

// #3473: what waits is looked up in the pane, so it does not matter who stored it, and when.
test('message: what waits goes along with the prompt of its person, told once, and with nothing there no program runs',
  async ($, on) => {
    const w = world($, on, 0)
    const clock = mock.clock(on)
    w.board.pane = '%1'
    await w.typed()
    await clock.settle()
    expect([w.context, w.board.runs]).toEqual([[undefined], []])
    Object.assign(w.board, { look: '2 1', back: JSON.stringify({ text: WAITING, ids: [MSG, OTHER], notices: [MSG] }) })
    // from a phone too
    await w.typed({ kind: 'bridge' })
    await clock.settle()
    expect(w.prompts).toEqual(['go on', 'go on'])
    expect([w.context[1], w.board.runs]).toEqual([[WAITING], ['back']])
    expect(w.store.get(KEY)).toBe(0)
    // stopped with Esc, refused by a hook: not told after all
    await w.turn('go on', 'aborted')
    await clock.settle()
    w.board.isRefused = true
    await w.typed()
    await clock.settle()
    expect(w.board.runs.slice(1)).toEqual([`untold ${MSG} ${OTHER}`, 'back', `untold ${MSG} ${OTHER}`])
    // answered: its notice is read, and the board names no more
    w.board.isRefused = false
    await w.typed()
    w.board.look = '0 1'
    await w.turn()
    await clock.settle()
    expect(w.board.runs.slice(4)).toEqual(['back', `heard ${MSG} ${OTHER}`])
  })

// A prompt can end with no turn, as after an Esc before its turn or for /cost, and another turn can come first.
// The line then counts as not told, so it may come twice, and is never lost.
test('message: only the answer of the turn that began with its own prompt takes a line', async ($, on) => {
  const w = world($, on, 0)
  const clock = mock.clock(on)
  Object.assign(w.board, {
    pane: '%1', look: '1 1', back: JSON.stringify({ text: WAITING, ids: [MSG], notices: [MSG] }),
  })
  const runs = async () => {
    await clock.settle()
    return w.board.runs.splice(0)
  }
  await w.typed()
  expect(await runs()).toEqual(['back'])
  // no turn came: the same words are sent again
  await w.typed()
  expect([await runs(), w.context]).toEqual([[`untold ${MSG}`, 'back'], [[WAITING], [WAITING]]])
  // a wake's turn came first
  await w.turn('Another Claude session sent a message: go on')
  expect(await runs()).toEqual([`untold ${MSG}`])
  await w.typed()
  await w.turn()
  expect(await runs()).toEqual(['back', `heard ${MSG}`])
  // the same words twice: the first without the line, and its turn leaves the line of the second alone
  w.board.look = '0 1'
  await w.typed()
  w.board.look = '1 1'
  await w.typed()
  await w.turn()
  expect(await runs()).toEqual(['back', `untold ${MSG}`])
  // the same words went into a running turn. Once a later prompt began its turn they take no line any more
  await w.typed({ kind: 'composer' }, { turnId: 't' })
  w.board.look = '0 1'
  await w.typed({ kind: 'composer' }, { text: 'and the docs' })
  await w.turn('and the docs')
  w.board.look = '1 1'
  await w.typed()
  await w.turn()
  expect(await runs()).toEqual(['back', `heard ${MSG}`])
  // one that the mod forgot, as after a reload
  w.board.back = JSON.stringify({ notices: [OTHER] })
  await w.typed()
  expect(await runs()).toEqual(['back', `untold ${OTHER}`])
})

test('message: a prompt waits for the line one second at most, and the line then counts as not told', async ($, on) => {
  const w = world($, on, 0)
  const clock = mock.clock(on)
  let answer = () => {}
  Object.assign(w.board, {
    pane: '%1',
    look: '1 1',
    back: JSON.stringify({ text: WAITING, ids: [MSG] }),
    until: new Promise<void>(done => (answer = done)),
  })
  const sent = w.typed()
  await clock.advance(999)
  expect(w.prompts).toEqual([])
  await clock.advance(1)
  await sent
  expect([w.prompts, w.context]).toEqual([['go on'], [undefined]])
  answer()
  await clock.settle()
  expect(w.board.runs).toEqual(['back', `untold ${MSG}`])
})

// A queued prompt can be taken back, and a line beside it would be gone with it.
test('message: a command and a prompt sent during a turn take no line, and the end of the turn tells', async ($, on) => {
  const w = world($, on, 0)
  const clock = mock.clock(on)
  w.board.pane = '%1'
  await w.started()
  await clock.settle()
  Object.assign(w.board, { look: '1 1', back: JSON.stringify({ text: WAITING, ids: [MSG], notices: [MSG] }) })
  await w.typed({ kind: 'composer' }, { command: { name: 'cost', args: '' } })
  await w.typed({ kind: 'composer' }, { turnId: 't' })
  await clock.settle()
  expect([w.context, w.board.runs]).toEqual([[undefined, undefined], ['back']])
  await w.turn('')
  await clock.settle()
  expect([w.prompts, w.board.runs]).toEqual([['go on', 'go on', WAITING], ['back', 'back notices']])
})

test('message: the end of a turn tells of a notice alone, below the limit, and never in a session with no person',
  async ($, on) => {
    const w = world($, on, 0)
    const clock = mock.clock(on)
    const turn = async () => {
      await w.turn(`The cockpit-events plugin sent a message:\n${WAITING}\n\nIts frame.`)
      await clock.settle()
    }
    Object.assign(w.board, { pane: '%1', look: '1 1' })
    await turn()
    expect(w.board.runs).toEqual([])
    await w.started()
    await clock.settle()
    w.board.back = JSON.stringify({ text: WAITING, ids: [MSG], notices: [MSG] })
    await turn()
    expect(w.board.runs).toEqual(['back', 'back notices'])
    expect([w.prompts, w.store.get(KEY)]).toEqual([[WAITING], 1])
    w.board.look = '0 1'
    await turn()
    expect(w.board.runs.slice(2)).toEqual([`heard ${MSG}`])
    // at the limit nothing is told. Once the person typed, the end of a turn is as a start
    w.store.set(KEY, 3)
    w.board.look = '1 0'
    await turn()
    w.store.set(KEY, 0)
    await turn()
    expect(w.board.runs.slice(3)).toEqual(['full', 'back'])
  })

test('message: a line dropped after Esc counts as not told and comes with the next prompt', async ($, on) => {
  const w = world($, on)
  const clock = mock.clock(on)
  Object.assign(w.board, { pane: '%1', look: '1 1', back: JSON.stringify({ text: WAITING, ids: [MSG] }), isStopped: true })
  await w.started()
  await clock.settle()
  expect(w.prompts).toEqual([])
  expect(w.board.runs).toEqual(['back', `untold ${MSG}`])
  await w.typed()
  expect([w.prompts, w.context]).toEqual([['go on'], [[WAITING]]])
})
