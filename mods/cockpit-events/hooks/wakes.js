// The receiving half of the wake limit (#1583, epic #1573): this session holds the cockpit wakes
// other sessions send it to LIMIT since its person last typed (docs/mod.md, "Wake limit"). It also
// tells the board what its senders hear: that it takes wakes, that it is at its limit, and which
// messages it was told (#3406). Each is one run of cockpit-msg (message.js). What waits untold comes
// as one line with its person's next prompt, and a notice at the end of a turn too (#3473).
//
// A wake is a delivery to the main conversation whose origin says the cockpit-events mod of
// another session sent it. The count is one $.store key, wakeKey(the session's id), which only
// this session writes. It is made at 0 when the session starts or a swap binds its id, and removed
// when it ends. A prompt the person sends, typed at the terminal, through Remote Control or as a
// Slack ping, sets it back to 0, and a wake that finds no count is taken.
import { sessionHex } from './map.js'
import { ask } from './message.js'

const LIMIT = 3
// The words a taken wake is logged with (session.receive's `consumed`).
const limitText = n => `woken ${n} times since its person last typed (limit ${LIMIT})`
const NO_COUNT = 'the session keeps no wake count'
const NOT_A_COUNT = 'the wake count in the store is not a count'
const UNREAD = 'the wake count could not be read'
// The words a reset that fails is logged with, in the debug log alone (#1985).
const NOT_RESET = 'the wake count could not be set back to 0'

// The origins of a prompt the person sent (below): the one list, which draft.js's prompt.submit
// hook takes too (#2862).
export const PERSON = [{ kind: 'composer' }, { kind: 'bridge' }, { kind: 'slack-ping' }]

const SEEN = 'this session was told of the message already'
// The message a wake is of. A delivery's text stands in a <cross-session-message> tag, and the sender's
// summary comes before these words, so they count at the end alone.
const ONE = /: message read ([0-9a-f]{32})\s*(?:<\/cross-session-message>\s*)?$/

// The longest a prompt waits for the line of what waits, all reads together.
const LINE_MS = 1000
const LOOK_MS = 5000
// How many messages wait, and 1 when the pane says that this claude takes wakes.
const LOOK = '#{@cockpit_unread} #{==:#{@cockpit_mail},#{@cockpit_claude_pid} open}'

// The session's key: wakes/ and its id as 32 hex digits, the form `cockpit-msg who` prints.
const wakeKey = id => 'wakes/' + sessionHex(id)

// A claimed delivery is a wake when it is for the main conversation (no agentId) and did not
// come through the agent-team mailbox, whose origin names a teammate.
const counted = e => e.agentId === undefined && !('teammate' in e.origin)

// Why a wake is taken at the count the store holds, or null when it may pass: no count, a value
// that is no count, or a count at LIMIT.
const judge = n => {
  if (n === undefined) return NO_COUNT
  if (!Number.isInteger(n) || n < 0) return NOT_A_COUNT
  if (n >= LIMIT) return limitText(n)
  return null
}

// One read of the count and the write after it at a time, so two wakes at once cannot both read
// 2. A module variable: a reload starts a new queue.
let queue = Promise.resolve()
// A person sits at this session's prompt. Another, such as claude -p, gets no line.
let hasPerson = false
// The lines on their way to the model: each with its messages' `ids`, `is`, whether a turn's text is the
// prompt that carries it, and `turn`, the id of the turn that began with that prompt. Only the answer of
// that turn takes the line (turnEnded). In every other case its messages count as not told, so a line can
// come twice and never gets lost. A reload starts an empty list (waits). A prompt of the person's with no
// line stands here too, with no ids: if the same words are sent twice, its turn must not take the other's line.
let given = []
// How many prompts with no line are remembered. One that went into a running turn begins none, and stays until
// a later prompt of the person's begins its turn.
const PLAIN = 20
const inTurn = step => {
  const run = queue.then(step)
  queue = run.catch(() => {})
  return run
}

