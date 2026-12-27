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
// (API types, PromptChangeOrigin), so it keeps the mark. A prompt the person sends is counted
// (below), at idle too, so its 0 comes only from its own turn start's line, which writes running
// (#2862): the UserPromptSubmit settings hooks write running too, but a write tmux does not answer
// in time may land later, and with no settings hook nothing writes it before that line. A clear
// or a stash with no send keeps 1 until the next edit. An unload of this plugin unsets the mark,
// as no mod writes it after. A 1 that cannot be written removes the pane's mark instead (write).
//
// A prompt the person sends while a turn runs (prompt.submit with a turnId) waits in Claude
// Code's queue: it goes into the running turn, or starts a turn of its own once that one ends, a
// moment after the turn's Stop hooks ran (#2806). One sent with no turn running starts its own
// turn, or none at all, as a built-in command such as /cost or an empty prompt does, so its count
// waits SETTLE_MS from the submit as a turn end's does (wait) and then goes, with a retry asked for
// (letGo). The mark counts every
// prompt the person sends by its text, held in memory alone,
// never written, logged or kept, and reads 1 while one is counted, whatever the box holds, written
// before the prompt goes down. A main turn's start whose text is a counted one's takes that one
// off, and its 0 waits for the start's line (draftTurn): a notification's or a peer's turn takes
// none. A main turn's end with one counted notes the starts, and once its hooks beneath it ran
// waits SETTLE_MS for the turn the prompt starts. With no
// main turn started by then the count goes: one that went into the turn starts no turn, and no
// row of the mods API tells it from a notification that went in (the API types,
// PromptAttachmentOrigin, name both the engine's). A wait that ends with a compaction of the main
// conversation running, or after one ended or a prompt was counted during it, waits once more, as
// a queued /compact starts no model turn and a prompt sent at idle starts its own a moment later.
// Once that 0 is written, the Stop's auto run, which found the 1 and left the pane, is
// asked for (letGo).
//
// A 1 may have made auto mode leave the pane on its closed account as spent (#2673). An edit or
// a change that empties the box writes the 0 over it, and 10 s later, with the box still empty and
// no edit since, asks auto mode to try the pane again (retry), which runs only while the pane's
// spent mark names this claude.

import { PERSON } from './wakes.js'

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
// What letGo says when its TMUX_PANE read rejected or agent-state request auto failed twice, once
// on the transcript while @cockpit_switch reads auto, and then in the debug log alone, as
// account.js says a mark it could not write.
const NO_LET_GO = pane =>
  `cockpit: auto mode was not asked to move ${pane} after its queued prompt went: ` +
  'the pane could not be read or agent-state request auto failed twice'
// What a retry, after an edit that empties the box or a prompt sent at idle, says the same way
// when its TMUX_PANE read rejected or agent-state request retry failed twice.
const NO_RETRY = pane =>
  `cockpit: auto mode was not asked to try ${pane} again: ` +
  'the pane could not be read or agent-state request retry failed twice'
// What each request says when it was not asked for (sayAsk), by its verb.
const NOT_ASKED = { auto: NO_LET_GO, retry: NO_RETRY }

// What the pane's mark was last asked for: true for 1, false for 0, undefined before a write or
// after one that failed and was the last asked for, so the next edit writes again.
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
// The person's prompts whose submit hooks beneath still run: a wait that ends meanwhile waits once
// more, as that prompt's own wait starts only once its submit ends (#2862).
let submitting = 0
// The counted prompts whose main turn started while its start's line still runs: the mark reads 1
// for them until that line ran, so their 0 never lands while the pane still reads done (draftTurn).
let starting = 0
// An unload came: a start's line that ends after it writes nothing.
let unloaded = false
// The writes, one at a time in the order the edits came, so a late 1 never lands after a 0.
let queue = Promise.resolve()
// This claude is a nested one: agent-state answered 3, and no more draft mark is written.
let nested = false
// A 0 or 1 of this claude's own landed since its session start: agent-state wrote it on the pane,
// not "nothing to do" outside tmux nor a nested claude's 3. Only then may a failed 1 remove the
// pane's mark (unset), as a nested claude must never touch the mark of the pane it inherited.
let landed = false
// How many edits, changes but a clear, unloads and changes of the count the hooks have marked: a
// box read that one came during is older than that mark, and writes nothing. A clear marks
// nothing, so a read that it came during still writes the box it read.
let edits = 0
// The requests, by verb, whose failure was said on the transcript: each goes to the debug log
// until one of that verb succeeds or the session starts again.
const asking = new Set()
// The marks whose failed write was said on the transcript, until a write of that mark lands.
const failing = new Set()

