// The account mod's contract (account.js, #1817): which model requests go out on the billed
// account's setup-token, which stay on the login, and what refuses a token before anything is
// sent. Each hook a test registers stands for the engine beneath the mod: the pane's tmux,
// agent-state (its account-mod and its token-kept, cockpit-tui's accounts kept), the token file
// and the store. The network is the `next` that `ask` hands the mod's own
// http.fetch hook (world). Every token is made up, and no request leaves.
import type { On } from 'claude-code'
import type { Engine } from 'claude-code/testing'
import { expect, test } from 'claude-code/testing'

import { account, accountStart, accountTurn } from '../hooks/account.js'

const TOKEN = 'sk-ant-oat01-zzFAKEaccountmod0123456789abcdefghijklmnopqrstuvwxyz_-0123'
const FILE = '/c/tmux-cockpit/tokens/2'
const US = String.fromCharCode(31)
const MODEL = 'https://api.anthropic.com/v1/messages'
const COUNT = 'https://api.anthropic.com/v1/messages/count_tokens'
const LOGIN = { authorization: '[redacted]', 'x-api-key': '[redacted]', 'anthropic-beta': 'b1,b2' }
const RUN = { exitCode: 0, stdout: '', stderr: '', isStdoutTruncated: false, isStderrTruncated: false }
// accounts kept's sig for a token file it keeps
const SIG_OK = 'file|600|1000|108|42|1700000000.000000000'
// what token-kept answers for a token file it keeps, and for one of mode 644. A world that reaches
// token-kept sets one of them, or another answer, as keep: the stub has no default.
const KEPT = { exitCode: 0, stdout: `${SIG_OK}\n` }
const KEEP_644 = { exitCode: 1, stdout: 'file mode 644, not 600\n' }
// what a test fails with when its world reaches token-kept with no keep
const NO_KEEP = 'world has no keep for token-kept'
// what agent-state account-mod held says on exit 4, a write it could not check (#2774)
const UNSURE = 'agent-state account-mod: tmux cut the pane listing three times, so held could not be checked'
// what agent-state account-mod says under a nested claude (#2797)
const NESTED_SAID = 'agent-state account-mod: a nested claude marks nothing on the pane it inherited, so held was not written'
// what agent-state token-kept answers for a board older than the plugin (lib/tui.sh, tui_build)
const STALE = 'agent-state token-kept: cockpit-tui is too old. Run make tui in ~/tmux-cockpit'

type Answer = { status: number; headers?: Record<string, string> }
type World = {
  bill?: string // the pane's @cockpit_bill
  loaded?: string // its @cockpit_bill_mod, this claude's own when absent
  front?: string // its @cockpit_claude_pid, the claude the hooks last named, this one when absent
  // #2774: the pane's @cockpit_bill at each read in turn, null for a read tmux fails, then bill's
  bills?: (string | null)[]
  quiet?: boolean // CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC set
  // agent-state token-kept's answer before the read, or a run that rejects. A world without one
  // that reaches token-kept fails its test with NO_KEEP.
  keep?: { exitCode: number; stdout?: string; stderr?: string } | 'throw'
  after?: string // token-kept's sig after the read, when the file changed
  text?: string // what the token file holds
  tmux?: 'throw' | 'fail' // tmux cannot be run, or answers with an error
  read?: 'throw' // the token file cannot be read
  store?: 'get' | 'set' // the store rejects a read, or a write
  nopane?: boolean // TMUX_PANE unset
  // agent-state cannot be run, exits 1, exits 1 once gate opens, exits 4, a held it wrote and could
  // not check (#2774), or exits 3, a nested claude's, which marks nothing (#2797)
  state?: 'throw' | 'fail' | 'hang' | 'unsure' | 'nested'
  gate?: Promise<void> // what a hanging agent-state waits for
  redact?: 'throw' // session.redact rejects
  wrong?: string // #3088: why account-mod token says that the token is another account's, exit 6
  // #2646: what $.process.hookEnv() gives as CLAUDE_PID ('4242' when unset), none at all, or a
  // call that rejects
  claude?: string | 'none' | 'throw'
}

// Each world has a pane of its own: the mod keeps what it last told agent-state per pane, for as
// long as it is loaded, so a pane shared between tests would hide a mark.
let panes = 0

