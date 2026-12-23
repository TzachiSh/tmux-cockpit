// The Claude mod adapter of tmux-cockpit (docs/mod.md). It reports what the settings
// hooks cannot: a main turn that ended interrupted or on an API error, and a main turn's
// answer, which ends an ask the person left with Esc. It hands one agent-event line to
// scripts/cockpit-event and never waits for it. It also holds the receiving half of the wake
// limit (wakes.js, #1583) and the send tool, which wakes another session (send.js, #1583). The
// account mod sends the pane's model requests on the account the cockpit bills it to (account.js,
// #1817), and the draft mark tells auto mode whether the person has text in the prompt box
// (draft.js, #2673).
import { account, accountStart, accountTurn } from './account.js'
import { draft, draftStart } from './draft.js'
import { toEvent } from './map.js'
import { send, sendTool } from './send.js'
import { countAtStart, wakes } from './wakes.js'

// The repo's scripts, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const SCRIPTS = '/../../scripts/'
const MSG = SCRIPTS + 'cockpit-msg'

// turn.start and turn.complete keep no state of their own: the line depends only on the event
// itself. A main turn's start lifts a done pane to running: a prompt queued while the last turn
// ran had its UserPromptSubmit at Enter, before that turn's Stop wrote done (#2799). The account
// mod's mark for a main turn's end lands before the end goes on (account.js, accountTurn), which
// says its own failures. The wake limit's other hooks, and its queue, are wakes.js's, and the send
// tool's tool.run hook is send.js's.
export const register = on => {
  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined) {
      await accountTurn($, e)
      await push($, 'turn.complete', e).catch(() => {})
    }
    return next(e)
  })
  // map.js gives a subagent's start no line, so this hook needs no test of its own.
  on('turn.start', async ($, e, next) => {
    await push($, 'turn.start', e).catch(() => {})
    return next(e)
  })
  // The mod's one session.start hook: a second one with no matcher is refused at load, "a repeat
  // throws" (API types, On). The session's wake count starts in the queue and nothing waits for it
  // (wakes.js). The send tool is registered before the start goes on, as the API types'
  // example does, so it is listed by turn one (send.js). The account mod forgets the pane's engine
  // requests and marks nothing (account.js). The draft mark starts as the box stands, and nothing
  // waits for it, as its write may take up to a run's bound; it says no failure (draft.js).
  on('session.start', async ($, e, next) => {
    void countAtStart($)
    void draftStart($).catch(() => {})
    await sendTool($, MSG)
    await accountStart($)
    return next(e)
  })
  account(on)
  draft(on)
  wakes(on)
  send(on, MSG)
}

// Nothing runs outside tmux. The pane is read per event: no session.start follows /clear.
async function push($, name, e) {
  const pane = await $.env.get('TMUX_PANE')
  if (!pane) return
  const session = await $.session.id()
  const at = new Date().toISOString()
  const line = toEvent(name, e, { pane, session, at })
  if (line === null) return
  const stdin = JSON.stringify(line) + '\n'
  const core = $.plugin.root + SCRIPTS + 'cockpit-event'
  void $.process.run([core], { stdin, timeoutMs: 1500 }).catch(() => {})
}
