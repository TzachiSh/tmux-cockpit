// The draft mark (#2673): whether the pane holds text of the person's that a restart would lose,
// typed in the main prompt box or sent while a turn ran and queued (#2806), for auto mode's
// switch, which restarts a pane only while the mark reads 0 for the claude the pane runs
// (tui/src/data.rs, when_no_draft; docs/mod.md). Claude Code's settings hooks and status line give
// no unsent text; a mod's prompt.edit and prompt.change do, and the built-in guard passes over
// neither (Claude Code's docs, "Know which hooks of a user's mod don't run"). Never the text.
//
// Each write is agent-state's `account-mod <pane> draft 0|1|-`, which writes `0 <pid>:<start>` or
// `1 <pid>:<start>` for the claude this mod runs in, named by the CLAUDE_PID that
// $.process.hookEnv() gives, as account.js's loaded mark is, and asks the launch gate first
// (#2797). Under a claude -p that a turn's Bash runs, which inherits TMUX_PANE and loads this mod
// too, it writes nothing and exits 3: the mod then writes no more draft marks.
//
// The mark follows the box: at the session's start the box as it stands ($.prompt.read(), as a
// start also comes at an enable or a reload), each edit's box, and each change but a clear. A
// clear is Claude Code's one kind for a box emptied by "a submit took the draft, a clear, a stash"
// (API types, PromptChangeOrigin), so it keeps the mark. A prompt the person sent writes the box
// as it stands once prompt.submit's hooks beneath ran, the UserPromptSubmit settings hooks among
// them, so the pane reads running by then, and text typed while they ran still reads 1. A clear
// or a stash with no send keeps 1 until the next edit. An unload of this plugin unsets the mark,
// as no mod writes it after.
//
// A prompt the person sends while a turn runs (prompt.submit with a turnId) waits in Claude
// Code's queue: it goes into the running turn, or starts a turn of its own once that one ends,
// a moment after the turn's Stop wrote done (#2806). The mark counts such prompts and reads 1
// while one is counted, whatever the box holds. A main turn's start takes one off. A main
// turn's end with one counted waits SETTLE_MS for the turn it starts. With no main turn started
// by then the count goes, as one that went into the turn starts no turn and no row of the mods
// API tells it from a notification that went in (the API types, PromptAttachmentOrigin, name both
// the engine's). Once that 0 is written, the Stop's auto run, which found the 1 and left the pane,
// is asked for (letGo). A prompt sent with no turn running empties the count, as the queue goes
// out by itself.

// The cockpit's state verbs, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const STATE = '/../../scripts/agent-state'
// How long one write may take, as the account mod's runs (account.js, RUN_MS).
const RUN_MS = 1500
// agent-state account-mod's exit under a nested claude, which marks nothing (#2797).
const NESTED = 3
// How long a main turn's end waits for the turn a counted prompt starts: in Claude Code's logs a
// queued prompt's turn started 0.04 to 2.82 s after the Stop before it (#2806).
const SETTLE_MS = 5000

// What the pane's mark was last written as: true for 1, false for 0, undefined before a write or
// after one that failed twice and was the last asked for, so the next edit writes again.
let typed
// The person's prompts sent while a turn ran and not yet started or let go (above).
let waiting = 0
// The main turns started: a turn end's wait lets the count go only if none started during it.
let starts = 0
// The writes, one at a time in the order the edits came, so a late 1 never lands after a 0.
let queue = Promise.resolve()
// This claude is a nested one: agent-state answered 3, and no more draft mark is written.
let nested = false
// How many edits, changes but a clear, unloads and changes of the count the hooks have marked: a
// box read that one came during is older than that mark, and writes nothing. A clear marks
// nothing, so a read that it came during still writes the box it read.
let edits = 0

// mark: the mark for a box that holds text (has) or not, 1 also while a prompt is counted, queued
// when it differs from the last one written.
export function mark($, has) {
  const v = has || waiting > 0
  if (nested || typed === v) return queue
  typed = v
  queue = queue.then(() => write($, v ? '1' : '0'))
  return queue
}

// write: the verb run for value v (0, 1 or - to unset), tried once more at once when it fails: one
// paste is one edit, and no edit may follow to try it again.
async function write($, v) {
  if (await run($, v)) return
  if (await run($, v)) return
  if (v !== '-' && typed === (v === '1')) typed = undefined
}