// The world beneath the mod: a pane billed to account 2, whose token file holds TOKEN, and the
// network, which answers each request in turn from `answers` (200 once they run out) and keeps
// what it was sent. The pane's options, agent-state, the token file, the store and redact answer the
// kit's `$` through `on`, and `mod`, the `$` that `ask` hands account()'s own hook.
function world($: Engine, on: On, w: World = {}) {
  const sent: { url: string; headers: Record<string, string>; init: unknown }[] = []
  const told: string[][] = []
  const asked: string[][] = [] // each account-mod token run, by its words (#3088)
  // the CLAUDE_PID each account-mod run was handed in its env, by the order of told (#2646)
  const pids: (string | undefined)[] = []
  const kept: string[][] = [] // each agent-state token-kept argv after the script
  const logs: { text: string; to: string }[] = []
  const answers: Answer[] = []
  const store: Record<string, unknown> = {}
  let keeps = 0
  let stray = false // token-kept was reached in a world with no keep
  const pane = `%${++panes}`
  const env = (name: string) =>
    name === 'TMUX_PANE' ? (w.nopane ? undefined : pane)
    : name === 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC' && w.quiet ? '1'
    : undefined
  const text = () => w.text ?? `${TOKEN}\n`
  const redact = (t: string) => {
    if (w.redact === 'throw') throw new Error('could not mask maskme')
    return t.replaceAll('maskme', '[masked]')
  }
  // A hook's deny is what rejects the caller's promise (API types, ValueOrDeny), as a throw is
  // skipped.
  const masked = (t: string) => (w.redact === 'throw' ? { deny: 'could not mask maskme' } : { value: redact(t) })
  const run = (argv: readonly string[], init?: { env?: Record<string, string> }) => {
    const [cmd, ...args] = argv
    if (cmd === 'tmux') {
      if (w.tmux === 'throw') throw new Error('no tmux here')
      if (w.tmux === 'fail') return { ...RUN, exitCode: 1, stderr: `can't find pane: ${pane}\n` }
      const b = w.bills?.shift()
      if (b === null) return { ...RUN, exitCode: 1, stderr: `can't find pane: ${pane}\n` }
      const marks = [w.loaded ?? 'loaded 4242:1', w.front ?? '4242:1']
      return { ...RUN, stdout: [b ?? w.bill ?? '2', FILE, ...marks].join(US) + '\n' }
    }
    if (cmd?.endsWith('/../../scripts/agent-state') && args[0] === 'token-kept') {
      kept.push(args)
      keeps += 1
      if (w.keep === undefined) {
        stray = true
        throw new Error(NO_KEEP)
      }
      if (w.keep === 'throw') throw new Error('spawn EACCES')
      if (keeps > 1 && w.after !== undefined) return { ...RUN, stdout: `${w.after}\n` }
      return { ...RUN, ...w.keep }
    }
    // the draft mark's verb, which the session start runs (draft.js, #2673): not the account mod's
    if (cmd?.endsWith('/../../scripts/agent-state') && args[0] === 'account-mod' && args[2] === 'draft') return RUN
    if (cmd?.endsWith('/../../scripts/agent-state')) {
      const token = args[0] === 'account-mod' && args[2] === 'token'
      if (token) asked.push(args.slice(2))
      if (w.state === 'throw') throw new Error('spawn EACCES')
      // token writes the pane's mark itself, on or refused with why (#3088)
      if (token) told.push(['account-mod', pane, ...(w.wrong ? ['refused', args[3]!, w.wrong] : ['on', args[3]!])])
      else told.push(args)
      pids.push(init?.env?.CLAUDE_PID)
      const failed = { ...RUN, exitCode: 1, stderr: 'no server running on maskme\nmore\n' }
      if (w.state === 'hang') return w.gate!.then(() => failed)
      if (w.state === 'fail') return failed
      if (w.state === 'unsure') return { ...RUN, exitCode: 4, stderr: `${UNSURE}\nmore\n` }
      if (w.state === 'nested') return { ...RUN, exitCode: 3, stderr: `${NESTED_SAID}\n` }
      if (token && w.wrong) return { ...RUN, exitCode: 6, stdout: `${w.wrong}\n` }
      return RUN
    }
    throw new Error(`no such command here: ${cmd}`)
  }
  on('env.get', (_, e) => ({ value: env(e.name) }))
  on('store.get', (_, e) => ({ value: store[e.key] }))
  on('store.set', (_, e) => {
    store[e.key] = e.value
    return { value: undefined }
  })
  on('fs.read', () => ({ value: text() }))
  on('session.redact', (_, e) => masked(e.text))
  on('process.run', (_, e) => ({ value: run(e.argv) }))
  on('ui.log', (_, e) => {
    logs.push({ text: e.text, to: e.to })
    return { value: undefined }
  })
  on('session.start', (_, e) => ({ cwd: e.cwd }))
  // What the start hook's other parts need (message.js, wakes.js, the draft mark's box read in
  // draft.js), which these tests leave alone.
  on('prompt.read', () => ({ value: { text: '', cursor: 0 } }))
  on('session.id', () => ({ value: `sid${pane}` }))
  on('tool.register', (_, e) => ({ value: { tool: `mcp__cockpit-events__${e.name}` } }))
  const started = () => $.session.start({ cwd: '/', surface: 'terminal', isInteractive: true })
  // The engine's model request cannot come from the kit: a test's `$` carries the engine's events
  // alone (API types, testing's Engine: "[N in keyof EventCalls]"), and http.fetch is a call on `$`
  // the host serves (OpEventOf), so `$.http` is undefined there. So `ask` runs account()'s own
  // http.fetch hook, as send.test.ts runs serve's, with `mod` and a `next` of its own whose origin
  // is the engine's. A hook that throws runs its .catch handler with `next.called` and
  // `next.error` (API types, CatchHandler, Caught), and with no .catch it is absent and the request
  // goes on beneath (Registration).
  const mod = {
    plugin: { root: '/mod' },
    env: { get: async (name: string) => env(name) },
    store: {
      get: async (key: string) => {
        if (w.store === 'get') throw new Error('the store cannot be read')
        return store[key]
      },
      set: async (key: string, value: unknown) => {
        if (w.store === 'set') throw new Error('the store cannot be written')
        store[key] = value
      },
    },
    fs: {
      read: async () => {
        if (w.read === 'throw') throw new Error('EACCES')
        return text()
      },
    },
    session: { redact: async (t: string) => redact(t) },
    ui: { log: (text: string, o: { to: string }) => void logs.push({ text, to: o.to }) },
    process: {
      run: async (argv: readonly string[], init?: { env?: Record<string, string> }) => run(argv, init),
      // the variables as a command hook gets them (API types, process.hookEnv)
      hookEnv: async () => {
        if (w.claude === 'throw') throw new Error('the plugin data folder cannot be made')
        const data = { CLAUDECODE: '1', CLAUDE_PLUGIN_DATA: '/data' }
        return w.claude === 'none' ? data : { ...data, CLAUDE_PID: w.claude ?? '4242' }
      },
    },
  }
  const net = (e: { url: string; init?: { headers?: Record<string, string> } }) => {
    sent.push({ url: e.url, headers: { ...(e.init?.headers ?? {}) }, init: e.init })
    const a = answers.shift() ?? { status: 200 }
    return { value: { status: a.status, ok: a.status < 300, headers: a.headers ?? {}, text: '' } }
  }
  type Hook = (...args: unknown[]) => Promise<{ deny?: string; value?: { status: number } }>
  let hook: Hook = () => Promise.reject(new Error('account() hooked no http.fetch'))
  let caught: Hook | undefined
  account((event: string, ...rest: unknown[]) => {
    if (event === 'http.fetch') hook = rest[rest.length - 1] as Hook
    return { catch: (handler: Hook) => void (event === 'http.fetch' && (caught = handler)) }
  })
  // One engine request: its status, or the words that refused it.
  const ask = async (url = MODEL, method = 'POST', plugin = 'engine') => {
    const e = { url, init: { method, headers: { ...LOGIN }, body: '{}' } }
    let last: ReturnType<typeof net> | undefined
    const beneath = async (x: typeof e) => (last = net(x))
    const origin = { plugin }
    let r: { deny?: string; value?: { status: number } } | undefined
    try {
      r = await hook(mod, e, Object.assign(beneath, { origin }))
    } catch (error) {
      const called = last !== undefined
      const replay = async (x: typeof e) => (called ? last : beneath(x))
      r = caught ? await caught(mod, e, Object.assign(replay, { origin, called, error })) : await beneath(e)
    }
    // The mod catches the stub's throw and refuses, so a stray token-kept fails here, by name.
    if (stray) throw new Error(NO_KEEP)
    if (r?.deny !== undefined) return { denied: String(r.deny) }
    return { status: r?.value?.status }
  }
  // What account-mod was told for this pane.
  const mark = (...words: string[]) => ['account-mod', pane, ...words]
  // The end of a main-loop turn, as register.js's turn.complete hook hands it on, and a session's
  // start, both to the module this file imports, which keeps whether ask reached it.
  const turn = (reason = 'answer') => accountTurn(mod, { reason })
  const restart = () => accountStart(mod)
  return { sent, told, asked, pids, kept, logs, answers, store, started, ask, turn, restart, mark, pane, w }
}