export const wakes = on => {
  // A peer delivery that carries this mod's claim. The hook is a function literal, as is each
  // hook this mod registers.
  on('session.receive', { origin: { kind: 'peer', plugin: 'cockpit-events' } }, ($, e, next) =>
    counted(e) ? inTurn(() => wake($, e, next)) : next(e))
    // Reached when the hook fails (#1583). Before next ran, $.session.id or $.store.get failed or
    // the hook ran out of time: the count cannot be read, so the wake is taken, as the limit
    // must hold whenever it cannot be checked. Once next ran, the delivery is queued (or next
    // rejected, for a message held for the person) and next(e) replays that answer, so nothing
    // runs twice: a $.store.set that fails then leaves the wake queued and not counted. A wake that
    // ran out of time in the queue still takes its turn later and, below the limit, calls next.
    // The docs leave open what that next does (docs/mod.md, "Wake limit", #1682).
    .catch(($, e, next) => (next.called ? next(e) : { consumed: UNREAD }))
  // A prompt the person sent: typed at the terminal, origin kind 'composer'; through Remote
  // Control from a phone or a web client, kind 'bridge' (#1924); or a Slack ping, kind
  // 'slack-ping' (#1985). The API types say of 'bridge' "The user's message through the Remote
  // Control bridge (a phone or web client)", and of 'slack-ping' "The session's owner pinging it
  // from Slack." (PromptOrigin). One hook takes the three: at `origin` a matcher gives "one
  // MatcherOne, or an array of them matched as one-of" (API types, MatcherValue), and "an array is
  // any-of" (API types, Matcher). The reset joins the queue and nothing waits
  // for it, as turn.complete does not wait for its push. What waits goes along as context, which the
  // model reads and the person doesn't see: "A hook attaches on the way down" (API types,
  // PromptSubmitInput). The prompt waits for that line alone, and at most LINE_MS. A line that did not get
  // in counts as not told. A command takes none, as its text is the engine's, nor does a prompt sent during
  // a turn: the person can take it back out of Claude Code's queue, and the line with it. The turn's end
  // (turnEnded) or the next prompt at rest tells then.
  on('prompt.submit',
    { origin: PERSON },
    async ($, e, next) => {
      void inTurn(() => reset($))
      if (e.command !== undefined) return next(e)
      const isQueued = e.turnId !== undefined
      // at rest no turn is left to take a line: its prompt ended with none, as after an Esc before its turn
      if (!isQueued) takeBack($, given.filter(g => g.ids.length > 0))
      const pane = isQueued ? Promise.resolve(QUIET) : look($)
      const { text, ids } = isQueued ? NONE : await beside($, pane)
      const one = give(ids, t => t === e.text)
      let isIn = false
      try {
        const done = await next(text === undefined ? e : { ...e, context: [...(e.context ?? []), text] })
        isIn = done.drop === undefined
        return done
      } finally {
        if (!isIn) takeBack($, [one])
        void pane.then(({ isWaiting, isOpen }) => !isWaiting && !isOpen && comeBack($))
      }
    })
  // A /clear, a /resume, a /branch or a rewind swaps the conversation, and no session.start fires
  // for it. session.load "Fires when the conversation is about to be swapped", and "`next(e)`
  // resolves `{ id }` once the new one is bound" (API types): that id's count starts then,
  // through the queue as the session's does, and nothing waits for it. A rewind binds the id the
  // session had, and start keeps the count there. A swap refused with `{ skip }`, or one whose
  // next rejects, binds no id this hook is told of, and no count starts. The swap removes no
  // count: the id it leaves loses its count at its session.end.
  // The hook observes, and has no .catch: a registration "without it a failed hook is absent"
  // (API types, Registration), and a hook that "failed after `next` resolved: that result
  // stands, and nothing runs a second time" (online mods docs, Handle a hook that fails). So it
  // can neither veto nor repeat the person's swap.
  on('session.load', async ($, e, next) => {
    const done = await next(e)
    if (done.id !== undefined) void inTurn(() => start($, done.id)).then(() => comeBack($)).catch(() => {})
    return done
  })
  // The session ends, for any reason, a /clear's old id included: its count goes. The delete
  // waits in the queue behind a wake in flight, so that wake's write cannot land after it and
  // leave a count for a session that has ended. The end waits for the delete, inside the one short
  // bound the whole session.end chain shares (API types, SessionEndInput), since the process may
  // exit right after. A delete that fails fails the hook, and the session ends all the same: a
  // registration "without it a failed hook is absent" (API types, Registration).
  on('session.end', async ($, e, next) => {
    await inTurn(() => $.store.delete(wakeKey(e.sessionId)))
    return next(e)
  })
}

