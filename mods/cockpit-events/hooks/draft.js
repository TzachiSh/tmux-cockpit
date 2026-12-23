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
// Code's queue: it goes into the running turn, or starts a turn of its own once that one ends, a
// moment after the turn's Stop hooks ran (#2806). One sent with no turn running while a counted one
// waits may queue behind it too. The mark counts such prompts by their text, held in memory alone,
// never written, logged or kept, and reads 1 while one is counted, whatever the box holds, written
// before the prompt goes down. A main turn's start whose text is a counted one's takes that one
// off: a notification's or a peer's turn takes none. A main turn's end with one counted notes the
// starts, and once its hooks beneath it ran waits SETTLE_MS for the turn the prompt starts. With no
// main turn started by then the count goes: one that went into the turn starts no turn, and no
// row of the mods API tells it from a notification that went in (the API types,
// PromptAttachmentOrigin, name both the engine's). A wait that ends with a compaction of the main
// conversation running, or after one ended or a prompt was counted during it, waits once more, as
// a queued /compact starts no model turn and a prompt sent at idle starts its own a moment later.
// Once that 0 is written, the Stop's auto run, which found the 1 and left the pane, is
// asked for (letGo).

// The cockpit's state verbs, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const STATE = '/../../scripts/agent-state'
// How long one write may take, as the account mod's runs (account.js, RUN_MS).
const RUN_MS = 1500
// agent-state account-mod's exit under a nested claude, which marks nothing (#2797).
const NESTED = 3
// How long a main turn's end waits, once its hooks beneath ran, for the turn a counted prompt
// starts: in Claude Code's logs the queue went out after the Stop hooks, a queued prompt's turn
// 0.04 to 2.82 s after them (#2806). The mod sees no event once the Stop hooks end, as the
// built-in guard passes over a user's mod's classic.Stop hook (docs/mod.md, Wake limit), so the
// wait may start before them: twice the slowest of 119,047 Stop hook runs in Claude Code's logs
// on 2026-12-23, 5.02 s (11 over 4 s, 6 over 5 s, the 99.9th percentile 1.63 s).
const SETTLE_MS = 10000
// What letGo says when it could not end its count or ask for the auto run, once on the transcript
// and then in the debug log alone, as account.js says a mark it could not write.
const NO_LET_GO = pane =>
  `cockpit: auto mode was not asked to move ${pane} after its queued prompt went: ` +
  "the draft mark's write or agent-state request auto failed"

// What the pane's mark was last written as: true for 1, false for 0, undefined before a write or
// after one that failed twice and was the last asked for, so the next edit writes again.
let typed
// The texts of the person's prompts counted (above), oldest first.
let waiting = []
// The main turns started: a turn end's wait lets the count go only if none started during it.
let starts = 0
// Compactions of the main conversation running, and those ended, for a wait to see one it spanned.
let compacting = 0
let compacted = 0
// The prompts counted so far, for a wait to see one counted during it.
let sent = 0
// An unload came: a let-go whose write it stopped says nothing.
let unloaded = false
// The writes, one at a time in the order the edits came, so a late 1 never lands after a 0.
let queue = Promise.resolve()
// This claude is a nested one: agent-state answered 3, and no more draft mark is written.
let nested = false
// How many edits, changes but a clear, unloads and changes of the count the hooks have marked: a
// box read that one came during is older than that mark, and writes nothing. A clear marks
// nothing, so a read that it came during still writes the box it read.
let edits = 0
// letGo's failure was said on the transcript, and goes to the debug log until one succeeds or the
// session starts again.
let failed = false

// mark: the mark for a box that holds text (has) or not, 1 also while a prompt is counted, queued
// when it differs from the last one written.
export function mark($, has) {
  const v = has || waiting.length > 0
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
  waiting = []
  failed = false
  unloaded = false
  await markRead($)
}

// recount: the count set to list and the box read again for the mark, through markRead, so a read
// already running, which saw the count before, writes nothing. Resolves once that write ran.
function recount($, list) {
  const was = waiting.length
  waiting = list
  if (list.length === was) return Promise.resolve()
  edits += 1
  return markRead($)
}

// without: list with its first text equal to t taken out, or list itself when none is.
function without(list, t) {
  const i = list.indexOf(t)
  return i < 0 ? list : [...list.slice(0, i), ...list.slice(i + 1)]
}

