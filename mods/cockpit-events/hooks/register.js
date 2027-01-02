// The Claude mod adapter of tmux-cockpit (docs/mod.md). It reports what the settings
// hooks cannot: a prompt typed in the terminal, a main turn's start, a main turn that ended interrupted or on an API error,
// and a main turn's answer, which ends an ask the person left with Esc. It hands each one
// agent-event line to scripts/cockpit-event, one after another, and waits only for a start's.
// It also holds the receiving half of the wake limit (wakes.js, #1583) and the message tool, with
// which the agents write to each other (message.js, #3406). The account mod sends the pane's model requests on the
// account the cockpit bills it to (account.js, #1817), and the draft mark tells auto mode whether
// the pane holds text of the person's that a restart would lose, typed or queued (draft.js,
// #2673, #2806).
import { account, accountStart, accountTurn } from './account.js'
import { draft, draftEnd, draftStart, draftTurn, draftWait } from './draft.js'
import { toEvent } from './map.js'
import { message, messageTool } from './message.js'
import { atPrompt, comeBack, countAtStart, turnEnded, turnStarted, wakes } from './wakes.js'

// The repo's scripts, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const SCRIPTS = '/../../scripts/'
// What a main turn's start says when its line was never queued or its run failed twice: the pane
// still reads done, so m or auto mode may restart this claude while it works. Through $.ui.log, a
// line "drawn like a system line" (API types, 2.1.339), on the transcript once, then in the
// debug log until a start's line runs again, as draft.js says a failed write. A fixed text, so no
// redact.
const NOT_RUNNING = 'cockpit: the turn.start line did not run, so the pane may read done while this turn runs'

// A line depends only on its event. A main turn's start lifts the pane to running: a prompt
// queued while the last turn ran had its UserPromptSubmit at Enter, before that turn's Stop wrote
// done (#2799). Its hook waits for its run, so the state is written before the turn's first model
// call, and a start whose line did not run says so (NOT_RUNNING). The account mod's mark for a
// main turn's end lands before the end goes on (account.js, accountTurn), which says its own
// failures. The wake limit's other hooks, and its queue, are wakes.js's, and the message tool's
// tool.run hook is message.js's. A main turn's start, with its text, and end also go to the draft
// mark's count of queued prompts (draft.js): draftTurn as the start's line is pushed, with that
// line's run, so its 0 lands only once the line wrote running, draftEnd before the end's account
// mark, and draftWait once the end's hooks beneath it ran.
export const register = on => {
  on('turn.complete', async ($, e, next) => {
    const seen = e.agentId === undefined ? draftEnd() : null
    if (e.agentId === undefined) {
      await accountTurn($, e)
      await push($, 'turn.complete', e).catch(() => {})
      turnEnded($, e)
    }
    const r = await next(e)
    draftWait($, seen)
    return r
  })
  // map.js gives a subagent's start no line, so the push needs no agentId test of its own. The
  // draft count's start is the main turn's alone (draftTurn).
  on('turn.start', async ($, e, next) => {
    if (e.agentId === undefined) turnStarted(e)
    const out = push($, 'turn.start', e).then(p => p.ran, () => false)
    if (e.agentId === undefined) draftTurn($, e.text, out.then(r => r !== false))
    const ran = await out
    if (ran === false) {
      $.ui.log(NOT_RUNNING, { to: warned ? 'debug' : 'transcript' })
      warned = true
    }
    if (ran === true) warned = false
    return next(e)
  })
  // The line goes out as the prompt does, ahead of its turn's start, and the prompt never waits for it.
  on('prompt.submit', { origin: { kind: 'composer' } }, ($, e, next) => {
    void push($, 'prompt.submit', e).catch(() => {})
    return next(e)
  })
  // The mod's one session.start hook: a second one with no matcher is refused at load, "a repeat
  // throws" (API types, On). The session's wake count starts in the queue and nothing waits for it
  // (wakes.js), nor for the messages that came meanwhile, which only a session with a person at its
  // prompt asks for. The message tool is registered before the start goes on, as the API types'
  // example does, so it is listed by turn one (message.js). The account mod forgets the pane's engine
  // requests and marks nothing (account.js). The draft mark starts as the box stands, and nothing
  // waits for it, as its write may take up to a run's bound; it never rejects, and says its own
  // failures (draft.js).
  on('session.start', async ($, e, next) => {
    const counted = countAtStart($)
    if (e.isInteractive) {
      atPrompt()
      void counted.then(() => comeBack($)).catch(() => {})
    }
    void draftStart($)
    await messageTool($)
    await accountStart($)
    return next(e)
  })
  account(on)
  draft(on)
  wakes(on)
  message(on)
}

// The core's runs, one after another: each line changes the pane's state, so a turn's end must
// not land before its start, nor a start before the end of the turn before it (#2799).
let runs = Promise.resolve()
// NOT_RUNNING was said on the transcript since the last start whose line ran.
let warned = false

// Nothing runs outside tmux. The pane is read per event: no session.start follows /clear.
// Resolves once the line is queued, with `ran`, which resolves once its run ended: true when
// $.process.run fulfilled, false when it rejected (killed at its bound, not started or refused),
// undefined when no line goes out. The core always exits 0 (scripts/cockpit-event), so only a
// rejection fails, and the chain swallows it for the next line. A turn.start run that rejects is
// tried once more at once, as a loaded box, where a run misses its bound, is when a lost start
// lets the pane read done: its hook waits for the run, so the second try still lands before the
// turn runs. The other lines get one try: nothing waits for them, and the settings hooks write
// outside this queue, so a late second try could write over a newer state.
async function push($, name, e) {
  const pane = await $.env.get('TMUX_PANE')
  if (!pane) return { ran: undefined }
  const session = await $.session.id()
  const at = new Date().toISOString()
  const line = toEvent(name, e, { pane, session, at })
  if (line === null) return { ran: undefined }
  const stdin = JSON.stringify(line) + '\n'
  const core = $.plugin.root + SCRIPTS + 'cockpit-event'
  const run = () => $.process.run([core], { stdin, timeoutMs: 1500 })
  const tries = name === 'turn.start' ? () => run().catch(run) : run
  runs = runs.then(tries).then(
    () => true,
    () => false,
  )
  return { ran: runs }
}
