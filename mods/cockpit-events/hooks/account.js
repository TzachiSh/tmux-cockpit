// The account mod (#1817, docs/mod.md "Account switch"): it sends this pane's model requests on
// the setup-token of the account the cockpit bills the pane to, so a switch of account keeps the
// same claude. The account and its token file are the pane's @cockpit_bill and @cockpit_bill_file,
// which `cockpit-tui accounts switch` writes, and this module reads them, with one tmux call, at
// each model request. With no bill the request goes on to the engine as it came. The owner
// allowed the token file, and A's identity on B's requests, on 2026-12-08:
// https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223
//
// What it saw goes to the cockpit through agent-state's account-mod, on this pane alone: loaded at
// the first engine request this hook gets, and again at a model request that finds the mark lost
// while this claude is in front (#2969), held at the end of a main turn the model answered when
// it has got none since the session started (#2331), on <account> after a request went out on a
// token, refused <account> <why> when it refused one, and closed <account> <seconds|unknown> <org|-> when
// the token was answered with its plan's limit (#3089). token <account> <org|-> asks whose the token
// is, off an answer on it, and writes on or refused itself (#3088). A bill that names no account gets no
// mark: agent-state refuses that name and writes nothing.
//
// The token is read from its file for one request and lives in this module's memory for that
// request alone: it never goes in a tmux option, an argument, the environment, a file or a log.
// The deny and each why go through $.session.redact first. The account's name goes to agent-state
// as the bill names it: agent-state takes only letters, digits, _ and -, a name holds no secret, and
// a redacted name would no longer match its account.

const MODEL_PATH = '/v1/messages'
const FIRST_PARTY = 'https://api.anthropic.com'
// accounts token's rule for what it keeps (token_in, tui/src/fleet/accounts_token.rs): a token
// file holding anything else is refused before any of it is sent.
const TOKEN = /^sk-ant-oat0[12]-[A-Za-z0-9_-]+$/
const ACCOUNT = /^[A-Za-z0-9_-]+$/
const US = String.fromCharCode(31)
const STATE = '/../../scripts/agent-state'
// What billOf reads of the pane.
const BILL_READ = ['@cockpit_bill', '@cockpit_bill_file', '@cockpit_bill_mod', '@cockpit_claude_pid']
  .map(o => `#{${o}}`)
  .join(US)
const RUN_MS = 1500
// agent-state account-mod's exit under a nested claude, which marks nothing (#2797).
const NESTED = 3
// Its exit when another program is in front in the pane (#2969).
const BEHIND = 5
// Its exit, and why on stdout, for a token of another account (#3088).
const WRONG = 6
// The option each mark of account-mod writes.
const OPTION = {
  mod: '@cockpit_bill_mod',
  said: '@cockpit_bill_said',
  closed: "a file beside the account's reading",
  token: '@cockpit_bill_said',
}
// A header of this name's start is on a 429 of the plan's limit, and on no short throttle's
// (code.claude.com/docs/en/errors).
const LIMIT = 'anthropic-ratelimit-unified-'
// The organization the token of a request belongs to, on its answer
// (platform.claude.com/docs/en/api/overview, response headers).
const ORG = 'anthropic-organization-id'
const NO_PANE = 'cockpit: the account mod writes no mark: TMUX_PANE is not set'
// What a main turn's end says when its read of the pane or of the bill fails (accountTurn).
const NO_TURN = "cockpit: the account mod wrote no mark at this turn's end: its read of the pane or the bill failed"
// What accountTurn says when its read of the bill after a held agent-state did not confirm fails
// (#2774): held may have dropped the bill, and the drop cannot be said.
const NO_REREAD = pane =>
  `cockpit: the account mod could not read ${pane}'s bill again after its held mark, so a bill that held dropped is not said`
// What a mark's line says in place of its why for a run of agent-state that rejects (refused by a
// hook, not started, or still running at RUN_MS: API types, $.process.run).
const REJECTED = 'agent-state account-mod was refused, did not start or timed out'
// What the loaded mark's line says in place of its why when $.process.hookEnv() rejects: it
// "rejects when it cannot" make the plugin's data folder (API types), so no CLAUDE_PID names this
// claude.
const NO_HOOK_ENV = "Claude Code's hookEnv was refused or failed, so no CLAUDE_PID names this claude"
// What a mark's line, a deny and a refused mark say in place of a why that $.session.redact
// rejected.
const NO_MASK = 'its why could not be masked'
// What a refusal says when agent-state token-kept gives no answer of the verb's (kept), and what
// follows it for a run that rejects.
const UNCHECKED = 'the token file could not be checked'
const KEPT_REJECTED = 'agent-state token-kept was refused, did not start or timed out'
// $.store key: each token file refused after a send, by its path and sig (kept), with why. The
// store is the login's config folder's, and a token file that changes is a new key.
const MARKS_KEY = 'account.refused'

