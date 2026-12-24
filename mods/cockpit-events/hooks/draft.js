// The draft mark (#2673): whether the person has text in the main prompt box, for auto mode's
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

// The cockpit's state verbs, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const STATE = '/../../scripts/agent-state'
// How long one write may take, as the account mod's runs (account.js, RUN_MS).
const RUN_MS = 1500
// agent-state account-mod's exit under a nested claude, which marks nothing (#2797).
const NESTED = 3

// What the pane's mark was last asked for: true for 1, false for 0, undefined before a write or
// after a 0 that failed and was the last asked for, so the next edit writes again. A 1 that failed
// keeps true, as its wait tries it again (write).
let typed
// The writes, one at a time in the order the edits came, so a late 1 never lands after a 0.
let queue = Promise.resolve()
// This claude is a nested one: agent-state answered 3, and no more draft mark is written.
let nested = false
// How many edits, changes but a clear, and unloads the hooks have marked: a box read that one
// came during is older than that mark, and writes nothing. A clear marks nothing, so a read
// that it came during still writes the box it read.
let edits = 0
// How many marks were asked for, an unload among them: a wait's try of a 1 runs only while its 1
// is still the last one asked for. A session start asks for the box it reads.
let asked = 0
// The marks whose failed write was said on the transcript, until a write of that mark lands.
const failing = new Set()

// How long a 1 that failed waits before it is tried again.
const RETRY_MS = 3000
// What a failed write leaves, for each mark: a 1 not written leaves the older 0 on the pane.
const NOT_WRITTEN = {
  1: 'cockpit: the draft mark could not say you are typing, so auto mode may restart this Claude with your unsent text; it tries again every 3 s while the box holds text',
  0: 'cockpit: the draft mark could not say the prompt box is empty, so auto mode leaves this Claude',
  '-': 'cockpit: the draft mark could not be removed as the plugin unloads, so auto mode still reads it',
}
// The box read failed: the mark is left as it was.
const NO_READ = why => `cockpit: the draft mark was left as it was, as the prompt box could not be read: ${why}`

// mark: the mark for a box that holds text (has) or not, queued when it differs from the last one
// written.
export function mark($, has) {
  if (nested || typed === has) return queue
  typed = has
  const n = ++asked
  queue = queue.then(() => write($, has ? '1' : '0', n))
  return queue
}

// write: the verb run for value v (0, 1 or - to unset) that mark number n asked for, tried once
// more at once when it fails: one paste is one edit, and no edit may follow to try it again. A
// failure is said through $.ui.log, as account.js says a mark's failure: on the transcript once
// per mark until a write of it lands, then in the debug log alone. A 1 not written leaves the
// older 0, on which auto mode restarts the pane with the unsent text, so while it is still the
// last mark asked for it is tried again after RETRY_MS on $.clock.after, the host's timer (API
// types, $.clock), and again after each failed try, until one lands. A 0 or an unload asked for
// since ends the tries, as does a session start's box read, which asks for its own mark. The wait holds no place in the queue, so a 0 or a "-" asked
// for during it goes at once. A failed 0 or "-" is not tried again: a 0 not written leaves the 1,
// on which auto mode leaves the pane, and the next edit writes it again.
async function write($, v, n) {
  if ((await run($, v)) || (await run($, v))) {
    failing.delete(v)
    return
  }
  $.ui.log(NOT_WRITTEN[v], { to: failing.has(v) ? 'debug' : 'transcript' })
  failing.add(v)
  if (v === '1' && n === asked) {
    $.clock.after(RETRY_MS, () => {
      if (n === asked) queue = queue.then(() => write($, '1', n))
    })
  } else if (v === '0' && n === asked) {
    typed = undefined
  }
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
// nested one. A failed write is said on the transcript again in the new session. register.js's
// session.start hook starts it and waits for none of it.
export async function draftStart($) {
  typed = undefined
  nested = false
  failing.clear()
  await markRead($)
}

// markRead: the box as $.prompt.read() gives it, marked unless an edit, a change but a clear, or
// an unload came while the read ran: that one marked a newer box, which this read would write over.
// The API types say the read never rejects; one that does writes nothing and says so in the debug
// log. The mark is left as it was, never 0: it then holds a 1, which auto mode leaves, or another
// claude's mark or none, which it leaves too, where a 0 would let it restart a box it could not
// read. Its callers start it and wait for none of it, so it never rejects.
async function markRead($) {
  const seen = edits
  let box
  try {
    box = await $.prompt.read()
  } catch (err) {
    $.ui.log(NO_READ(err instanceof Error ? err.message : String(err)), { to: 'debug' })
    return
  }
  if (edits === seen) await mark($, box.text !== '')
}

// draft: the hooks. prompt.edit carries the person's each edit; the box after it is what next(e)
// resolves to. prompt.change carries what no edit did, and a clear keeps the mark (above).
// prompt.submit is the person's own, typed at this terminal (origin composer): once the hooks
// beneath it ran, it writes the box as it stands then (markRead); a prompt a hook dropped writes
// nothing. The unload counts as a mark, so a read still running writes no 0 after its "-", and
// its write waits, inside the end's bound, as the process may go on without this plugin. None
// but the unload waits for its write.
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
    const r = await next(e)
    if (r.drop === undefined) void markRead($)
    return r
  })
  on('session.end', { reason: 'unload' }, async ($, e, next) => {
    typed = undefined
    edits += 1
    const n = ++asked
    queue = queue.then(() => write($, '-', n))
    await queue
    return next(e)
  })
}