// draftTurn: a main turn's start, from register.js's turn.start hook, with the text it proceeds
// with: the counted prompt of that text off (above).
export function draftTurn($, text) {
  starts += 1
  const rest = without(waiting, text)
  if (rest !== waiting) void recount($, rest)
}

// draftEnd: a main turn's end, from register.js's turn.complete hook before the hooks beneath it:
// the starts so far while a prompt is counted, for draftWait, else null.
export function draftEnd() {
  return waiting.length > 0 ? starts : null
}

// draftWait: the same end once the hooks beneath it ran: the wait for the starts draftEnd noted.
export function draftWait($, seen) {
  if (seen !== null) wait($, seen)
}

// wait: SETTLE_MS, then the count let go if no main turn started since seen and a prompt is still
// counted. With a main compaction running then, or one ended or a prompt counted during it, it
// waits once more (above).
function wait($, seen) {
  const ended = compacted
  const counted = sent
  $.clock.after(SETTLE_MS, () => {
    if (starts !== seen || waiting.length === 0) return
    if (compacting > 0) return wait($, seen)
    if (compacted !== ended) return wait($, seen)
    if (sent !== counted) return wait($, seen)
    void letGo($)
  })
}

// letGo: the count let go at a turn end's wait. The Stop's auto run found the mark at 1 and left
// the pane, and nothing runs auto mode again until the next turn ends, so once the 0 is written,
// and only if the mark is 0, it asks for that run: agent-state's request auto, the Stop's own
// account-auto behind the pane's done or error in its one tmux call (tui/src/panestate.rs,
// auto_part), from a run-shell of tmux's, outside this claude, which the restart ends. The request
// is tried once more at once when it fails, as a write is. A box read that rejects, a 0 write that
// fails twice (typed undefined) but for one an unload stopped, or a request that fails twice, is
// said (NO_LET_GO). A nested claude asks for nothing.
async function letGo($) {
  let pane
  try {
    pane = await $.env.get('TMUX_PANE')
    await recount($, [])
  } catch {
    return say($, pane)
  }
  if (!pane || nested) return
  if (typed === undefined) {
    if (!unloaded) say($, pane)
    return
  }
  if (typed !== false) return
  if ((await ask($, pane)) || (await ask($, pane))) {
    failed = false
    return
  }
  say($, pane)
}

// ask: one run of agent-state's request auto for pane, true when it exited 0.
async function ask($, pane) {
  try {
    const argv = [$.plugin.root + STATE, 'request', 'auto', pane]
    const r = await $.process.run(argv, { timeoutMs: RUN_MS })
    return r.exitCode === 0
  } catch {
    return false
  }
}

// say: NO_LET_GO for pane, on the transcript the first time, then in the debug log.
function say($, pane) {
  $.ui.log(NO_LET_GO(pane ?? 'the pane'), { to: failed ? 'debug' : 'transcript' })
  failed = true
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
// nothing. One sent with a turnId, or with a prompt counted, is counted and its 1 written before it
// goes down, as its turn may start before next(e) resolves, and it is counted by the text that
// entered, or the text a hook beneath rewrote it to, which its turn proceeds with. session.compact
// counts the main conversation's compactions running and ended, for the wait. The unload counts as
// a mark, so a read still running writes no 0 after its "-", and its write waits, inside the end's
// bound, as the process may go on without this plugin. None but the unload and the compaction
// wait.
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
    const counted = e.turnId !== undefined || waiting.length > 0
    if (counted) {
      waiting = [...waiting, e.text]
      sent += 1
      edits += 1
      void mark($, false)
    }
    const r = await next(e)
    if (r.drop !== undefined) {
      if (counted) void recount($, without(waiting, e.text))
      return r
    }
    if (counted && r.text !== e.text) {
      const i = waiting.indexOf(e.text)
      if (i >= 0) waiting = [...waiting.slice(0, i), r.text, ...waiting.slice(i + 1)]
    }
    void markRead($)
    return r
  })
  on('session.compact', async ($, e, next) => {
    if (e.agentId !== undefined) return next(e)
    compacting += 1
    try {
      return await next(e)
    } finally {
      compacting -= 1
      compacted += 1
    }
  })
  on('session.end', { reason: 'unload' }, async ($, e, next) => {
    unloaded = true
    typed = undefined
    waiting = []
    edits += 1
    queue = queue.then(() => write($, '-'))
    await queue
    return next(e)
  })
}