const told = new Map() // `<pane> <option>` -> the last word account-mod wrote there
// The panes whose hook got an engine request since their session started.
const fetched = new Set()
// pane -> the loaded write a request started, until a turn's end awaits it (load, loaded)
const loading = new Map()
const writing = new Set() // the panes whose loaded write runs now (load)
const mine = new Map() // pane -> the CLAUDE_PID the last loaded write named
const failing = new Set() // `<pane> <word>`: a mark said on the transcript, not written since
// The panes agent-state answered as a nested claude's (#2797): no more marks, and nothing said.
const nested = new Set()
// A token file and its account's login (readToken's mark) -> why the token is another account's
// (#3088), for a store that cannot keep it.
const wrong = new Map()
const asking = new Map() // `<pane> <mark> <org>` -> the token ask that runs now, shared (foreign)

// pathOf: a URL's path, '' for no URL.
function pathOf(url) {
  const m = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/[^/?#]*([^?#]*)/.exec(url)
  return m === null ? '' : m[1] || '/'
}

// hostOf: a URL's host and port, any user part dropped.
function hostOf(url) {
  const m = /^[A-Za-z][A-Za-z0-9+.-]*:\/\/([^/?#]*)/.exec(url)
  return m === null ? 'no host' : m[1].slice(m[1].lastIndexOf('@') + 1).toLowerCase() || 'no host'
}

// firstParty: the URL is https://api.anthropic.com itself: no port, no user part, no other host.
const firstParty = url => /^https:\/\/api\.anthropic\.com(\/|$)/.test(url)

// tell: agent-state account-mod for `pane`, unless that option already holds the word. Bounded, and
// awaited before the turn-end hooks read the mark: loaded by accountTurn, the others by the
// request. A run that fails is told again at the next call. loaded is called at a session's first
// request and at a model request that finds its mark lost (engine), quiet: its failure goes to the
// debug log alone, and accountTurn tries it once more (loaded). Each other failure is said through $.ui.log, a line "drawn like a system
// notice", dim and not sent to the model, which the debug log has too (API types of Claude Code
// 2.1.339, $.ui.log). On the transcript once per pane and mark word, until a write of that word
// succeeds, and in the debug log alone each time after, "nothing on screen" (UiLogSink). An exit
// but 0 is said with its code and the first line of stderr, through $.session.redact. A run that
// rejects is said with REJECTED alone: the types give a rejection no shape, only a message, and a
// hook's deny is any text (process.run, ValueOrDeny), so it could hold the argv and its account. A
// line that redact rejects says NO_MASK in place of its why (masked). The line names the mark's
// first word and its option, never the account or the why, and ends with how.then when there is
// one. Exit 4 is held's write that agent-state could not check (#2774), so its line says the mark
// could not be checked, and a held run that rejects says it may not have been written, as a run
// still going at RUN_MS may have written it. Exit 3 is a nested claude's, which writes nothing on
// the pane it inherited (#2797): the pane goes in nested, and this call and every later one for
// it run nothing, say nothing and give null. Every other failure says it was not written. True
// when this call wrote the word. token's exit 6 gives { wrong }, its why (foreign). how.of is what
// else the word holds for, so a change of it runs the word again.
async function tell($, pane, option, words, how = {}) {
  const at = `${pane} ${option}`
  const word = [...words, ...(how.of === undefined ? [] : [how.of])].join(' ')
  if (nested.has(pane)) return null
  if (told.get(at) === word) return false
  const argv = [$.plugin.root + STATE, 'account-mod', pane, ...words]
  const key = `${pane} ${words[0]}`
  let why
  let done = 'was not written'
  const init = { timeoutMs: RUN_MS }
  // #2646: loaded names the claude this module runs in by its CLAUDE_PID, which hookEnv gives "as
  // its command hook gets them", while run sets none of them (API types of Claude Code 2.1.330,
  // $.process.hookEnv). An env value is "set over the host process's own environment"
  // (ProcessRunInit), so it replaces a CLAUDE_PID this claude inherited from the claude that
  // started it, and is empty when hookEnv gives none, which agent-state refuses.
  if (words[0] === 'loaded') {
    try {
      const pid = (await $.process.hookEnv()).CLAUDE_PID ?? ''
      init.env = { CLAUDE_PID: pid }
      mine.set(pane, pid)
    } catch {
      why = NO_HOOK_ENV
    }
  }
  if (why === undefined) {
    try {
      const r = await $.process.run(argv, init)
      if (r.exitCode === 0) {
        failing.delete(key)
        told.set(at, word)
        return true
      }
      // #2797: this claude is a nested one, a claude -p that a turn's Bash runs: agent-state wrote
      // nothing on the pane it inherited. The pane is kept in nested, and the mod runs no more
      // marks and says nothing of its own for it.
      if (r.exitCode === NESTED) {
        nested.add(pane)
        return null
      }
      // #2969: another program is in front in this shell, so the pane's mark is not this claude's to
      // write. It is tried again once the hooks name this claude (lost).
      if (r.exitCode === BEHIND) return null
      if (r.exitCode === WRONG) return { wrong: r.stdout.split('\n')[0] }
      if (r.exitCode === 4) done = 'could not be checked'
      why = `agent-state account-mod exited ${r.exitCode}: ${r.stderr.split('\n')[0] || 'nothing on stderr'}`
    } catch {
      why = REJECTED
      if (words[0] === 'held') done = 'may not have been written'
    }
  }
  const lead = `cockpit: the account mod's ${words[0]} mark, ${OPTION[option]}, ${done} on ${pane}:`
  const then = how.then === undefined ? '' : `. ${how.then}`
  let to = 'debug'
  if (!how.quiet) {
    to = failing.has(key) ? 'debug' : 'transcript'
    failing.add(key)
  }
  const text = await masked($, `${lead} ${why}${then}`, `${lead} ${NO_MASK}${then}`)
  $.ui.log(text, { to })
  return false
}

// masked: `text` through $.session.redact, or `fixed`, a text of the mod's own with no why in it,
// when redact rejects (it "rejects, as does one that could not be masked": API types,
// session.redact).
async function masked($, text, fixed) {
  try {
    return await $.session.redact(text)
  } catch {
    return fixed
  }
}

// The session's start: no mark yet, as the mod is loaded only for the requests its hook gets
// (engine). The pane's engine requests, its loaded write and its last mod mark start again: a
// write of the last session left in place would be awaited, and tried again, at this session's
// first turn end. register.js's one session.start hook awaits it.
export async function accountStart($) {
  const pane = await $.env.get('TMUX_PANE')
  // Outside tmux no switch can reach the claude, so the debug log alone, "nothing on screen" (API
  // types, UiLogSink).
  if (!pane) return $.ui.log(NO_PANE, { to: 'debug' })
  told.delete(`${pane} mod`)
  fetched.delete(pane)
  loading.delete(pane)
}

// The end of a main-loop turn, from register.js's turn.complete hook (#2331): held when the model
// answered (TurnCompleteReason 'answer', API types) and this hook has got no engine request since
// the session started. held is written here alone. Where Claude Code's built-in guard loads, a
// user's mod gets none of the engine's own requests
// (code.claude.com/docs/en/plugins/mods/reference.md, "Fields on Claude Code's own http.fetch
// requests"), so its bill would change nothing. A turn that was interrupted, refused or ended on an
// error may have sent no request, and marks nothing.
// An answered turn may send none too: a turn.step hook can answer without the model (API types,
// TurnCompleteFields.usage), and no doc says whether a local command such as /cost ends a turn. So
// one engine request in the session keeps the pane loaded: such a turn after it marks nothing, and
// before it the claude has sent nothing, so a restart loses no conversation.
// The guess: a session's first answered turn sent at least one engine request. Claude Code's debug
// log of 2.1.339 shows one before each answered turn's end, and no doc says so.
// agent-state's held drops the pane's bill, and a bill it drops is said on the transcript, as a
// refusal is said in its deny. A held that agent-state did not confirm may still have dropped the
// bill (#2774), so the bill is read again then, and a bill gone is said as one dropped. When that
// read fails, NO_REREAD is said, once per pane on the transcript and then in the debug log, as held
// may have landed. A read of the pane or the bill before the mark that fails writes no mark and says
// NO_TURN, on the transcript once, then in the debug log alone, as tell says a mark's failure.
// It first awaits the session's loaded write, and its one retry (loaded).
export async function accountTurn($, e) {
  try {
    const pane = await $.env.get('TMUX_PANE')
    if (!pane) return
    await loaded($, pane)
    if (fetched.has(pane) || e.reason !== 'answer') return
    const { name } = await billOf($, pane)
    const wrote = await tell($, pane, 'mod', ['held'])
    if (wrote === null || name === '') return
    if (!wrote) {
      let now
      try {
        now = (await billOf($, pane)).name
      } catch {
        const key = `${pane} reread`
        $.ui.log(NO_REREAD(pane), { to: failing.has(key) ? 'debug' : 'transcript' })
        failing.add(key)
        return
      }
      if (now !== '') return
    }
    const said = w =>
      `cockpit: ${w} was dropped: Claude Code's built-in guard keeps the account mod off this ` +
      "pane's model requests, so they go on its login."
    const text = await masked($, said(`${pane}'s bill to ${name}`), said(`${pane}'s bill`))
    $.ui.log(text, { to: 'transcript' })
  } catch {
    $.ui.log(NO_TURN, { to: failing.has('turn') ? 'debug' : 'transcript' })
    failing.add('turn')
  }
}

// loaded: at a main turn's end, the last loaded write a request started (load), awaited, and tried
// once more when it did not write the mark: here alone, never in a request path. Whether it wrote is told's record, which tell sets only when agent-state exits 0;
// a pane agent-state answered as a nested claude's is not tried again (#2797). A retry that
// fails too is said once per pane, with the restart that a pane with no loaded mark gets at a
// switch by hand (fleet::switch_way), until a model request writes the mark (lost). The write is forgotten after its turn end.
async function loaded($, pane) {
  const started = loading.get(pane)
  if (started === undefined) return
  loading.delete(pane)
  if ((await started) === null) return
  if (told.get(`${pane} mod`) === 'loaded') return
  // a mod that never learned its claude's process writes no mark again (lost)
  const until = mine.get(pane) ? ' until a model request writes it' : ''
  await tell($, pane, 'mod', ['loaded'], { then: `So m restarts ${pane}${until}.` })
}

// refuse: the deny for a request on `name`'s token, told to the cockpit first when `name` is an
// account. `done` says what went out: nothing, or for a refusal off the answer, the one request
// it answered.
async function refuse($, pane, name, why, done = 'Nothing was sent') {
  const deny = w => `cockpit: ${name}'s token was refused: ${w}. ${done}.`
  const text = await masked($, deny(why), deny(NO_MASK))
  if (ACCOUNT.test(name))
    await tell($, pane, 'said', ['refused', name, await masked($, why, NO_MASK)])
  return { deny: text }
}

// kept: agent-state token-kept, cockpit-tui's accounts kept on the token file and its folder,
// links not followed (#2334): `{ sig }`, the file's sig line (kind, mode, owner, size, inode,
// mtime), or `{ why }` it is refused. The rule is refusal in tui/src/fleet/accounts_token.rs
// alone, which accounts switch asks too before it bills a pane. Any other answer refuses with
// UNCHECKED and why: a board that is missing or older than the plugin (exit 3, and agent-state's
// line naming make tui), another exit, a run that rejects or is still running at RUN_MS, or an exit
// 0 or 1 without one line of the verb's.
// With `name`, `login` is the board's word for the login in that account's folder (#3088).
async function kept($, file, name) {
  let r
  try {
    r = await $.process.run([$.plugin.root + STATE, 'token-kept', file, ...(name ? [name] : [])], { timeoutMs: RUN_MS })
  } catch {
    return { why: `${UNCHECKED}: ${KEPT_REJECTED}` }
  }
  const line = r.stdout.replace(/\n$/, '')
  const one = line !== '' && !line.includes('\n')
  if (r.exitCode === 0 && one && line.startsWith('file|')) {
    const [sig, login = '-'] = line.split(' ')
    return { sig, login }
  }
  if (r.exitCode === 1 && one) return { why: line }
  const said = r.stderr.split('\n')[0] || `agent-state token-kept exited ${r.exitCode}`
  return { why: `${UNCHECKED}: ${said}` }
}

// readToken: the token in `file`, checked by kept before and after the read, or why it is refused.
// `key` is the file's, and `mark` holds its account's login too: whose the token is depends on both.
async function readToken($, name, file) {
  const before = await kept($, file, name)
  if (before.why !== undefined) return before
  let text
  try {
    text = await $.fs.read(file)
  } catch {
    return { why: 'the file could not be read' }
  }
  const after = await kept($, file)
  if (after.sig !== before.sig) return { why: 'the file changed while it was read' }
  const token = text.trim()
  if (!TOKEN.test(token)) return { why: 'it does not hold a setup-token' }
  const key = `${file}|${before.sig}`
  return { token, key, mark: `${key}|${before.login}` }
}

// plan: the headers a model request goes out with on `name`'s token, or why it is refused.
async function plan($, name, file, e) {
  if (!ACCOUNT.test(name)) return { why: 'the bill names no account' }
  if (await $.env.get('CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC'))
    return { why: 'CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC is set' }
  if (!firstParty(e.url))
    return { why: `a model request to ${hostOf(e.url)} is not to ${FIRST_PARTY}` }
  const t = await readToken($, name, file)
  if (t.why !== undefined) return t
  const marks = (await $.store.get(MARKS_KEY)) ?? {}
  const bad = marks[t.key] ?? wrong.get(t.mark) ?? marks[t.mark]
  if (typeof bad === 'string') return { why: bad }
  const headers = {}
  for (const [k, v] of Object.entries(e.init?.headers ?? {})) {
    const n = k.toLowerCase()
    if (n !== 'authorization' && n !== 'x-api-key') headers[k] = v
  }
  headers.authorization = `Bearer ${t.token}`
  return { headers, key: t.key, mark: t.mark }
}

// answered: why a switched response refuses the token, and what that means for the next prompt, or
// undefined: a 401, kept by the file's key. A store that cannot keep the mark is said in the deny,
// as the next prompt then goes out on the same token again.
async function answered($, r, p) {
  if (r.deny !== undefined || r.value.status !== 401) return undefined
  const why = 'it was answered 401'
  try {
    const marks = (await $.store.get(MARKS_KEY)) ?? {}
    await $.store.set(MARKS_KEY, { ...marks, [p.key]: why })
  } catch {
    const lost = `${why}, and the mod could not keep that mark`
    return { why: lost, done: 'It was sent once, and the next prompt goes out on it again' }
  }
  return { why, done: 'It was sent once, and nothing more goes on it' }
}

// orgOf: the organization an answer names, or - for none, or for a value that is no id.
function orgOf(r) {
  const org = r.value.headers?.[ORG] ?? ''
  return /^[0-9a-z][0-9a-z-]{0,63}$/i.test(org) ? org : '-'
}

// foreign: whether `name`'s token is another account's, by the organization its answer names
// (#3088), or undefined when nothing was asked. The cockpit compares it with the account's login,
// and logs whether it could: once for each organization, token file and login, so a new login in the
// folder asks again. Answers that come together share one ask. The ask writes the pane's mark too, on
// or refused, so an answer waits for one call; the next request's refusal writes refused again, for a
// write that tmux did not take. A token that is another account's is refused from the
// next request on, as after a 401, until the file or the login changes. This answer goes on to
// Claude Code, as it is paid for.
async function foreign($, pane, name, r, p) {
  if (r.deny !== undefined) return undefined
  const org = orgOf(r)
  if (org === '-' && r.value.status !== 200) return undefined
  const at = `${pane} ${p.mark} ${org}`
  let ask = asking.get(at)
  if (ask === undefined) {
    if (told.get(`${pane} token`) === `token ${name} ${org} ${p.mark}`) return undefined
    ask = tell($, pane, 'token', ['token', name, org], { of: p.mark }).finally(() => asking.delete(at))
    asking.set(at, ask)
  }
  const said = await ask
  if (said === true) told.set(`${pane} said`, `on ${name}`)
  if (!said?.wrong) return false
  wrong.set(p.mark, said.wrong)
  try {
    const marks = (await $.store.get(MARKS_KEY)) ?? {}
    await $.store.set(MARKS_KEY, { ...marks, [p.mark]: said.wrong })
  } catch {
    // wrong holds it while this claude runs, and the next claude's first answer finds it again
  }
  return true
}

// load: the loaded write, started and not awaited, one at a time for a pane.
function load($, pane) {
  if (writing.has(pane)) return
  writing.add(pane)
  told.delete(`${pane} mod`)
  loading.set(pane, tell($, pane, 'mod', ['loaded'], { quiet: true }).finally(() => writing.delete(pane)))
}

// lost: the hooks last named this claude on the pane, or name none, and the pane's loaded mark is
// not its own (#2969). A pane holds one mark, and with two claudes in one shell a prompt in the
// other one drops it, and so does that one's end, which leaves no name. A claude beside the one the
// hooks named leaves the mark alone, so two never write in turns.
function lost(pane, { mark, claude }) {
  const pid = mine.get(pane)
  if (!pid || mark.startsWith(`loaded ${pid}:`)) return false
  return claude === '' || claude.startsWith(`${pid}:`)
}

// The pane's bill, `{ name, file }`, name '' for none, with its mod mark and the claude its hooks
// last named, for lost. Throws when tmux does not answer: the hook then fails and its .catch refuses, as the pane may hold a bill.
async function billOf($, pane) {
  const argv = ['tmux', 'display-message', '-p', '-t', pane, BILL_READ]
  const r = await $.process.run(argv, { timeoutMs: RUN_MS })
  const [name, file, mark, claude] = r.stdout.replace(/\n$/, '').split(US)
  if (r.exitCode !== 0 || claude === undefined) throw new Error("tmux did not give the pane's bill")
  return { name, file, mark, claude }
}

async function engine($, e, next) {
  const method = (e.init?.method ?? 'GET').toUpperCase()
  const pane = await $.env.get('TMUX_PANE')
  // loaded, started at the session's first engine request (#2331). No request waits for it:
  // accountTurn awaits it before the mod's own turn end goes on, and tries it once more if it
  // failed (loaded). Auto mode's Stop hook is not ordered against that turn end, so it finds the
  // mark only when the write, bounded at RUN_MS, ends while the model answers that first request.
  // It is quiet, and an agent-state that fails holds up no request. Every engine request
  // counts, count_tokens and an unbilled pane's too: a pane on its login needs the mark, or its
  // first switch by hand restarts it.
  if (pane && !fetched.has(pane)) {
    fetched.add(pane)
    load($, pane)
  }
  // /v1/messages/count_tokens and every other request stay on the login (#1817 rig, check 3).
  if (method !== 'POST' || pathOf(e.url) !== MODEL_PATH || !pane) return next(e)
  const bill = await billOf($, pane)
  // #2969: written again, beside the request, at each model request that finds the mark lost
  if (lost(pane, bill)) load($, pane)
  const { name, file } = bill
  if (name === '') return next(e)
  const p = await plan($, name, file, e).catch(() => ({ why: 'the switch hook failed' }))
  if (p.why !== undefined) return refuse($, pane, name, p.why)
  const r = await next({ ...e, init: { ...e.init, headers: p.headers } })
  const a = await answered($, r, p)
  if (a !== undefined) return refuse($, pane, name, a.why, a.done)
  const other = await foreign($, pane, name, r, p)
  if (other) return r
  await limited($, pane, name, r)
  if (r.deny === undefined && other === undefined) await tell($, pane, 'said', ['on', name])
  return r
}

// limited: a plan's limit answered on `name`'s token is told to the cockpit, with the answer's
// retry-after, or unknown when that is not a number of seconds, and the token's organization, or -
// for none, so a token of another account closes nothing under this name (#3089). Header names come
// in lower case (API types, $.http.fetch). The answer goes on to Claude
// Code as it came either way. A 403 is left alone: the API answers one for a conversation begun in
// another organization too (platform.claude.com/docs/en/build-with-claude/preserved-thinking), so
// it does not say that the token is bad.
async function limited($, pane, name, r) {
  if (r.deny !== undefined || r.value.status !== 429) return
  const headers = r.value.headers ?? {}
  if (!Object.keys(headers).some(h => h.startsWith(LIMIT))) return
  const after = headers['retry-after'] ?? ''
  told.delete(`${pane} closed`) // a limit met again closes the account again
  const secs = /^[0-9]{1,9}$/.test(after) ? after : 'unknown'
  await tell($, pane, 'closed', ['closed', name, secs, orgOf(r)])
}

export const account = on => {
  // A hook that fails is skipped and the request goes on (API types, http.fetch), which would send
  // it on the login. So a failure before the request went out refuses it. After, the guard's own
  // .catch of the types replays what went out, and nothing is sent again.
  on('http.fetch', ($, e, next) => (next.origin.plugin === 'engine' ? engine($, e, next) : next(e))).catch(
    (_, e, next) =>
      next.called ? next(e) : { deny: "cockpit: the account mod's hook failed, so this request was refused." },
  )
}
