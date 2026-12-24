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
// as no mod writes it after. A 1 that cannot be written removes the pane's mark instead (write).

// The cockpit's state verbs, from the mod's folder: mods/cockpit-events -> the checkout's scripts/.
const STATE = '/../../scripts/agent-state'
// How long one write may take, as the account mod's runs (account.js, RUN_MS).
const RUN_MS = 1500
// agent-state account-mod's exit under a nested claude, which marks nothing (#2797).
const NESTED = 3

// What the pane's mark was last asked for: true for 1, false for 0, undefined before a write or
// after one that failed and was the last asked for, so the next edit writes again.
let typed
// The writes, one at a time in the order the edits came, so a late 1 never lands after a 0.
let queue = Promise.resolve()
// This claude is a nested one: agent-state answered 3, and no more draft mark is written.
let nested = false
// A 0 or 1 of this claude's own landed since its session start: agent-state wrote it on the pane,
// not "nothing to do" outside tmux nor a nested claude's 3. Only then may a failed 1 remove the
// pane's mark (unset), as a nested claude must never touch the mark of the pane it inherited.
let landed = false
// How many edits, changes but a clear, and unloads the hooks have marked: a box read that one
// came during is older than that mark, and writes nothing. A clear marks nothing, so a read
// that it came during still writes the box it read.
let edits = 0
// The marks whose failed write was said on the transcript, until a write of that mark lands.
const failing = new Set()

// The draft mark's option, which unset removes as agent-state's draft - does.
const DRAFT = '@cockpit_draft'
// The unit separator, between the two values unset reads back.
const US = String.fromCharCode(31)
// What a failed write leaves, by the mark it could not write and, for a 1, what came of removing
// the pane's mark (unset).
const NOT_WRITTEN = {
  1: 'cockpit: the draft mark could not say you are typing, and this Claude has written no mark of its own yet, so a mark from before may still stand and auto mode may restart this Claude with your unsent text',
  removed: 'cockpit: the draft mark could not say you are typing, so the mark was removed and auto mode leaves this Claude',
  kept: 'cockpit: the draft mark could not say you are typing, and removing it failed too, so auto mode may restart this Claude with your unsent text',
  0: 'cockpit: the draft mark could not say the prompt box is empty, so auto mode leaves this Claude',
  '-': 'cockpit: the draft mark could not be removed as the plugin unloads, so auto mode still reads it',
  gone: 'cockpit: the draft mark could not be removed through agent-state as the plugin unloads, so tmux removed it itself',
}
// What a line says in place of its why for a run of agent-state that rejects (refused by a hook,
// not started, or still running at RUN_MS: API types, $.process.run), as account.js says it.
const REJECTED = 'agent-state account-mod was refused, did not start or timed out'
// What a line says in place of its why when $.process.hookEnv() rejects, so no CLAUDE_PID names
// this claude, as account.js says it.
const NO_HOOK_ENV = "Claude Code's hookEnv was refused or failed, so no CLAUDE_PID names this claude"
// The box read failed: the mark is left as it was.
const NO_READ = why => `cockpit: the draft mark was left as it was, as the prompt box could not be read: ${why}`

// mark: the mark for a box that holds text (has) or not, queued when it differs from the last one
// written.
export function mark($, has) {
  if (nested || typed === has) return queue
  typed = has
  queue = queue.then(() => write($, has ? '1' : '0'))
  return queue
}

// write: the verb run for value v (0, 1 or - to unset), tried once more at once when it fails: one
// paste is one edit, and no edit may follow to try it again. A 1 that fails twice leaves the older
// 0, on which auto mode restarts the pane with the unsent text, and a "-" that fails twice at an
// unload leaves the 0 for the next load of the mod, whose own writes may fail too. So once a 0 or
// 1 of this claude has landed, either removes the pane's mark (unset): no mark is one auto mode
// cannot tell, and it leaves the pane. It needs no board, and as it waits in the queue a 0 or a
// "-" asked for meanwhile lands after it. A failed 0 leaves the 1, on which auto mode leaves the
// pane. A failed write's mark is then unknown to the mod, so the next edit writes it again, and
// the failure is said (say).
async function write($, v) {
  let r = await run($, v)
  if (!r.ok) r = await run($, v)
  if (r.ok) {
    failing.delete(v)
    return
  }
  if (v !== '-' && typed === (v === '1')) typed = undefined
  let what = v
  let auto
  if (v !== '0' && landed) {
    const u = await unset($)
    if (v === '1') what = u.gone ? 'removed' : 'kept'
    else if (u.gone) what = 'gone'
    auto = u.auto
  }
  await say($, v, `${NOT_WRITTEN[what]}: ${r.why}`, NOT_WRITTEN[what], auto)
}