// The session starts: its count starts at 0 (#1583). register.js's one session.start hook calls
// this: a second such hook with no matcher is refused at load, "a repeat throws" (API types, On).
// session.start "Fires once per process for each loaded plugin, before the first prompt, then once
// per fresh load of one (never `/clear`)" (API types), so a reload finds the count there and keeps
// it. The write joins the queue, so a wake that comes as the session starts finds the 0. The
// queue's catch takes the write's failure, and the caller does not wait for it: a store that
// cannot be written leaves the session with no count, so its wakes are taken, and never holds its
// start.
// A function declaration: past an import the loader follows $ only into one.
export function countAtStart($) {
  return inTurn(async () => start($, await $.session.id()))
}

// register.js's session.start, before it lets comeBack run.
export const atPrompt = () => (hasPerson = true)

// The session can be woken: it started, its mod was loaded again, a swap gave it another
// conversation, or its person typed after the limit. Its senders hear that from now on, and if
// messages came that it was not told of, it wakes itself once with one line for all of them. That
// is a prompt of this mod, as Claude Code refuses a message to the own session, and it counts as a
// wake. After Esc Claude Code drops what a mod submits, and the line comes with the person's next prompt.
// At the limit it only says so. It takes its turn in the queue, so that nothing tells of a message twice.
// Without the board nobody can send either, so a failure goes to the debug log.
export function comeBack($, rest = []) {
  return inTurn(async () => {
    if (!(await $.env.get('TMUX_PANE'))) return
    const key = wakeKey(await $.session.id())
    const n = await $.store.get(key)
    if (n >= LIMIT) return void (await ask($, 'full'))
    const { text, ids } = await waits($, rest)
    if (text === undefined) return
    // Claude Code puts the mod's words into a frame
    const one = give(ids, t => t.includes(text), true)
    const done = await $.prompt.submit({ text, wait: false }).catch(() => ({ drop: 'it failed' }))
    if (done.drop !== undefined) return takeBack($, [one])
    await woken($, key, n)
  }).catch(err => unsaid($, err))
}

const NONE = { ids: [] }
// What a look says when there is nothing to do.
const QUIET = { isWaiting: false, isOpen: true }
// One run of the board's `back`: the line for what waits, which counts as told from then on. A notice that
// was told before and is on its way no more, as after a reload, counts as not told.
async function waits($, rest) {
  const { text, ids = [], notices = [] } = JSON.parse(await ask($, 'back', rest))
  const known = [...ids, ...given.flatMap(g => g.ids)]
  notTold($, notices.filter(id => !known.includes(id)))
  return { text, ids }
}

function give(ids, is, isMine = false) {
  const one = { ids, is, isMine }
  given = [...given, one]
  return one
}

function takeBack($, lines) {
  given = given.filter(g => !lines.includes(g))
  notTold($, lines.flatMap(g => g.ids))
}

function unsaid($, err) {
  $.ui.log(`cockpit: messages that wait were not told: ${err?.message}`, { to: 'debug' })
}

// What waits, for the prompt that is on its way in: the line, or none when nothing waits, something
// fails or LINE_MS is over. A line that comes later counts as not told.
async function beside($, pane) {
  let isLate = false
  let timer
  const late = new Promise(done => {
    timer = $.clock.after(LINE_MS, () => {
      isLate = true
      done(NONE)
    })
  })
  const line = pane.then(({ isWaiting }) =>
    isWaiting
      ? inTurn(async () => {
          if (isLate) return NONE
          const got = await waits($, [])
          if (!isLate) return got
          notTold($, got.ids)
          return NONE
        })
      : NONE)
  try {
    return await Promise.race([line, late])
  } catch (err) {
    unsaid($, err)
    return NONE
  } finally {
    timer.cancel()
  }
}

// What the pane says of this session, in one tmux read. It never rejects: nothing waits where tmux does
// not answer, and the next prompt or turn looks again.
async function look($) {
  try {
    const pane = await $.env.get('TMUX_PANE')
    if (!pane) return QUIET
    const r = await $.process.run(['tmux', 'display-message', '-p', '-t', pane, LOOK], { timeoutMs: LOOK_MS })
    if (r.exitCode !== 0) throw new Error('tmux did not answer')
    const [unread, open] = r.stdout.trimEnd().split(' ')
    return { isWaiting: Number(unread) > 0, isOpen: open === '1' }
  } catch (err) {
    unsaid($, err)
    return QUIET
  }
}

