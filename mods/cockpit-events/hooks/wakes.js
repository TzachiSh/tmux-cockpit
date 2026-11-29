// The receiving half of the wake limit (#1583, epic #1573): this session holds the cockpit wakes
// other sessions send it to LIMIT since its person last typed (docs/mod.md, "Wake limit").
//
// A wake is a delivery to the main conversation whose origin says the cockpit-events mod of
// another session sent it. The count is one $.store key, wakeKey(the session's id), which only
// this session writes. A prompt the person types sets it back to 0.
import { sessionHex } from './map.js'

const LIMIT = 3
// The words a taken wake is logged with (session.receive's `consumed`).
const limitText = n => `woken ${n} times since its person last typed (limit ${LIMIT})`
const NOT_A_COUNT = 'the wake count in the store is not a count'
const UNREAD = 'the wake count could not be read'

// The session's key: wakes/ and its id as 32 hex digits, the form `cockpit-tui msg who` prints.
const wakeKey = id => 'wakes/' + sessionHex(id)

// A claimed delivery is a wake when it is for the main conversation (no agentId) and did not
// come through the agent-team mailbox, whose origin names a teammate.
const counted = e => e.agentId === undefined && !('teammate' in e.origin)

// One read of the count and the write after it at a time, so two wakes at once cannot both read
// 2. A module variable: a reload starts a new queue.
let queue = Promise.resolve()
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
    // runs twice: a $.store.set that fails then leaves the wake queued and not counted.
    .catch(($, e, next) => (next.called ? next(e) : { consumed: UNREAD }))
  // A prompt the person typed. It enters at once: the reset joins the queue and nothing waits
  // for it, as turn.complete does not wait for its push, so a wake that holds the queue never
  // holds the person's prompt.
  on('prompt.submit', { origin: { kind: 'composer' } }, async ($, e, next) => {
    void inTurn(() => reset($)).catch(() => {})
    return next(e)
  })
}

// Takes the wake at LIMIT, and counts it only once it is queued: a delivery a plugin beneath
// takes, or one held for the person (next rejects), is no wake.
async function wake($, e, next) {
  const key = wakeKey(await $.session.id())
  const n = (await $.store.get(key)) ?? 0
  if (!Number.isInteger(n) || n < 0) return { consumed: NOT_A_COUNT }
  if (n >= LIMIT) return { consumed: limitText(n) }
  // A wake that waited in the queue past its hook's budget was answered by the .catch, and the
  // engine went on without it. next.signal "Aborts when the call this dispatch belongs to is
  // abandoned: the user interrupted, a hook above settled first, or this hook ran out of budget"
  // (API types, Next), so a wake whose signal aborted never calls next (#1680).
  if (next.signal.aborted) return { consumed: UNREAD }
  const done = await next(e)
  if (done.consumed === undefined) await $.store.set(key, n + 1)
  return done
}

// The person typed: a count goes back to 0. A session with no count keeps none.
async function reset($) {
  const key = wakeKey(await $.session.id())
  const n = await $.store.get(key)
  if (n !== undefined && n !== 0) await $.store.set(key, 0)
}