// The draft mark's option, which unset removes as agent-state's draft - does.
const DRAFT = '@cockpit_draft'
// The unit separator, between the two values unset reads back.
const US = String.fromCharCode(31)
// What a failed write leaves, by the mark it could not write and, for a 1, what came of removing
// the pane's mark (unset).
const NOT_WRITTEN = {
  1: 'cockpit: the draft mark could not say this pane holds your text, typed or queued, and this Claude has written no mark of its own yet, so a mark from before may still stand and auto mode may restart this Claude and lose that text',
  removed: 'cockpit: the draft mark could not say this pane holds your text, typed or queued, so the mark was removed and auto mode leaves this Claude',
  kept: 'cockpit: the draft mark could not say this pane holds your text, typed or queued, and removing it failed too, so auto mode may restart this Claude and lose that text',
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

// mark: the mark for a box that holds text (has) or not, 1 also while a prompt is counted or its
// start's line runs, queued when it differs from the last one written. An edit's or a change's
// (edit) 0 over a 1 starts the retry's wait once its write ended (settle), with the edits counted
// when it was asked for, so a key typed and deleted while it is written ends that wait. A 0 that
// failed leaves typed unknown, which the wait reads.
export function mark($, has, edit = false) {
  const v = has || waiting.length > 0 || starting > 0
  if (nested || typed === v) return queue
  const over = edit && typed === true && !v
  const seen = edits
  typed = v
  queue = queue.then(async () => {
    await write($, v ? '1' : '0')
    if (over) settle($, seen)
  })
  return queue
}

// settle: SETTLE_MS after an edit's 0 landed over a 1, the retry, only while no edit, change, count
// change or unload came since that 0 was asked for (seen, edits) and the mark still reads 0 for
// the mod (typed). A person who empties the box to type something new holds a new 1, which a
// restart would lose (#2673). It runs outside the write queue, so a 1 typed while the retry's run
// is held is written at once. The wait also covers a spent mark auto mode writes after its gate
// read the 1 (tui/src/fleet.rs, auto_pane): a box emptied in between finds the mark written by the
// time the retry runs.
function settle($, seen) {
  $.clock.after(SETTLE_MS, () => {
    if (edits !== seen || typed !== false) return
    void retry($)
  })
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
  waiting = []
  asking.clear()
  unloaded = false
  landed = false
  failing.clear()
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
// with and `ran`, which resolves true once the start's line ran and false when it was never
// pushed or its run failed. The start counts at once, and the counted prompt of that text goes off
// the count at once (above), but its 0 waits for that line, which writes running: a 0 that landed
// first, with the pane still done, would let the Stop's auto run restart the turn the prompt just
// started.
// A line that did not run puts the prompt back on the count: the 1 stays, and that turn's own end
// waits SETTLE_MS, writes the 0 and asks for the auto run (letGo). An unload meanwhile writes
// nothing.
export function draftTurn($, text, ran) {
  starts += 1
  const rest = without(waiting, text)
  if (rest === waiting) return
  waiting = rest
  starting += 1
  void ran.then(ok => {
    starting -= 1
    if (unloaded) return
    if (!ok) {
      waiting = [text, ...waiting]
      return
    }
    edits += 1
    return markRead($)
  })
}

// draftEnd: a main turn's end, from register.js's turn.complete hook before the hooks beneath it:
// the starts so far while a prompt is counted, for draftWait, else null.
export function draftEnd() {
  return waiting.length > 0 ? starts : null
}

// draftWait: the same end once the hooks beneath it ran: the wait for the starts draftEnd noted.
export function draftWait($, seen) {
  if (seen !== null) wait($, seen, 'auto')
}

// wait: SETTLE_MS, then the count let go if no main turn started since seen and a prompt is still
// counted. With a main compaction running then, or one ended or a prompt counted during it, or a
// prompt's submit still running, it waits once more (above). verb is the request the let-go asks
// for: auto after a turn end's wait, and retry after a prompt sent at idle (letGo).
function wait($, seen, verb) {
  const ended = compacted
  const counted = sent
  $.clock.after(SETTLE_MS, () => {
    if (starts !== seen || waiting.length === 0) return
    if (compacting > 0) return wait($, seen, verb)
    if (compacted !== ended) return wait($, seen, verb)
    if (sent !== counted) return wait($, seen, verb)
    if (submitting > 0) return wait($, seen, verb)
    void letGo($, verb)
  })
}

// letGo: the count let go at a turn end's wait. The Stop's auto run found the mark at 1 and left
// the pane, and nothing runs auto mode again until the next turn ends, so once the 0 is written,
// and only if the mark is 0, it asks for that run: agent-state's request auto, the Stop's own
// account-auto after a read that the pane is done or error (tui/src/panestate.rs, auto_when and
// auto_start), from a run-shell of tmux's, outside this claude, which the restart ends. The request
// is tried once more at once when it fails, as a write is. A 0 write that fails twice (typed
// undefined) asks for nothing more: write said it, or an unload stopped it. So does a box read
// that rejects, which markRead said and which leaves the 1. A TMUX_PANE read that rejects, or a
// request that fails twice, is said (NOT_ASKED). A nested claude asks for nothing. A prompt sent at
// idle had no Stop's auto run to leave the pane, so its let-go asks for verb retry instead, which
// runs only on a pane auto mode left as spent (retry, #2673).
async function letGo($, verb) {
  let pane
  try {
    pane = await $.env.get('TMUX_PANE')
    await recount($, [])
  } catch {
    return sayAsk($, verb, pane)
  }
  if (!pane || nested) return
  if (typed !== false) return
  await twice($, verb, pane)
}

// retry: the ask once an edit's 0 landed over a 1 and settled (settle). Auto mode may have left
// the pane as spent on that 1, and nothing runs it again until the pane's next turn end or its
// account's next closing edge, so it asks for agent-state's request retry: letGo's run, which
// also runs only while the pane's spent mark names its own claude (tui/src/panestate.rs,
// auto_when). Tried and said as letGo's request is. A nested claude, or one outside tmux, asks
// for nothing.
async function retry($) {
  let pane
  try {
    pane = await $.env.get('TMUX_PANE')
  } catch {
    return sayAsk($, 'retry', pane)
  }
  if (!pane || nested) return
  await twice($, 'retry', pane)
}

// twice: agent-state's request verb for pane, tried once more at once when it fails, and said
// when it fails again (sayAsk).
async function twice($, verb, pane) {
  if ((await ask($, verb, pane)) || (await ask($, verb, pane))) {
    asking.delete(verb)
    return
  }
  await sayAsk($, verb, pane)
}

// ask: one run of agent-state's request verb for pane, true when it exited 0.
async function ask($, verb, pane) {
  try {
    const argv = [$.plugin.root + STATE, 'request', verb, pane]
    const r = await $.process.run(argv, { timeoutMs: RUN_MS })
    return r.exitCode === 0
  } catch {
    return false
  }
}

// sayAsk: what request verb not asked for pane says (NOT_ASKED), on the transcript the first time
// while @cockpit_switch reads auto (autoOn), then in the debug log. While the switch is off no
// auto run was due, so the debug log alone, and the next failure with auto on is said on the
// transcript.
async function sayAsk($, verb, pane) {
  const to = !asking.has(verb) && (await autoOn($)) ? 'transcript' : 'debug'
  if (to === 'transcript') asking.add(verb)
  $.ui.log(NOT_ASKED[verb](pane ?? 'the pane'), { to })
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
// prompt.submit is the person's own: typed at this terminal, through Remote Control or as a Slack
// ping, the origins wakes.js lists (PERSON). Each one is counted
// and its 1 written before it goes down, as its turn may start before next(e) resolves, and it is
// counted by the text that entered, or the text a hook beneath rewrote it to, which its turn
// proceeds with. Its 0 comes from its turn start's line alone (draftTurn), never from the submit
// (#2862). One a hook dropped is counted no more, and the box is read again (recount). One sent
// with no turn running waits SETTLE_MS from the submit for a main turn (wait), as it may start
// none. That wait starts once the submit ends, as session.compact's count ends, in a finally: a
// next(e) that rejects ends it too, as an Escape while the hooks beneath run may make it do (no
// run has shown one), and so does an abort of next.signal when next(e) never settles. A submit
// that never answers, rejects or aborts starts no wait, and as it counts in submitting, for which
// an older wait waits once more, it keeps every other wait waiting too. session.compact
// counts the main conversation's compactions running and ended, for the wait. The unload counts as
// a mark, so a read still running writes no 0 after its "-", and its write waits, inside the end's
// bound, as the process may go on without this plugin. None but the unload and the compaction
// wait.
export function draft(on) {
  on('prompt.edit', async ($, e, next) => {
    const box = await next(e)
    edits += 1
    void mark($, box.text !== '', true)
    return box
  })
  on('prompt.change', ($, e, next) => {
    if (e.origin.kind !== 'clear') {
      edits += 1
      void mark($, e.text !== '', true)
    }
    return next(e)
  })
  on('prompt.submit', { origin: PERSON }, async ($, e, next) => {
    const seen = starts
    waiting = [...waiting, e.text]
    sent += 1
    edits += 1
    submitting += 1
    void mark($, false)
    let dropped = false
    let ended = false
    const end = () => {
      if (ended) return
      ended = true
      submitting -= 1
      if (!dropped && e.turnId === undefined) wait($, seen, 'retry')
    }
    next.signal?.addEventListener('abort', end, { once: true })
    try {
      const r = await next(e)
      if (r.drop !== undefined) {
        dropped = true
        void recount($, without(waiting, e.text))
        return r
      }
      if (r.text !== e.text) {
        const i = waiting.indexOf(e.text)
        if (i >= 0) waiting = [...waiting.slice(0, i), r.text, ...waiting.slice(i + 1)]
      }
      return r
    } finally {
      end()
    }
  })
  on('session.compact', async (_, e, next) => {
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