// No turn answered the line for these.
function notTold($, ids) {
  if (ids.length > 0) void inTurn(() => ask($, 'untold', ids)).catch(err => unsaid($, err))
}

// A main turn began, from register.js's turn.start hook. Its text is all that ties it to its prompt: "The
// user's text as the turn proceeds with it" (API types, TurnStartInput).
export function turnStarted(e) {
  const at = given.findIndex(g => g.turn === undefined && g.is(e.text))
  if (at < 0) return
  given[at].turn = e.turnId
  // the person's prompts go in the order they were sent, so those before this one begin no turn any more
  if (!given[at].isMine) given = given.filter((g, i) => i >= at || g.ids.length > 0)
}

// A main turn ended, from register.js's turn.complete hook, which does not wait for this. With an answer
// it took the line of the prompt it began with, so the notices in it are read. Every other line counts as
// not told. After an answer a notice that waits is told, so an agent
// that nobody types to hears too. A message is not: its wake may be one that the person refused. A pane
// that doesn't say that it takes wakes was at the limit, or its start failed: that is as a start, which says
// so and tells of all that waits, or finds the count still at the limit.
export function turnEnded($, e) {
  const taken = given.filter(g => g.turn === e.turnId && e.reason === 'answer')
  takeBack($, given.filter(g => g.ids.length > 0 && !taken.includes(g)))
  given = given.filter(g => g.ids.length === 0 && g.turn === undefined).slice(-PLAIN)
  const ids = taken.flatMap(g => g.ids)
  if (ids.length > 0) void inTurn(() => ask($, 'heard', ids)).catch(err => unsaid($, err))
  if (e.reason !== 'answer') return
  if (!hasPerson) return
  void inTurn(() => look($)).then(({ isWaiting, isOpen }) =>
    isOpen ? isWaiting && comeBack($, ['notices']) : comeBack($))
}

// One wake more than `n`. The senders hear of the last one.
async function woken($, key, n) {
  await $.store.set(key, n + 1)
  if (n + 1 >= LIMIT) await ask($, 'full').catch(() => {})
}

// Takes the wake judge gives a reason for, and counts it only once it is queued: a delivery a
// plugin beneath takes, or one held for the person (next rejects), is no wake.
async function wake($, e, next) {
  const key = wakeKey(await $.session.id())
  const n = await $.store.get(key)
  const why = judge(n)
  if (why !== null) return { consumed: why }
  // Two wakes for one message wake once, and so does one the line for all that waited has told. When
  // the board can't say, the wake passes: twice is better than never. The message is told only once
  // its wake is queued: one that Claude Code holds for the person may never come in.
  const id = ONE.exec(e.text)?.[1]
  const { isTold = false } =
    id === undefined ? {} : await ask($, 'seen', [id]).then(JSON.parse).catch(() => ({}))
  if (isTold) return { consumed: SEEN }
  const done = await next(e)
  if (done.consumed !== undefined) return done
  if (id !== undefined) await ask($, 'told', [id]).catch(() => {})
  await woken($, key, n)
  return done
}

// The person sent a prompt, typed at the terminal, through Remote Control or as a Slack ping: a
// count goes back to 0. A session with no count keeps none. A reset that fails keeps the count it
// could not set back and says so in the debug log alone, "the debug log alone, nothing on screen"
// (API types, UiLogSink), as ruled on #1985. The hook's .catch takes a throw of the log call
// itself, and nothing waits for either, so the person's prompt is never held.
async function reset($) {
  try {
    const key = wakeKey(await $.session.id())
    const n = await $.store.get(key)
    if (n !== undefined && n !== 0) await $.store.set(key, 0)
  } catch {
    $.ui.log(NOT_RESET, { to: 'debug' })
  }
}

// A session's count starts at 0 where it has none. One already there stays, as a reload's
// session.start finds the count of the wakes before it, and a rewind's session.load the count of
// the id it binds again.
async function start($, id) {
  const key = wakeKey(id)
  if ((await $.store.get(key)) === undefined) await $.store.set(key, 0)
}