// Lets every promise that can settle without the gate settle: the mod's $ here is promises
// alone, and a hook module has no timers (docs: "no timer globals such as setTimeout").
const settle = async () => {
  for (let i = 0; i < 1000; i++) await Promise.resolve()
}

const refused = (why: string) => `cockpit: 2's token was refused: ${why}. Nothing was sent.`
const answered = (why: string) =>
  `cockpit: 2's token was refused: ${why}. It was sent once, and nothing more goes on it.`

test('a session start writes no mark', async ($, on) => {
  const w = world($, on)
  await w.started()
  expect(w.told).toEqual([])
})

// A turn's requests here are on a pane with no bill, so only the turn's end tells a mark.
// The mark is in place at the first request, so a read of it at the end of that first turn, as
// auto mode's Stop hook makes, finds loaded whichever turn-end hook runs first (#2331).
test('on a first turn the mark is loaded at its first engine request, before the turn ends',
  async ($, on) => {
    const w = world($, on, { bill: '' })
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.told).toEqual([w.mark('loaded')])
    await w.ask()
    await w.turn()
    expect(w.told).toEqual([w.mark('loaded')])
  })

// #2646: loaded names the claude the mod runs in by the CLAUDE_PID hookEnv gives, handed to
// agent-state as its env, which run sets over the host's own; the other marks get none.
test('the loaded write hands agent-state the CLAUDE_PID hookEnv gives, and the other marks none',
  async ($, on) => {
    const w = world($, on, { keep: KEPT })
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.told).toEqual([w.mark('loaded'), w.mark('on', '2')])
    expect(w.pids).toEqual(['4242', undefined])
  })

test('with no CLAUDE_PID from hookEnv, the loaded write hands agent-state an empty one',
  async ($, on) => {
    const w = world($, on, { bill: '', claude: 'none' })
    await w.ask()
    expect(w.told).toEqual([w.mark('loaded')])
    expect(w.pids).toEqual([''])
  })