// run: one run of agent-state's account-mod draft, true when it wrote, had nothing to write, or
// answered as a nested claude's. Outside tmux there is no pane to mark. Its CLAUDE_PID names this
// claude: an env value is "set over the host process's own environment" (API types,
// ProcessRunInit), so it replaces one this claude inherited.
async function run($, v) {
  if (nested) return true
  try {
    const pane = await $.env.get('TMUX_PANE')
    if (!pane) return true
    const env = { CLAUDE_PID: (await $.process.hookEnv()).CLAUDE_PID ?? '' }
    const argv = [$.plugin.root + STATE, 'account-mod', pane, 'draft', v]
    const r = await $.process.run(argv, { env, timeoutMs: RUN_MS })
    if (r.exitCode === NESTED) nested = true
    return r.exitCode === 0 || nested
  } catch {
    return false
  }
}

// draftStart: the session's start: the box as it stands, written whatever was written before, as
// the pane may hold a mark of another claude, and agent-state asked again whether this claude is a
// nested one. register.js's session.start hook starts it and waits for none of it.
export async function draftStart($) {
  typed = undefined
  nested = false
  waiting = 0
  await markRead($)
}

// recount: the count set to n and the box read again for the mark, through markRead, so a read
// already running, which saw the count before, writes nothing. Resolves once that write ran.
function recount($, n) {
  if (n === waiting) return Promise.resolve()
  waiting = n
  edits += 1
  return markRead($)
}

// draftTurn: a main turn's start, from register.js's turn.start hook: one counted prompt fewer.
export function draftTurn($) {
  starts += 1
  if (waiting > 0) void recount($, waiting - 1)
}

// draftDone: a main turn's end, from register.js's turn.complete hook: with a prompt counted, the
// count goes once SETTLE_MS pass with no main turn started (above). A wait the host refuses
// leaves the count to the next start, end or idle prompt.
export function draftDone($) {
  if (waiting === 0) return
  const seen = starts
  try {
    $.clock.after(SETTLE_MS, () => {
      if (starts === seen && waiting > 0) void letGo($)
    })
  } catch {}
}

// letGo: the count let go at a turn end's wait. The Stop's auto run found the mark at 1 and left
// the pane, and nothing runs auto mode again until the next turn ends, so once the 0 is written,
// and only if the mark is 0, it asks for that run: agent-state's request auto, the Stop's own
// account-auto behind the pane's done or error in its one tmux call (tui/src/panestate.rs,
// auto_part), from a run-shell of tmux's, outside this claude, which the restart ends.
async function letGo($) {
  await recount($, 0)
  if (nested || typed !== false) return
  try {
    const pane = await $.env.get('TMUX_PANE')
    if (!pane) return
    await $.process.run([$.plugin.root + STATE, 'request', 'auto', pane], { timeoutMs: RUN_MS })
  } catch {}
}

// markRead: the box as $.prompt.read() gives it, marked unless an edit, a change but a clear, or
// an unload came while the read ran: that one marked a newer box, which this read would write over.
async function markRead($) {
  const seen = edits
  const has = (await $.prompt.read()).text !== ''
  if (edits === seen) await mark($, has)
}

// draft: the hooks. prompt.edit carries the person's each edit; the box after it is what next(e)
// resolves to. prompt.change carries what no edit did, and a clear keeps the mark (above).
// prompt.submit is the person's own, typed at this terminal (origin composer): once the hooks
// beneath it ran, it writes the box as it stands then (markRead); a prompt a hook dropped writes
// nothing. One sent with a turnId is counted before it goes down, as its turn may start before
// next(e) resolves, and one sent with none empties the count (above). The unload counts as a
// mark, so a read still running writes no 0 after its "-", and its write waits, inside the end's
// bound, as the process may go on without this plugin. None but the unload waits for its write.
export function draft(on) {
  on('prompt.edit', async ($, e, next) => {
    const box = await next(e)
    edits += 1
    void mark($, box.text !== '')
    return box
  })
  on('prompt.change', ($, e, next) => {
    if (e.origin.kind !== 'clear') {
      edits += 1
      void mark($, e.text !== '')
    }
    return next(e)
  })
  on('prompt.submit', { origin: { kind: 'composer' } }, async ($, e, next) => {
    const queued = e.turnId !== undefined
    if (queued) waiting += 1
    const r = await next(e)
    if (r.drop !== undefined) {
      if (queued) void recount($, Math.max(waiting - 1, 0))
      return r
    }
    if (queued || waiting > 0) {
      if (!queued) waiting = 0
      edits += 1
    }
    void markRead($)
    return r
  })
  on('session.end', { reason: 'unload' }, async ($, e, next) => {
    typed = undefined
    waiting = 0
    edits += 1
    queue = queue.then(() => write($, '-'))
    await queue
    return next(e)
  })
}
