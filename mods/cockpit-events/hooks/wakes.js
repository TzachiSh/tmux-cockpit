// The receiving half of the wake limit (#1583, epic #1573): this session holds the cockpit wakes
// other sessions send it to LIMIT since its person last typed (docs/mod.md, "Wake limit"). It also
// tells the board what its senders hear: that it takes wakes, that it is at its limit, and which
// messages it was told (#3406). Each is one run of cockpit-msg (message.js).
//
// A wake is a delivery to the main conversation whose origin says the cockpit-events mod of
// another session sent it. The count is one $.store key, wakeKey(the session's id), which only
// this session writes. It is made at 0 when the session starts or a swap binds its id, and removed
// when it ends. A prompt the person sends, typed at the terminal, through Remote Control or as a
// Slack ping, sets it back to 0, and a wake that finds no count is taken.
import { sessionHex } from './map.js'
import { ask, wakeUp } from './message.js'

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
const ONE = /(?:: message read |\(message )([0-9a-f]{32})\)?\s*(?:<\/cross-session-message>\s*)?$/
// What the board's line for all notices takes the place of in a notice's wake.
const NOTICE = /Cockpit, not the user: .* \(message [0-9a-f]{32}\)/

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
// The board is asked again after the person's next prompt: Claude Code drops what a mod submits after
// Esc until then, the pane has no address that senders can wake yet, or the board gave no answer.
let isOwed = false
// The file the SessionEnd hook leaves the wakes in when this session is closed with messages it did not
// read, as the board named it. It is there only then.
let closing
// The notices whose line is queued here. They are read once a turn answered (noticesRead). A reload
// starts an empty list, and the board names them again.
let shown = []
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
  // any-of" (API types, Matcher). It enters at once: the reset joins the queue and nothing waits
  // for it, as turn.complete does not wait for its push, so a wake that holds the queue never
  // holds the person's prompt. What waited for the person is told once their prompt is in.
  on('prompt.submit',
    { origin: PERSON },
    async ($, e, next) => {
      const freed = inTurn(() => reset($))
      const done = await next(e)
      void freed.then(is => (is ? comeBack($) : undefined)).catch(() => {})
      return done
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
  // Closed for good, it wakes the agents whose messages it did not read: their notices are stored
  // by now, as this event comes "after its SessionEnd settings hooks" (API types), so a wake that
  // the bound cuts off loses nothing but the wake.
  on('session.end', async ($, e, next) => {
    await Promise.all([inTurn(() => $.store.delete(wakeKey(e.sessionId))), wakeWriters($)])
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

// The session can be woken: it started, its mod was loaded again, a swap gave it another
// conversation, or its person typed after the limit. Its senders hear that from now on, and if
// messages came that it was not told of, it wakes itself once with one line for all of them. That
// is a prompt of this mod, as Claude Code refuses a message to the own session, and it counts as a
// wake. The board waits for the SessionStart hook, which may run after this, so nothing here holds
// the queue or a start. At the limit it only says so. Without the board nobody can send either, so
// a failure goes to the debug log.
export async function comeBack($) {
  try {
    if (!(await $.env.get('TMUX_PANE'))) return
    if ((await $.store.get(wakeKey(await $.session.id()))) >= LIMIT) return void (await ask($, 'full'))
    const { text, ids, notices = [], isEarly = false, closing: file } = JSON.parse(await ask($, 'back'))
    isOwed = isEarly
    closing = file
    if (text === undefined) return void shown.push(...notices)
    const done = await $.prompt.submit({ text, wait: false })
    if (done.drop !== undefined) return void (isOwed = true)
    await inTurn(() => toldAll($, ids))
    shown.push(...notices)
  } catch (err) {
    isOwed = true
    $.ui.log(`cockpit: messages that wait were not told: ${err?.message}`, { to: 'debug' })
  }
}

// A main turn ended, from register.js's turn.complete hook. One that was stopped or failed may not have
// taken what was queued, so only an answer makes the notices read. Until then a new process hears of
// them again. Nothing waits for it, and after a failure the board still shows them.
export function noticesRead($, e) {
  if (e.reason !== 'answer' || shown.length === 0) return
  const ids = shown
  shown = []
  void inTurn(() => ask($, 'heard', ids)).catch(() => {})
}

// No file means that no agent is to hear of this end, and it costs no program.
async function wakeWriters($) {
  if (closing === undefined) return
  const wakes = await $.fs.read(closing).then(JSON.parse).catch(() => [])
  await Promise.all(wakes.map(({ to, text }) => wakeUp($, to, text)))
}

// The line for the messages `ids` is in: each of them is told, and it counts as one wake.
async function toldAll($, ids) {
  await ask($, 'told', ids)
  const key = wakeKey(await $.session.id())
  await woken($, key, await $.store.get(key))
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
  const { isTold = false, text, ids = [id] } =
    id === undefined ? {} : await ask($, 'seen', [id]).then(JSON.parse).catch(() => ({}))
  if (isTold) return { consumed: SEEN }
  // Agents that close together wake their writer once: the first wake says what all notices say.
  const done = await next(text === undefined ? e : { ...e, text: e.text.replace(NOTICE, () => text) })
  if (done.consumed !== undefined) return done
  if (id !== undefined) await ask($, 'told', ids).catch(() => {})
  if (text !== undefined) shown.push(...ids)
  await woken($, key, n)
  return done
}

// The person sent a prompt, typed at the terminal, through Remote Control or as a Slack ping: a
// count goes back to 0. A session with no count keeps none. A reset that fails keeps the count it
// could not set back and says so in the debug log alone, "the debug log alone, nothing on screen"
// (API types, UiLogSink), as ruled on #1985. The hook's .catch takes a throw of the log call
// itself, and nothing waits for either, so the person's prompt is never held. Answers whether
// something may have waited for the person: the count was at its limit, or the board is to be asked again.
async function reset($) {
  try {
    const key = wakeKey(await $.session.id())
    const n = await $.store.get(key)
    if (n !== undefined && n !== 0) await $.store.set(key, 0)
    return n >= LIMIT || isOwed
  } catch {
    $.ui.log(NOT_RESET, { to: 'debug' })
    return false
  }
}

// A session's count starts at 0 where it has none. One already there stays, as a reload's
// session.start finds the count of the wakes before it, and a rewind's session.load the count of
// the id it binds again.
async function start($, id) {
  const key = wakeKey(id)
  if ((await $.store.get(key)) === undefined) await $.store.set(key, 0)
}