test('a hookEnv that rejects runs no loaded write, and the turn end says why once, naming the restart',
  async ($, on) => {
    const w = world($, on, { bill: '', claude: 'throw' })
    expect(await w.ask()).toEqual({ status: 200 })
    await w.turn()
    expect(w.told).toEqual([])
    const why = "Claude Code's hookEnv was refused or failed, so no CLAUDE_PID names this claude"
    const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: ${why}`
    expect(w.logs).toEqual([
      { text, to: 'debug' },
      { text: `${text}. So m restarts ${w.pane}.`, to: 'transcript' },
    ])
  })

test('an answered turn whose engine requests the mod never got marks it held', async ($, on) => {
  const w = world($, on)
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
})

test('a held mark that drops a bill says so on the transcript, once', async ($, on) => {
  const w = world($, on)
  await w.turn()
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
  const text =
    `cockpit: ${w.pane}'s bill to 2 was dropped: Claude Code's built-in guard keeps the account ` +
    "mod off this pane's model requests, so they go on its login."
  expect(w.logs).toEqual([{ text, to: 'transcript' }])
})

// #2797: under a nested claude agent-state writes no mark and exits 3. The mod says nothing for
// that pane and runs no more marks there: its held reads no bill again, so the failed second read
// here is never made, and the next turn end runs nothing.
test("a nested claude's held says nothing, reads no bill again, and runs once", async ($, on) => {
  const w = world($, on, { state: 'nested', bills: ['2', null, '2'] })
  await w.turn()
  expect(w.logs).toEqual([])
  w.w.bills!.shift()
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
  expect(w.logs).toEqual([])
})

// #2797: a nested claude's loaded, which agent-state does not write, is not tried again at the
// turn end, and no restart is said.
test("a nested claude's loaded is not tried again and says nothing", async ($, on) => {
  const w = world($, on, { state: 'nested', bill: '' })
  expect(await w.ask()).toEqual({ status: 200 })
  await w.turn()
  expect(w.told).toEqual([w.mark('loaded')])
  expect(w.logs).toEqual([])
})

// #2774: agent-state's exit 4 is a held it wrote and could not check, said as such, and a bill
// that stays named is not said as dropped.
test('a held mark agent-state could not check says so, and a bill still named is not said dropped', async ($, on) => {
  const w = world($, on, { state: 'unsure', bills: ['2', '2'] })
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
  const text = `cockpit: the account mod's held mark, @cockpit_bill_mod, could not be checked on ${w.pane}: agent-state account-mod exited 4: ${UNSURE}`
  expect(w.logs).toEqual([{ text, to: 'transcript' }])
})

// #2774: the bill is read again after a held agent-state did not confirm, and a bill gone by then
// is said as dropped.
test('a held mark agent-state could not check that dropped the bill says the drop', async ($, on) => {
  const w = world($, on, { state: 'unsure', bills: ['2', ''] })
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
  const unsure = `cockpit: the account mod's held mark, @cockpit_bill_mod, could not be checked on ${w.pane}: agent-state account-mod exited 4: ${UNSURE}`
  const drop =
    `cockpit: ${w.pane}'s bill to 2 was dropped: Claude Code's built-in guard keeps the account ` +
    "mod off this pane's model requests, so they go on its login."
  expect(w.logs).toEqual([{ text: unsure, to: 'transcript' }, { text: drop, to: 'transcript' }])
})

// #2774: held may have landed when agent-state did not confirm it, so a read of the bill after it
// that fails says that the drop cannot be said, not that no mark was written: on the transcript
// once per pane, then in the debug log, as the next turn's end runs held again.
test('a held mark agent-state could not check, whose bill cannot be read again, says so once', async ($, on) => {
  const w = world($, on, { state: 'unsure', bills: ['2', null, '2', null] })
  await w.turn()
  await w.turn()
  expect(w.told).toEqual([w.mark('held'), w.mark('held')])
  const unsure = `cockpit: the account mod's held mark, @cockpit_bill_mod, could not be checked on ${w.pane}: agent-state account-mod exited 4: ${UNSURE}`
  const reread =
    `cockpit: the account mod could not read ${w.pane}'s bill again after its held mark, so a bill that ` +
    'held dropped is not said'
  expect(w.logs).toEqual([
    { text: unsure, to: 'transcript' },
    { text: reread, to: 'transcript' },
    { text: unsure, to: 'debug' },
    { text: reread, to: 'debug' },
  ])
})

// #2774: a held run that rejects, as one still going at RUN_MS does, may have written the mark:
// on the transcript once per pane, then in the debug log at the next turn's end.
test('a held run that rejects says the mark may not have been written, once', async ($, on) => {
  const w = world($, on, { state: 'throw', bills: ['2', '2', '2', '2'] })
  await w.turn()
  await w.turn()
  const why = 'agent-state account-mod was refused, did not start or timed out'
  const text = `cockpit: the account mod's held mark, @cockpit_bill_mod, may not have been written on ${w.pane}: ${why}`
  expect(w.logs).toEqual([
    { text, to: 'transcript' },
    { text, to: 'debug' },
  ])
})

