// The Claude mod adapter of tmux-cockpit (docs/mod.md). It reports what the settings
// hooks cannot: a main turn that ended interrupted or on an API error, and a main turn's
// answer, which ends an ask the person left with Esc. It hands one agent-event line to
// scripts/cockpit-event and never waits for it. It also holds the receiving half of the wake
// limit (wakes.js, #1583) and the send tool, which wakes another session (send.js, #1583).
import { toEvent } from './map.js'
import { send } from './send.js'
import { wakes } from './wakes.js'

// The repo's scripts, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const SCRIPTS = '/../../scripts/'

// turn.complete keeps no state: the line depends only on the event itself. The wake limit's
// hooks, and its queue, are wakes.js's, and the send tool's hooks are send.js's.
export const register = on => {
  on('turn.complete', async ($, e, next) => {
    if (e.agentId === undefined) await push($, e).catch(() => {})
    return next(e)
  })
  wakes(on)
  send(on, SCRIPTS + 'cockpit-msg')
}

// Nothing runs outside tmux. The pane is read per event: no session.start follows /clear.
async function push($, e) {
  const pane = await $.env.get('TMUX_PANE')
  if (!pane) return
  const session = await $.session.id()
  const at = new Date().toISOString()
  const line = toEvent('turn.complete', e, { pane, session, at })
  if (line === null) return
  const stdin = JSON.stringify(line) + '\n'
  const core = $.plugin.root + SCRIPTS + 'cockpit-event'
  void $.process.run([core], { stdin, timeoutMs: 1500 }).catch(() => {})
}