// run: one run of agent-state's account-mod draft, `{ ok }`, ok when it wrote, had nothing to
// write, or answered as a nested claude's, else with `why`: the exit and the first line of stderr,
// NO_HOOK_ENV for a hookEnv that rejects, or REJECTED for a run that rejects, as the types give a
// rejection no shape and a hook's deny is any text (account.js, tell). Outside tmux there is no pane to mark. Its CLAUDE_PID names this
// claude: an env value is "set over the host process's own environment" (API types,
// ProcessRunInit), so it replaces one this claude inherited.
async function run($, v) {
  if (nested) return { ok: true }
  try {
    const pane = await $.env.get('TMUX_PANE')
    if (!pane) return { ok: true }
    let env
    try {
      env = { CLAUDE_PID: (await $.process.hookEnv()).CLAUDE_PID ?? '' }
    } catch {
      return { ok: false, why: NO_HOOK_ENV }
    }
    const argv = [$.plugin.root + STATE, 'account-mod', pane, 'draft', v]
    const r = await $.process.run(argv, { env, timeoutMs: RUN_MS })
    if (r.exitCode === NESTED) nested = true
    if (r.exitCode === 0) landed = true
    if (r.exitCode === 0 || nested) return { ok: true }
    return { ok: false, why: `agent-state account-mod exited ${r.exitCode}: ${r.stderr.split('\n')[0] || 'nothing on stderr'}` }
  } catch {
    return { ok: false, why: REJECTED }
  }
}

// unset: the pane's draft mark removed by tmux itself, as account.js's billOf calls tmux, twice in
// one call as agent-state sets it (#2774), and read back in that call with @cockpit_switch.
// `{ gone, auto }`: gone when tmux answered and the mark reads unset, auto as autoOn reads it. A
// second writer of the mark beside agent-state's account-mod, which only removes it, never claims
// a 0 or a 1, and runs only after this claude's own write landed (write).
async function unset($) {
  try {
    const pane = await $.env.get('TMUX_PANE')
    const set = ['set-option', '-pqu', '-t', pane, DRAFT]
    const read = ['display-message', '-p', '-t', pane, `#{${DRAFT}}${US}#{@cockpit_switch}`]
    const r = await $.process.run(['tmux', ...set, ';', ...set, ';', ...read], { timeoutMs: RUN_MS })
    const [mark, sw] = r.stdout.replace(/\n$/, '').split(US)
    if (r.exitCode !== 0 || sw === undefined) return { gone: false }
    return { gone: mark === '', auto: sw === 'auto' }
  } catch {
    return { gone: false }
  }
}

// autoOn: whether @cockpit_switch reads auto on the pane, true when tmux does not answer, as the
// failure may then matter.
async function autoOn($) {
  try {
    const pane = await $.env.get('TMUX_PANE')
    const r = await $.process.run(['tmux', 'display-message', '-p', '-t', pane, '#{@cockpit_switch}'], {
      timeoutMs: RUN_MS,
    })
    return r.exitCode !== 0 || r.stdout.replace(/\n$/, '') === 'auto'
  } catch {
    return true
  }
}

// say: a failed write of mark v through $.ui.log, as account.js says a mark's failure: `text`
// through $.session.redact, or `fixed`, with no why, when redact rejects. On the transcript once per
// mark until a write of it lands, and in the debug log alone each time after. While
// @cockpit_switch is not auto (`auto`, or autoOn when not given) no switch reads the mark, so the
// debug log alone, and the next failure with auto on is said on the transcript.
async function say($, v, text, fixed, auto) {
  const on = auto ?? (await autoOn($))
  let line
  try {
    line = await $.session.redact(text)
  } catch {
    line = fixed
  }
  const to = on && !failing.has(v) ? 'transcript' : 'debug'
  if (to === 'transcript') failing.add(v)
  $.ui.log(line, { to })
}

// draftStart: the session's start: the box as it stands, written whatever was written before, as
// the pane may hold a mark of another claude, and agent-state asked again whether this claude is a
// nested one. A failed write is said on the transcript again in the new session. register.js's
// session.start hook starts it and waits for none of it.
export async function draftStart($) {
  typed = undefined
  nested = false
  landed = false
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
    queue = queue.then(() => write($, '-'))
    await queue
    return next(e)
  })
}