test('a held mark on a pane with no bill says nothing', async ($, on) => {
  const w = world($, on, { bill: '' })
  await w.turn()
  expect(w.told).toEqual([w.mark('held')])
  expect(w.logs).toEqual([])
})

// The one test of NO_TURN: the module says it on the transcript once for as long as it is loaded.
test('a turn end whose bill read fails writes no mark, and says so, on the transcript once', async ($, on) => {
  const w = world($, on, { tmux: 'fail' })
  await w.turn()
  await w.turn()
  expect(w.told).toEqual([])
  const text = "cockpit: the account mod wrote no mark at this turn's end: its read of the pane or the bill failed"
  expect(w.logs).toEqual([
    { text, to: 'transcript' },
    { text, to: 'debug' },
  ])
})

test('a turn that ends on no answer, with no engine request, marks nothing', async ($, on) => {
  const w = world($, on)
  for (const reason of ['aborted', 'error', 'refusal']) await w.turn(reason)
  expect(w.told).toEqual([])
})

// A turn that sent no request, such as one a turn.step hook answered, after one that did (#2331).
test('an answered turn with no engine request, after a turn that had one, stays loaded',
  async ($, on) => {
    const w = world($, on, { bill: '' })
    await w.ask()
    await w.turn()
    await w.turn()
    expect(w.told).toEqual([w.mark('loaded')])
  })

test('a held pane is loaded again at its next engine request, and its turn end marks nothing',
  async ($, on) => {
    const w = world($, on, { bill: '' })
    await w.turn()
    await w.ask(COUNT)
    await w.turn()
    expect(w.told).toEqual([w.mark('held'), w.mark('loaded')])
  })

// #2969: two claudes in one shell share the pane's one mark, and a prompt in the other one drops it.
test('a loaded mark that was lost is written again at a model request, by the claude the hooks named alone',
  async ($, on) => {
    const w = world($, on, { bill: '' })
    await w.ask()
    await settle()
    w.w.loaded = 'loaded 99:1'
    w.w.front = '99:1'
    await w.ask()
    await settle()
    expect(w.told).toEqual([w.mark('loaded')])
    w.w.front = '4242:1'
    w.w.state = 'fail'
    expect(await w.ask()).toEqual({ status: 200 })
    await settle()
    w.w.state = undefined
    await w.ask()
    await settle()
    // the other one was closed: its SessionEnd left no mark and no name
    w.w.loaded = ''
    w.w.front = ''
    await w.ask()
    await settle()
    w.w.loaded = 'loaded 4242:1'
    await w.ask()
    await w.turn()
    expect(w.told).toEqual(Array(4).fill(w.mark('loaded')))
  })

test('a session start forgets the engine requests before it', async ($, on) => {
  const w = world($, on, { bill: '' })
  await w.ask()
  await w.restart()
  await w.turn()
  expect(w.told).toEqual([w.mark('loaded'), w.mark('held')])
})

test('with no TMUX_PANE a turn end writes no mark', async ($, on) => {
  const w = world($, on, { nopane: true })
  await w.ask()
  await w.turn()
  expect(w.told).toEqual([])
})

test('a session start with no TMUX_PANE writes no mark, and says so in the debug log alone',
  async ($, on) => {
    const w = world($, on, { nopane: true })
    await w.started()
    expect(w.told).toEqual([])
    const text = 'cockpit: the account mod writes no mark: TMUX_PANE is not set'
    expect(w.logs).toEqual([{ text, to: 'debug' }])
  })

// The request's own try is quiet: only a turn end's retry that fails too is said on the
// transcript, with the restart the pane gets at a switch by hand (#2331).
test('a loaded write that fails is tried once more at the turn end, and that failure is said once, naming the restart',
  async ($, on) => {
    const w = world($, on, { state: 'fail', bill: '' })
    expect(await w.ask()).toEqual({ status: 200 })
    await w.turn()
    await w.turn()
    expect(w.told).toEqual([w.mark('loaded'), w.mark('loaded')])
    const why = 'agent-state account-mod exited 1: no server running on [masked]'
    const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: ${why}`
    expect(w.logs).toEqual([
      { text, to: 'debug' },
      { text: `${text}. So m restarts ${w.pane} until a model request writes it.`, to: 'transcript' },
    ])
  })

test("a turn end's retry writes the loaded mark the request's try could not", async ($, on) => {
  const w = world($, on, { state: 'fail', bill: '' })
  await w.ask()
  w.w.state = undefined
  await w.turn()
  await w.turn()
  expect(w.told).toEqual([w.mark('loaded'), w.mark('loaded')])
  const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: agent-state account-mod exited 1: no server running on [masked]`
  expect(w.logs).toEqual([{ text, to: 'debug' }])
})

