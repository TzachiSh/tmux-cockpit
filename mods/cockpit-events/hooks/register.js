// The Claude mod adapter of tmux-cockpit (docs/mod.md). It reports what the settings
// hooks cannot: a main turn's start, a main turn that ended interrupted or on an API error,
// and a main turn's answer, which ends an ask the person left with Esc. It hands each one
// agent-event line to scripts/cockpit-event, one after another, and waits only for a start's.
// It also holds the receiving half of the wake limit (wakes.js, #1583) and the send tool, which
// wakes another session (send.js, #1583). The account mod sends the pane's model requests on the
// account the cockpit bills it to (account.js, #1817), and the draft mark tells auto mode whether
// the pane holds text of the person's that a restart would lose, typed or queued (draft.js,
// #2673, #2806).
import { account, accountStart, accountTurn } from './account.js'
import { draft, draftEnd, draftStart, draftTurn, draftWait } from './draft.js'
import { toEvent } from './map.js'
import { send, sendTool } from './send.js'
import { countAtStart, wakes } from './wakes.js'

// The repo's scripts, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const SCRIPTS = '/../../scripts/'
const MSG = SCRIPTS + 'cockpit-msg'

// A line depends only on its event. A main turn's start lifts the pane to running: a prompt
// queued while the last turn ran had its UserPromptSubmit at Enter, before that turn's Stop wrote
// done (#2799). Its hook waits for its run, so the state is written before the turn's first model
// call. The account
// mod's mark for a main turn's end lands before the end goes on (account.js, accountTurn), which
// says its own failures. The wake limit's other hooks, and its queue, are wakes.js's, and the send
// tool's tool.run hook is send.js's. A main turn's start, with its text, and end also go to the
// draft mark's count of queued prompts (draft.js): draftTurn as the start's line is pushed, with
// that line's run, so its 0 lands only once the line wrote running, draftEnd before the end's
// account mark, and draftWait once the end's hooks beneath it ran.
export const register = on => {
  on('turn.complete', async ($, e, next) => {
    const seen = e.agentId === undefined ? draftEnd() : null
    if (e.agentId === undefined) {
      await accountTurn($, e)
      await push($, 'turn.complete', e).catch(() => {})
    }
    const r = await next(e)
    draftWait($, seen)
    return r
  })
  // map.js gives a subagent's start no line, so the push needs no test of its own.
  on('turn.start', async ($, e, next) => {
    const ran = push($, 'turn.start', e).then(p => p.ran).then(() => true, () => false)
    if (e.agentId === undefined) draftTurn($, e.text, ran)
    await ran
    return next(e)
  })
  // The mod's one session.start hook: a second one with no matcher is refused at load, "a repeat
  // throws" (API types, On). The session's wake count starts in the queue and nothing waits for it
  // (wakes.js). The send tool is registered before the start goes on, as the API types'
  // example does, so it is listed by turn one (send.js). The account mod forgets the pane's engine
  // requests and marks nothing (account.js). The draft mark starts as the box stands, and nothing
  // waits for it, as its write may take up to a run's bound; it never rejects, and says its own
  // failures (draft.js).
  on('session.start', async ($, e, next) => {
    void countAtStart($)
    void draftStart($)
    await sendTool($, MSG)
    await accountStart($)
    return next(e)
  })
  account(on)
  draft(on)
  wakes(on)
  send(on, MSG)
}

// The core's runs, one after another: each line changes the pane's state, so a turn's end must
// not land before its start, nor a start before the end of the turn before it (#2799).
let runs = Promise.resolve()

// Nothing runs outside tmux. The pane is read per event: no session.start follows /clear.
// Resolves once the line is queued, with `ran`, which resolves once its run ended either way.
async function push($, name, e) {
  const pane = await $.env.get('TMUX_PANE')
  if (!pane) return { ran: undefined }
  const session = await $.session.id()
  const at = new Date().toISOString()
  const line = toEvent(name, e, { pane, session, at })
  if (line === null) return { ran: undefined }
  const stdin = JSON.stringify(line) + '\n'
  const core = $.plugin.root + SCRIPTS + 'cockpit-event'
  runs = runs.then(() => $.process.run([core], { stdin, timeoutMs: 1500 })).then(
    () => {},
    () => {},
  )
  return { ran: runs }
}