test('a loaded mark that keeps failing is tried twice a session, said on the transcript once, then in the debug log, until it is written',
  async ($, on) => {
    const w = world($, on, { state: 'fail', bill: '' })
    const session = async () => {
      await w.restart()
      await w.ask()
      await w.ask()
      await w.turn()
    }
    await session()
    await session()
    w.w.state = undefined
    await session()
    w.w.state = 'fail'
    await session()
    const why = 'agent-state account-mod exited 1: no server running on [masked]'
    const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: ${why}`
    const retry = `${text}. So m restarts ${w.pane} until a model request writes it.`
    expect(w.logs).toEqual([
      { text, to: 'debug' },
      { text: retry, to: 'transcript' },
      { text, to: 'debug' },
      { text: retry, to: 'debug' },
      { text, to: 'debug' },
      { text: retry, to: 'transcript' },
    ])
    expect(w.told).toHaveLength(7)
  })

// The loaded write starts at a session's first engine request and no request waits for it, so an
// agent-state that hangs holds up nothing, and no request tries it again. The turn's end waits for
// it, so it lands before that end goes on, and tries it once more (#2331).
test('a loaded write that hangs holds up no engine request, and the turn end waits for it and tries it once more',
  async ($, on) => {
    let open = () => {}
    const w = world($, on, { bill: '', state: 'hang', gate: new Promise<void>(r => (open = r)) })
    let asked = 0
    void w.ask().then(() => asked++)
    void w.ask(COUNT).then(() => asked++)
    await settle()
    expect(asked).toBe(2)
    expect(w.sent).toHaveLength(2)
    let ended = false
    const end = w.turn().then(() => (ended = true))
    await settle()
    expect(ended).toBe(false)
    open()
    await end
    expect(w.told).toEqual([w.mark('loaded'), w.mark('loaded')])
    const why = 'agent-state account-mod exited 1: no server running on [masked]'
    const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: ${why}`
    expect(w.logs).toEqual([
      { text, to: 'debug' },
      { text: `${text}. So m restarts ${w.pane} until a model request writes it.`, to: 'transcript' },
    ])
  })

// Every step goes through ask, so every mark here is told by the module this file imports.
test('a mark failing on two words of one pane is said once per word, and a write clears its own word alone',
  async ($, on) => {
    const w = world($, on, { keep: KEEP_644 })
    expect(await w.ask(COUNT)).toEqual({ status: 200 }) // the loaded mark, written
    w.w.state = 'fail'
    expect(await w.ask()).toEqual({ denied: expect.stringContaining('file mode 644, not 600') })
    w.w.keep = KEPT
    expect(await w.ask()).toEqual({ status: 200 })
    w.w.state = undefined
    expect(await w.ask()).toEqual({ status: 200 })
    w.w.state = 'fail'
    w.w.keep = KEEP_644
    expect(await w.ask()).toEqual({ denied: expect.stringContaining('file mode 644, not 600') })
    w.w.keep = KEPT
    w.w.bill = '3'
    expect(await w.ask()).toEqual({ status: 200 })
    const why = 'agent-state account-mod exited 1: no server running on [masked]'
    const line = (word: string) =>
      `cockpit: the account mod's ${word} mark, @cockpit_bill_said, was not written on ${w.pane}: ${why}`
    expect(w.logs).toEqual([
      { text: line('refused'), to: 'transcript' },
      { text: line('token'), to: 'transcript' },
      { text: line('refused'), to: 'debug' },
      { text: line('token'), to: 'transcript' },
    ])
    expect(w.told).toEqual([
      w.mark('loaded'),
      w.mark('refused', '2', 'file mode 644, not 600'),
      w.mark('on', '2'),
      w.mark('on', '2'),
      w.mark('refused', '2', 'file mode 644, not 600'),
      w.mark('on', '3'),
    ])
  })

test('a mark whose line redact rejects is said with a fixed line, and no stderr',
  async ($, on) => {
    const w = world($, on, { state: 'fail', redact: 'throw', bill: '' })
    await w.ask()
    await w.turn()
    const text = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: its why could not be masked`
    expect(w.logs).toEqual([
      { text, to: 'debug' },
      { text: `${text}. So m restarts ${w.pane} until a model request writes it.`, to: 'transcript' },
    ])
  })

test('a refusal whose why redact rejects is denied and marked with a fixed why',
  async ($, on) => {
    const w = world($, on, { keep: KEEP_644, redact: 'throw' })
    const why = 'its why could not be masked'
    expect(await w.ask()).toEqual({ denied: refused(why) })
    expect(w.sent).toEqual([])
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
  })

test('a token mark whose agent-state cannot be run is said on the transcript, and the request stands',
  async ($, on) => {
    const w = world($, on, { state: 'throw', keep: KEPT })
    expect(await w.ask()).toEqual({ status: 200 })
    const why = 'agent-state account-mod was refused, did not start or timed out'
    const loaded = `cockpit: the account mod's loaded mark, @cockpit_bill_mod, was not written on ${w.pane}: ${why}`
    const text = `cockpit: the account mod's token mark, @cockpit_bill_said, was not written on ${w.pane}: ${why}`
    expect(w.logs).toEqual([
      { text: loaded, to: 'debug' },
      { text, to: 'transcript' },
    ])
  })

test('with no @cockpit_bill a model request reaches the engine as it came, authorization included',
  async ($, on) => {
    const w = world($, on, { bill: '' })
    expect(await w.ask()).toEqual({ status: 200 })
    const init = { method: 'POST', headers: LOGIN, body: '{}' }
    expect(w.sent).toEqual([{ url: MODEL, headers: LOGIN, init }])
    expect(w.told).toEqual([w.mark('loaded')])
  })

test('count_tokens on a billed pane stays on the login', async ($, on) => {
  const w = world($, on)
  expect(await w.ask(COUNT)).toEqual({ status: 200 })
  expect(w.sent.map(s => s.headers)).toEqual([LOGIN])
  expect(w.told).toEqual([w.mark('loaded')])
})

test('a model request goes out on the billed token',
  async ($, on) => {
    const w = world($, on, { keep: KEPT })
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.sent.map(s => s.headers)).toEqual([
      { authorization: `Bearer ${TOKEN}`, 'anthropic-beta': 'b1,b2' },
    ])
    expect(w.told).toEqual([w.mark('loaded'), w.mark('on', '2')])
    expect(w.kept).toEqual([['token-kept', FILE, '2'], ['token-kept', FILE]])
  })

// accounts kept's why is the refusal as it came: its cases are the board's (accounts_token.rs's
// refusal) and the shell rows'.
const unchecked = 'the token file could not be checked'
const files: [World, string][] = [
  [{ keep: { exitCode: 1, stdout: 'the file is empty\n' } }, 'the file is empty'],
  [{ keep: KEPT, after: 'file|600|1000|108|43|1700000001.000000000' }, 'the file changed while it was read'],
  [{ keep: KEPT, text: 'sk-ant-api03-zzFAKEnotasetuptoken\n' }, 'it does not hold a setup-token'],
  [{ keep: KEPT, read: 'throw' }, 'the file could not be read'],
  [{ keep: 'throw' }, `${unchecked}: agent-state token-kept was refused, did not start or timed out`],
  [{ keep: { exitCode: 2, stderr: 'boom\nmore\n' } }, `${unchecked}: boom`],
  [{ keep: { exitCode: 0 } }, `${unchecked}: agent-state token-kept exited 0`],
  [{ keep: { exitCode: 1 } }, `${unchecked}: agent-state token-kept exited 1`],
]
for (const [how, why] of files) {
  test(`a token file is refused before a send: ${why}`, async ($, on) => {
    const w = world($, on, how)
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.sent).toEqual([])
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
  })
}

test('a board older than the plugin refuses the request, and the deny names make tui',
  async ($, on) => {
    const w = world($, on, { keep: { exitCode: 3, stderr: `${STALE}\n` } })
    const why = `${unchecked}: ${STALE}`
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.sent).toEqual([])
    expect(w.kept).toEqual([['token-kept', FILE, '2']])
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
  })

test('a 401 on the token refuses it, and the next prompt is refused before it is sent',
  async ($, on) => {
    const w = world($, on, { keep: KEPT })
    w.answers.push({ status: 401 })
    const why = 'it was answered 401'
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(answered(why)) })
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.sent).toHaveLength(1)
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
  })

test('with CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC set a bill is refused and nothing is sent',
  async ($, on) => {
    const w = world($, on, { quiet: true })
    const why = 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC is set'
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.sent).toEqual([])
  })

test('a model request to another host is refused with the host, masked, and nothing is sent',
  async ($, on) => {
    const w = world($, on)
    const r = await w.ask('https://maskme.example/v1/messages')
    const why = 'a model request to [masked].example is not to https://api.anthropic.com'
    expect(r).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
    expect(w.sent).toEqual([])
  })

test('a hook that fails before the send refuses the request, and nothing goes on the login',
  async ($, on) => {
    const w = world($, on)
    w.w.tmux = 'throw'
    expect(await w.ask()).toEqual({ denied: expect.stringContaining("the account mod's hook failed") })
    expect(w.sent).toEqual([])
  })

test('a tmux that answers with an error refuses the request, and nothing goes on the login',
  async ($, on) => {
    const w = world($, on, { tmux: 'fail' })
    expect(await w.ask()).toEqual({ denied: expect.stringContaining("the account mod's hook failed") })
    expect(w.sent).toEqual([])
  })

test('a bill that names no account is refused, and nothing is sent', async ($, on) => {
  const w = world($, on, { bill: 'a b' })
  const why = 'the bill names no account'
  const said = `cockpit: a b's token was refused: ${why}. Nothing was sent.`
  expect(await w.ask()).toEqual({ denied: expect.stringContaining(said) })
  expect(w.sent).toEqual([])
  expect(w.told).toEqual([w.mark('loaded')])
})

// The headers are a stand-in's: no real 429 has been seen. Their names are the docs' (account.js, LIMIT).
const plan = { 'anthropic-ratelimit-unified-representative-claim': 'five_hour' }
const ORG_HEADER = 'anthropic-organization-id'
const ORG = '0b5e7c1a-3f2d-4e8b-9a6c-1d2e3f4a5b60'
const limits: [string, number, Record<string, string>, string[]][] = [
  ['a plan limit closes the account until its retry-after', 429, { ...plan, 'retry-after': '7200' }, ['closed', '2', '7200', '-']],
  ['a plan limit with no retry-after closes it for an unknown time', 429, { ...plan, [ORG_HEADER]: ORG }, ['closed', '2', 'unknown', ORG]],
  ['a retry-after that is no number is unknown', 429, { ...plan, 'retry-after': '1; touch ran' }, ['closed', '2', 'unknown', '-']],
  ['a short throttle closes nothing', 429, { 'retry-after': '7' }, []],
]
for (const [name, status, headers, closed] of limits) {
  test(`${name}, and the answer goes on as it came (#3089)`, async ($, on) => {
    const w = world($, on, { keep: KEPT })
    w.answers.push({ status, headers })
    expect(await w.ask()).toEqual({ status })
    // on comes first off an answer that names an organization, as the ask writes it (#3088)
    const marks = [...(closed.length ? [w.mark(...closed)] : []), w.mark('on', '2')]
    expect(w.told).toEqual([w.mark('loaded'), ...(ORG_HEADER in headers ? marks.reverse() : marks)])
  })
}

for (const store of [undefined, 'set'] as const) {
  test(`a token of another account is refused after its first answer (#3088)${store ? ', though the store keeps no mark' : ''}`,
    async ($, on) => {
      const why = "it belongs to the organization of main, not to 2's"
      // a file of its own, as the mod keeps a refused one for as long as it is loaded
      const keep = { exitCode: 0, stdout: `${SIG_OK}${store ?? 'get'}\n` }
      const w = world($, on, { keep, wrong: why, store })
      w.answers.push({ status: 200, headers: { [ORG_HEADER]: ORG } })
      expect(await w.ask()).toEqual({ status: 200 })
      expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
      expect(w.sent).toHaveLength(1)
      expect(w.asked).toEqual([['token', '2', ORG]])
      // the ask's own mark, and the refusal's
      expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why), w.mark('refused', '2', why)])
    })
}

test('a token whose account is right is asked about once, and again after a new login (#3088)',
  async ($, on) => {
    const kept = (login: string) => ({ exitCode: 0, stdout: `${SIG_OK}again ${login}\n` })
    const why = "it belongs to another organization than 2's login"
    const w = world($, on, { keep: kept('aa') })
    const org = { [ORG_HEADER]: ORG }
    w.answers.push(...Array.from({ length: 5 }, () => ({ status: 200, headers: org })))
    expect(await Promise.all([w.ask(), w.ask()])).toEqual([{ status: 200 }, { status: 200 }])
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.asked).toEqual([['token', '2', ORG]])
    // the account's folder is logged in to another account: this answer finds it
    w.w.keep = kept('bb')
    w.w.wrong = why
    expect(await w.ask()).toEqual({ status: 200 })
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    // and back to the token's own, with the token as it was
    w.w.keep = kept('cc')
    w.w.wrong = undefined
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.asked).toHaveLength(3)
    expect(w.told).toEqual([w.mark('loaded'), w.mark('on', '2'),
      w.mark('refused', '2', why), w.mark('refused', '2', why), w.mark('on', '2')])
  })

test('a 401 whose mark the store cannot keep says so, and the next prompt goes out again',
  async ($, on) => {
    const w = world($, on, { store: 'set', keep: KEPT })
    w.answers.push({ status: 401 })
    const why = 'it was answered 401, and the mod could not keep that mark'
    const again = 'It was sent once, and the next prompt goes out on it again'
    const said = `cockpit: 2's token was refused: ${why}. ${again}.`
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(said) })
    expect(await w.ask()).toEqual({ status: 200 })
    expect(w.sent).toHaveLength(2)
  })

test('a store that cannot be read before the send refuses the token, and nothing is sent',
  async ($, on) => {
    const w = world($, on, { store: 'get', keep: KEPT })
    const why = 'the switch hook failed'
    expect(await w.ask()).toEqual({ denied: expect.stringContaining(refused(why)) })
    expect(w.sent).toEqual([])
    expect(w.told).toEqual([w.mark('loaded'), w.mark('refused', '2', why)])
  })

// A request from a pane is the engine's all the same: it marks the mod loaded.
const untouched: [string, string, string, World, string[][]][] = [
  ['with no TMUX_PANE', MODEL, 'POST', { nopane: true }, []],
  ['a GET to the model path', MODEL, 'GET', {}, [['loaded']]],
]
for (const [what, url, method, how, marks] of untouched) {
  test(`${what}: a billed pane's request goes on to the engine as it came`, async ($, on) => {
    const w = world($, on, how)
    expect(await w.ask(url, method)).toEqual({ status: 200 })
    expect(w.sent.map(s => s.headers)).toEqual([LOGIN])
    expect(w.told).toEqual(marks.map(m => w.mark(...m)))
  })
}

test("a request that is not the engine's goes on as it came on a billed pane", async ($, on) => {
  const w = world($, on)
  expect(await w.ask(MODEL, 'POST', 'cockpit-events')).toEqual({ status: 200 })
  expect(w.sent.map(s => s.headers)).toEqual([LOGIN])
  expect(w.told).toEqual([])
})

test('no token is in anything the mod hands on', async ($, on) => {
  const w = world($, on, { keep: KEPT })
  await w.started()
  w.answers.push({ status: 200 }, { status: 401 })
  const said = [await w.ask(), await w.ask(), await w.ask()]
  expect(said[0]).toEqual({ status: 200 })
  expect(JSON.stringify([said, w.told, w.store])).not.toContain('zzFAKEaccountmod')
})
