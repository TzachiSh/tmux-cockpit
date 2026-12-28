# The Claude mod

`mods/cockpit-events` is a Claude Code mod: a plugin of hooks that runs inside
Claude Code. It tells the cockpit what the settings hooks never hear: a main
turn's start, which lifts a pane a queued prompt left `done`, a turn that was
interrupted, and an ask the person left with Esc. It is the Claude
adapter of the agent-event schema
([cli.md](reference/cli.md#the-agent-event-line-v2)). `install.sh --hooks`
installs it beside the settings hooks (see Installing it). It also holds the
receiving half of the wake limit (see Wake limit), a tool that sends a
message to another session and wakes it (see Send tool), the account
mod, which sends a pane's model requests on the account the cockpit bills it
to (see Account switch), and the draft mark, which tells the account switch whether
the pane holds unsent or queued text a restart would lose (see Draft mark).

Its plugin name and its folder are both `cockpit-events`. Claude Code reserves
plugin names that start with `claude-` for Anthropic's own plugins.

## What it reports

The mod reports only what `examples/claude-hooks.json` cannot. The settings
hooks keep every other state change.

| Claude Code event | line handed to the core |
|---|---|
| `turn.complete` on the main loop, reason `aborted` (Esc or Ctrl-C) | `turn.end`, outcome `aborted` |
| `turn.complete` on the main loop, reason `error` (an API error) | `turn.end`, outcome `error` |
| `turn.complete` on the main loop, reason `answer` | `input.ended` |
| `turn.start` on the main loop | `turn.start`, which lifts `done` or `error` to `running`: a prompt queued during a turn runs its `UserPromptSubmit` at Enter, so the next turn it starts after `Stop` gets no settings hook, and without the mod reads `done` until its first tool call (#2799) |
| anything else: a refusal, a subagent's turn, any other event | nothing |

Settings `Stop` does not fire on an interrupted turn, so before the mod the
pane stayed `running` until the next prompt. The mod never sends `turn.end`
with outcome `answer`: a normal turn still ends through `Stop`, which knows
about background work (the #310 and #1561 hold). `input.ended` writes no `done`
and leaves `@cockpit_subs`, `@cockpit_bg` and `@cockpit_bg_ids` alone, so that hold stays
`Stop`'s.

Each line is one agent-event object, `schema_version` 2, with `agent` `claude`,
the pane from `TMUX_PANE`, the session id with its dashes taken out, and the
time in UTC. It carries no answer, prompt or tool text. `map.js` reads only
`reason` and `agentId` from the event, and the schema refuses any other key.

## Esc on a permission prompt

Esc on a permission prompt ends the main turn with reason `answer`, not
`aborted`, and no `Stop` fires: 12 of 12 rounds on Claude Code 2.1.330 (#1332).
Before `input.ended` the pane stayed on `needs-input` until the next prompt.

The mod sends `input.ended` at every main-loop answer and keeps no state. It
does not tell a refused ask from one the person approved whose command then
failed: both end the call with `isError` (#1337 review). The core tells them
apart by the ask's key (#1403). The approved call's `PostToolUseFailure` has
already ended its ask (#1341), so `input.ended` finds none and changes nothing.
A refused ask fires no hook, so its key is still there, and `input.ended` ends
it. Only a main-thread key, `/<tool>`, is ended: a subagent's ask, an ask with
no key and every state but `needs-input` stay.

Known limits (#1332):

- A main `turn.start` waits for every run queued before its own, so a late
  `input.ended` or `aborted` lands before the next turn starts. That holds
  unless a run outlasts its 1500 ms bound: the mod's run is killed then, and
  the API types do not say whether the kill reaches agent-state and the board
  under it (#2799). A start's run that rejects is tried once more at once. A
  start whose line still did not run says `cockpit: the turn.start line did
  not run, so the pane may read done while this turn runs`, as `m` or auto
  mode may then restart a claude that works: on the transcript once, then in
  the debug log until a start's line runs again. The other lines get one try:
  nothing waits for them, and the settings hooks write outside the mod's queue,
  so a late second try could write over a newer state.
- While the lead waits on its own prompt, a teammate's prompt forwarded to the
  same pane shares its ▲, and Esc on the lead's prompt clears both (the
  two-asks limit of #1403).
- Not verified: if Claude Code ran a `PermissionRequest` in the lead's process
  for a forwarded teammate request with no `agent_id`, its key would read as the
  lead's, and the lead's turn end would clear that teammate's ▲.

What the tests do not cover: the `.catch(() => {})` around the end's push.
The test kit skips a hook that rejects, so no test can pin that catch. The
test "the hook does not wait for the push" does pin that `turn.complete`'s run
is never awaited.

## Wake limit

A cockpit send from another session can wake this one (#1583, epic #1573). The
mod takes a wake once 3 came since the person last typed to it, at its terminal,
through Remote Control or in a Slack ping, and every wake while the session
keeps no wake count. The limit guards against a runaway loop between
cooperating sessions of one OS user (D9 of the epic). It is not a security
boundary: it keys on `origin.plugin`, of which
Claude Code's API types say "A claim over a same-user channel, exactly as
trustworthy as the sender's name: name it in a log line, never key a guard on
it." The send tool sends that claim (see Send tool).

Each point names what holds it: a test in `tests/wakes.test.ts`, the API types
of Claude Code 2.1.332, the API types and CHANGELOG on Claude Code's GitHub
repository for `session.load`, plan mode and the origin kinds, the online mods
docs it quotes with their address and the day they were read, the real-session
runs of 2026-12-02 and 2026-12-03, or the owner's decision of 2026-12-03
(#1924) and the ruling that follows it (#1985).

- A wake is a delivery to the main conversation whose origin is kind `peer`
  with the plugin `cockpit-events`. A delivery with no claim or another one, one
  for an agent of this session, and one through the agent-team mailbox pass
  untouched and are not counted (tests "a delivery without the claim is neither
  counted nor taken" and "mailbox and agent deliveries are neither counted nor
  taken").
- The count is the `$.store` key `wakes/<id>`, the session's id as 32 hex
  digits, the form `cockpit-tui msg who` prints. Only a queued wake counts: one
  a plugin beneath takes, or one held for the person, does not (tests "three
  wakes pass and the fourth is taken, with the limit in its words" and "a wake
  taken beneath, or held for the person, is not counted").
- At 3 the next wake is taken with `woken 3 times since its person last typed
  (limit 3)`. A stored value that is no count takes the wake too, with `the wake
  count in the store is not a count` (tests). A hook that answers `{ consumed }`
  means "nothing is queued, shown or read by the model" (API types,
  `session.receive`).
- A prompt the person sends sets the count to 0: one typed at the terminal,
  origin kind `composer`, one sent through Remote Control, kind `bridge`, and
  a Slack ping, kind `slack-ping` (tests "a typed prompt sets the count to 0,
  and the next wake passes", "a Remote Control prompt sets the count to 0, and
  the next wake passes" and "a Slack ping sets the count to 0, and the next
  wake passes"). The API types call `composer` "The user's own gesture at the
  terminal, as the engine stamped it", `bridge` "The user's message through
  the Remote Control bridge (a phone or web client)" and `slack-ping` "The
  session's owner pinging it from Slack." (Claude Code's GitHub repository,
  read 2026-12-02).
- That a Remote Control prompt resets the count is the owner's decision
  (#1924). Not measured: that a real Remote Control prompt arrives as
  `bridge`. The change rests on the API types.
- A Slack ping resets it too (#1985). Not measured: that a real Slack ping
  arrives as `slack-ping`. The change rests on the API types.
- A prompt of each of the other 13 origin kinds of the API types leaves the
  count (test "a prompt from any other origin leaves the count"), among them
  `auto-continuation`, "A programmatic follow-up to a user's UI action,
  user-initiated but not typed this turn". A prompt typed at the terminal
  writes no count where there is none (test "a typed prompt writes no count
  where there is none").
- A prompt that resets the count enters at once. Its reset joins the queue
  and nothing waits for it, so a wake that holds the queue never holds the
  person's prompt, and the reset waits behind a wake in flight, so it is never
  written over (test "a typed prompt enters while a wake waits, and its reset
  waits behind it", with a prompt typed at the terminal).
- A reset that fails keeps the count it could not set back to 0, and the
  prompt enters all the same. It says so in the debug log alone with `the wake
  count could not be set back to 0`, through `$.ui.log` with `to` set to
  `debug` (test "a reset that fails says so in the debug log, and the prompt
  enters"). The API types call that sink "the debug log alone, nothing on
  screen", and say "The debug log is `claude --debug` or the `--debug-file`;
  either way the line is led by the plugin's name" (UiLogSink). The way was
  ruled on #1985.
- The count starts at 0 when the session starts. A count already there stays,
  as after a reload (tests "session start makes a count of 0 where there is
  none" and "session start leaves a count that is there"). The API types say
  `session.start` "Fires once per process for each loaded plugin, before the
  first prompt, then once per fresh load of one (never `/clear`)".
- The start never waits for that write (test "a session start never waits for
  its count"). The write joins the queue, so a wake that comes as the session
  starts finds the 0 (test "a wake that comes as the session starts waits for
  its count of 0"). A store that cannot be written leaves the session with no
  count, and the session starts all the same (test "a session start that cannot
  write its count still starts, and its wakes are taken").
- A `/clear`, a `/resume` or a `/branch` goes on under a new session id. The API
  types say "`clear` is how a hook sees a `/clear`: the conversation ends, the
  process goes on under a new session id, and no `session.start` fires for it."
  The count of the id a swap binds starts at `session.load`, which "Fires when
  the conversation is about to be swapped: a resume, a clear, a branch or a
  rewind, the person's or a plugin's `$.session.load`", and there "`next(e)`
  resolves `{ id }` once the new one is bound", the id being "The session bound
  now, as `$.session.id()` answers." (API types, `session.load` and
  SessionLoadResult, `mods/types/claude-code.d.ts` on the main branch of
  https://github.com/anthropics/claude-code, read 2026-12-02). The CHANGELOG
  there adds the event in 2.1.333: "Added a `session.load` event for
  `/resume`, `/clear`, `/branch` and `/rewind` that a mod can veto". No page
  of the online mods docs names `session.load` (read 2026-12-02). Each bound
  id's count starts at 0 (tests "a clear, a resume and a branch each start the
  new id's count at 0" and "a clear ends the old session's count and starts the
  new one's"). A rewind binds the id the session had, and its count stays (test
  "a rewind keeps the count that is there"). A swap refused with `{ skip }`, or
  one whose `next` rejects, starts no count (tests "a skipped swap starts
  nothing" and "a swap that rejects is run once and starts nothing"). That
  start does not wait for its write either (test "a clear while a wake waits:
  the end waits behind it, and the new start does not"), and the write joins
  the queue (test "a wake that comes as a cleared session goes on waits for
  its count of 0").
- The `session.load` hook observes and has no `.catch`, so it can neither
  veto nor repeat the person's swap. A registration "without it a failed hook
  is absent" (API types, Registration). The online mods docs say that a hook
  with no `.catch` that "failed before calling `next`: Claude Code skips it,
  and the next handler runs in its place", and that one that "failed after
  `next` resolved: that result stands, and nothing runs a second time"
  (Handle a hook that fails,
  https://code.claude.com/docs/en/plugins/mods/events.md, read 2026-12-02).
  The types' remark on `session.load` gives a guard a `.catch` that refuses
  where `next` was not called, and this hook is no guard. It calls `next`
  first, so it fails only when `next` rejects: then the swap beneath runs
  once and no count starts (test "a swap that rejects is run once and starts
  nothing"). The docs do not name a failure after `next` rejected.
  `claude plugin validate` lists the hook as "gating hook without .catch:
  session.load", an info line and not a warning, as it lists `prompt.submit`.
  That is "one line for each hook that can refuse an action, such as `gating
  hook without .catch: tool.call`, which says whether that hook has a `.catch`
  handler" (Create a mod, Check what Claude Code reads from your mod,
  https://code.claude.com/docs/en/plugins/mods/create.md, read 2026-12-02).
  This hook refuses nothing: it only observes and hands up what `next` gave,
  so it carries none.
- A swap removes no count. The id it leaves loses its count at that id's
  `session.end` (test "a clear, a resume and a branch each start the new id's
  count at 0"). SessionEndReason has a word for a `/clear`, `clear`, and for a
  resume, `resume` ("another took its place"), and none for a `/branch`
  (API types). Whether `session.end` fires for the id a `/branch` leaves is
  not documented. In the real-session runs it did: each `/branch` removed the
  old id's key, and the settings `SessionEnd` hook gave the reason `resume`.
- The count goes when the session ends, for any reason, and the end waits for
  the delete (tests "the end of a session waits until its count is removed" and
  "a clear ends the old session's count and starts the new one's"). The delete
  is of the id that ends, which after a `/clear` or a resume is not the one the
  process goes on under (test "the end removes the count of the id that ends,
  not of the id the session goes on under"). It waits in the queue behind a
  wake in flight, so that wake's write cannot land after it and leave a count
  for a session that has ended (test "a clear while a wake waits: the end waits
  behind it, and the new start does not"). The whole `session.end` chain
  shares "One short wall-clock bound (1.5 s by default)" (API types,
  SessionEndInput).
- A wake that finds no count is taken, with `the session keeps no wake count`
  (test "a wake that finds no count is taken").
- Claude Code's built-in guard loads when "The machine has managed settings or
  a `managed-mcp.json` file" or "The session runs on `/login` credentials for
  a Team or Enterprise plan" (Know what happens by default,
  https://code.claude.com/docs/en/plugins/mods/admin.md, read 2026-11-29).
  Where it loads, a user's mod's hooks on the events of that page's table never
  run (Know which hooks of a user's mod don't run, same page). The table, read
  2026-12-02, does not name `session.load`. The mod used
  `classic.SessionStart` for this count until 2.1.333 gave `session.load`, and
  the table names `classic.<Event>`: one real-session run on 2026-11-30 with
  Claude Code 2.1.332 showed the debug line
  "cockpit-events: classic.SessionStart bypassed by cc-plugin-sec-default (tier user)",
  the guard's reason "this machine has managed settings", and after a `/clear`
  a session that kept no count. Three real-session runs on 2026-12-02, Claude
  Code 2.1.334 with claude-haiku-5-5, measured the `session.load` hook under
  the guard (#1583,
  https://github.com/TzachiSh/tmux-cockpit/issues/1583#issuecomment-7343911209):
  - The guard loaded in every run, "cc-plugin-sec-default@builtin seated
    outermost: this machine has managed settings", and no debug line said it
    bypassed a hook of the mod.
  - 27 swaps, 9 in each run, three each of `/clear`, `/resume` and
    `/branch`. In each one the new id's key went from absent to 0, the old
    id's key went, and one new debug line named `session.load` and none its
    bypass. The id of the key the mod started, the `session_id` of the
    settings `SessionStart` hook and the id `cockpit-msg who` lists for the
    pane agreed every time.
  - Each `/branch` ended the old id: its key went, and the settings
    `SessionEnd` hook gave the reason `resume`.
  - `/rewind`, measured in two of the runs, kept the id and the count of 1,
    with one new debug line naming `session.load`. The first run's script
    took the "(current)" row of the rewind list, which rewinds nothing.
  - After an exit and `claude --resume` the key was 0 again, from
    `session.start` of the new process, not from `session.load`.
  - A send after the last swap woke the session in every run, its count going
    from 0 to 1. The session read the message in 1 of the 3 runs: running the
    fetch line is the model's choice.
  - Those runs did not try `/btw` or a plan's swap. One real-session run on
    2026-12-03, Claude Code 2.1.334 with claude-sonnet-5-5 under the guard,
    ran `/btw` (#1925,
    https://github.com/TzachiSh/tmux-cockpit/issues/1925#issuecomment-7361792829).
    The side question ran, no `SessionStart` hook fired, no new debug line
    named `session.load`, and the session's id and its count of 3 stayed. So
    on 2.1.334 a `/btw` is no swap. A plan's swap is the one thing not run
    (see below).
- Two wakes at once at a count of 2 cannot both pass: each read of the count
  and the write after it run in one queue (test "two wakes at once at a count
  of 2: one passes and one is taken"). A reload starts a new queue: at a
  reload "`register` runs again in a fresh environment" (plugin-authoring
  reference, Developing one).
- Only this session writes its key. The online mods docs say "Local sessions
  on your machine that run your mod share one `$.store`. A `get` followed by
  a `set` isn't atomic." and advise "Give each item its own key" (Save from
  more than one session, https://code.claude.com/docs/en/plugins/mods/interface.md,
  read 2026-11-29).
  The API types call `$.store` "This plugin's own key-value store, kept between
  sessions and hot reloads", and say its values are JSON data.
- When the count cannot be read the wake is taken, with `the wake count could
  not be read` (test "a count that cannot be read takes the wake"). A failure
  after the wake was queued leaves it queued once and not counted (test "a
  count that cannot be written leaves the queued wake as it was"). Both go
  through the registration's `.catch`: a failed hook is skipped "unless its
  registration's `.catch` handler answers in its place" (plugin-authoring
  reference, Developing one).
- A wake whose delivery beneath never answers holds the queue. Its hook does
  not run out of time, since its budget is "on the clock that stops while the
  code waits on `next` or `$`" (API types, Registration). A later wake waits
  in the queue on its own budget, 10 s (API types, HookBudget), and then the
  `.catch` takes it with `the wake count could not be read`. So while one
  delivery is stuck, every later wake is taken, until the module reloads. Not
  tested.
- A wake taken that way still takes its turn in the queue once the stuck
  delivery answers, and when the count it reads is below the limit it calls
  `next` on a dispatch the engine has already settled. The docs do not say what
  such a call does, and no test here can hold it (#1682). Its `next.signal` has
  aborted by then ("this hook ran out of budget", API types), and the mod does
  not check it: a check that no test can prove is left out.
- A count can outlive its session, or a live session can lose it, in these
  cases. None is tested.
  - A session that crashes keeps its count, and nothing removes it.
  - A delete held behind a wake whose delivery never answers misses the end's
    bound, and the count stays.
  - A session that stops running the mod while it lives, the mod disabled or
    unloaded, keeps its count. Its wakes then pass with no limit, while the
    send tool reads the count as a session that counts its wakes. The API
    types name no hook a mod runs when it is disabled or unloaded in a running
    session. The nearest they come is a pane whose plugin unloaded: it "is gone
    before the hooks hear of it, and its opener's hooks do not run" (API types,
    PaneCloseOrigin).
  - A session open in two processes at once, resumed in a second while the
    first runs, shares one count. The first to end deletes it, and the other
    then takes every wake.
  - A session resumed after a crash starts from the count the crash left, since
    a start keeps any count it finds.
  - The id a `/branch` leaves would keep its count if no `session.end` fired
    for it. On 2.1.334 one fired after every `/branch` the runs made (see
    above).
  - A plan's swap too: `session.load` is "Raised where `/resume`, `/clear`,
    `/branch`, `/btw`, `/rewind` or a plan swaps this process's own" (API
    types). Which id it binds, and whether `session.end` fires for the id it
    leaves, is not documented, and no real-session run tried it. It stays a
    documented limit. The plan approval's "clear context" option is hidden
    unless `showClearContextOnPlanAccept` is true (CHANGELOG 2.1.81, "Changed
    plan mode to hide the 'clear context' option by default", read
    2026-12-02). Reaching it also takes a model turn in plan mode and keys that
    no doc names. The hook reads only the id `next` hands up, so it treats
    every swap alike. `/btw`, which the types name too, is no swap on 2.1.334
    (see above).
  - A plugin's `$.session.load` whose note a hook denies "rejects after the
    swap, which stands" (API types, `$.session.load`). There `next` rejects
    though an id is bound, so that id keeps no count and its wakes are taken.

## Send tool

The mod gives Claude one tool, `send`, listed as `mcp__cockpit-events__send`
(#1583). One call sends a message to another session of the tmux server and
wakes that session with one line. The board's `cockpit-tui msg send` stores the
message and checks the sender, the receiver and the summary ([Messages between
sessions](reference/states.md#messages-between-sessions)). The mod adds the
receiver's wake count, read before the send, and the wake.

Each point names what holds it: a test in `tests/send.test.ts`, a block of
`tests/run.sh`, the API types and the plugin-authoring reference of Claude Code
2.1.332, or the online mods docs it quotes with their address and the day they
were read.

- The tool is registered at `session.start`, with the input `to`, `summary_file`
  and `body_file`. Its description names `scripts/cockpit-msg` and the argument
  `who`, which lists the sessions that can receive, each line a name, a
  description, a project, a folder and a session id (#3064). It says that `to`
  is the name, `<project>/<name>` for one in another project (#3110), or the id
  when the name is empty. It says the board refuses a
  summary it cannot take and the tool's error names why, and that a session woken
  3 times since its person last typed, or one that keeps no count, is not sent
  to. The 3 is `LIMIT` of `hooks/wakes.js`, the receiver's own limit (test
  "session start registers the send tool, with how to list who can receive").
  The start waits for the registration (test "a session start waits until the
  send tool is registered"). The API types say of `session.start`: "The first
  is awaited: a `$.tool.register` is listed by turn one."
- The description shows cockpit-msg's path raw, the plugin's folder and then
  `/../../scripts/cockpit-msg` between backticks, so a folder with a space or a
  quote in it reaches the model as a path it must quote itself. The board quotes
  the path a fetch line names, cockpit-msg's own (#1751), by the rule of `shq`
  in `scripts/lib/fmt.sh`, and a copy of that rule in the mod would be a third.
  What a model runs from such a path is not tested.
- A registration that fails fails the start hook after it has queued the count's
  write and before it calls `next`. So the session starts without the tool, and
  its count starts at 0 (test "a session start whose tool registration fails
  still starts, and its count starts at 0"). The online mods docs say of such a
  hook: "It failed before calling `next`: Claude Code skips it, and the next
  handler runs in its place" (Handle a hook that fails,
  https://code.claude.com/docs/en/plugins/mods/events.md, read 2026-11-29).
- It is served at `tool.run`, which "stands behind PreToolUse and the permission
  check, so ask rules hold" (plugin-authoring reference, Tools and agent types
  the model can call). One real-session run on 2026-11-30 with Claude Code
  2.1.332 and Code Mode on, each call made from Code Mode code, measured whether
  it asks, and no CI test does. In auto mode it asked for nothing on any of one
  session's 8 calls. In default mode it asked.
- The API types do not say whether Claude Code checks a call's input against the
  tool's input schema. So a `to`, `summary_file` or `body_file` that is no
  string is refused before anything runs, with "The message was not stored."
  (test "input that is not three strings is refused before anything runs").
- `to` is turned into a session id first, by `scripts/cockpit-msg to <to>`, with
  a 10 s bound. Its second line is that pane's name as this session's project
  writes it, which the answer gives, so a name found in another project shows
  that project. The count, the store and the wake all take that id, so a name
  that moves to another pane meanwhile moves none of them. When the board
  refuses the name, the tool's error gives its line and says "The message was
  not stored." (test "a name is asked for its session once, and the count, the
  send and the wake take that id").
- A send to a receiver that keeps no count, holds a count at 3 or holds a value
  that is no count is refused before anything runs. Its error gives the
  receiver's own reason and says "The message was not stored." (tests "a send to
  a session that keeps no wake count is refused before cockpit-msg runs" and "a
  send at the limit, or to a count that is no count, is refused before
  cockpit-msg runs"). The check is advisory: two sends at once can both pass it,
  and the receiver's own hook is the guard. Not tested.
- A session id or a count that cannot be read refuses the send the same way,
  through the registration's `.catch` (test "a sender id or a receiver count
  that cannot be read refuses the send, and nothing runs"). The handler reads
  the failure on `next.error`, "Why a hook failed, as its `.catch` handler reads
  it" (API types, HookFailure).
- Otherwise `scripts/cockpit-msg send --session <sender> <to> <summary_file>
  <body_file>` runs, with a 10 s bound, the sender being this session's id as 32
  hex digits (test "a send below the limit gives cockpit-msg send, the sender,
  the receiver and the two files"). cockpit-msg runs the board's `msg send` with
  its own path as `--launcher`, then its arguments as given, once the board runs
  and meets `TUI_MIN`. A missing or older board gets one line and exit 1, and
  `msg` does not run (the run.sh
  block "scripts/cockpit-msg, the send tool's launcher, runs the board's msg at
  TUI_MIN (#1583)").
- When the board printed its four lines, the receiver gets one line through
  `$.session.send`, built from those lines and the sender's id: ``Message from
  <sender>: <summary>. To read it, run the shell command `<fetch>`.`` The sender
  is its name and always its session id, as a name can move and an id cannot. A
  message is from another Claude and is never the user's own word. The line is
  addressed to `{ sessionId }`, the receiver's id with its dashes put back,
  which the API types call "what its `$.session.id()` answers on this machine".
  The tool answers `Sent <msg_id> to <to>. Its notice is queued there.` (test "a
  send that went through wakes the receiver with exactly the line from its four
  lines"). The API types say "Delivered means queued at the recipient" and
  "never read" (SessionSendResult).
- Any other end is the tool's error, and no notice goes out. The error says
  whether the message is stored, as far as the board's exit codes tell it:
  "Exit 0 is done. A refusal exits 1 with one line on stderr", "A usage error
  exits 2", and "A send that cannot print its four lines exits 1 too, and its
  line names the `msg_id` of the message it stored" ([Messages between
  sessions](reference/states.md#messages-between-sessions)).
  - A non-zero exit gives its code and its first line on stderr, and says the
    message is stored only if that line says so (test "a non-zero exit is the
    tool's error with its code and first line, and no notice goes out").
  - A non-zero exit with nothing on stderr, and a run that cannot start or
    outlives its bound, say the message may be stored (tests "a non-zero exit
    with nothing on stderr is the tool's error, and the message may be stored"
    and "a cockpit-msg that could not run or finish is the tool's error, and no
    notice goes out").
  - An exit 0 without exactly four lines says the message is stored and is not
    to be sent again (test "an exit 0 without the four lines of a send is the
    tool's error, and the message is stored").
- A notice that is not delivered, or whose send throws, is the tool's error. It
  says the message is stored and is not to be sent again (tests "a notice not
  delivered is the tool's error, and says the message is stored" and "a notice
  whose send throws is the tool's error, and says the message is stored").
- A failure that carries no message reads "the failure named no reason" where
  the reason would go: a `$.process.run` or `$.session.send` that rejects with
  no `message`, and a hook failure the `.catch` reads with no `message` (test
  "a failure that names no reason says so"). The API types give no shape for
  what a `$` call rejects with: `$.process.run` "Rejects when the command cannot
  start or is still running then". HookFailure's `message` is optional, "absent
  for a timeout with nothing rejected". The kit cannot play such a failure, so
  that test hands the tool's hooks a `$` of its own.
- The send tool outlives the sender's own `/clear`, `/resume` and `/branch`,
  though it is registered at `session.start` and none fires for a `/clear`.
  The API types do not say so. Their `tool.register` entry says nothing on what
  a swap does to a registered tool. On registering they say "A name registered
  again is replaced. Rejects until the session binds, at `session.start`" (API
  types on Claude Code's GitHub repository, read 2026-12-02). One real-session
  run on 2026-12-03 with Claude Code 2.1.334 and claude-sonnet-5-5 under the
  built-in guard measured it, and no CI test does (#1925,
  https://github.com/TzachiSh/tmux-cockpit/issues/1925#issuecomment-7361792829).
  After each of the three swaps the sender's next send called the tool, the
  board stored the message and the receiver was woken, its count going from 0
  to 1, then 2, then 3. The run found no way to read the tool list without a
  model turn, so the proof is those three calls.
- Not documented, and not tested: a send to the sender's own session, which
  the board takes.
- cockpit-msg's run gets the session's `TMUX` and `TMUX_PANE`. The real-session
  run of 2026-11-30 measured it, and no CI test does. The board refuses a send
  unless `TMUX` is set and `TMUX_PANE` names the pane that publishes the
  sender's session ([Messages between
  sessions](reference/states.md#messages-between-sessions)), and that run's
  first send, with Claude Code 2.1.332, went through.
- Under Claude Code's `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB`, cockpit-msg's run gets
  no `XDG_STATE_HOME`, and neither does the Bash tool that runs the receiver's
  fetch line. The first real-session run of 2026-12-01 with Claude Code 2.1.332
  measured both, and both still reached the tmux socket (#1751). cockpit-msg
  takes the store's folder by `scrub_state` in `scripts/lib/hook.sh` before
  the board runs, and `scrub_state` acts only when it sees that variable. The
  second run that day, with this change (run script sha256 24b26270), measured
  that it does in the Bash tool: a sender without the scrub and a receiver
  under it kept one store
  ([Messages between sessions](reference/states.md#messages-between-sessions)).
  Not measured in a real session: a sender under the scrub with a receiver
  without it, and whether the variable reaches the send tool's
  `$.process.run` child. No test covers either direction, and no CI test runs a
  real session.

## Name tool

`mcp__cockpit-events__name` (#3112, `hooks/name.js`) is how a Claude names its pane and says what it does now.
Its `name` and `description` are both required, with the form and the length of each in the schema. It runs
`scripts/cockpit-msg name`, which holds the rules ([states.md](reference/states.md#a-pane-an-agent-named)), with the
`CLAUDE_PID` of `$.process.hookEnv()`, as that command names a pane only for the pane's own Claude. The answer
is the name the pane got, which can have a number, or the board's line that says why not (test "the name tool
runs cockpit-msg name for its own claude, and a refusal names why").

- It is registered with `isDeferred: false`, so a Claude sees it without a search. The API types say of
  `tool.describe`: "a plugin's `$.tool.register` tool whose spec says `isDeferred: false` is kept in front". Its text and
  schema are about 700 characters in each session.
- It refuses a subagent's call, by the call's `agentId`.
- The API types do not say whether Claude Code checks a call against the schema, so the tool tests that both
  are strings, and the board the rest.

## Account switch

What a user sets up for a switch, what it does for them and the refusals they may see are in
[docs/accounts.md, Switch through the account mod](accounts.md#switch-through-the-account-mod).
This part is how the mod takes the switch.

`hooks/account.js` (#1817) sends a claude's model requests on another account
with no restart. It reads the account from the pane's `@cockpit_bill` and the
path of its setup-token file from `@cockpit_bill_file` (docs/accounts.md,
An account's setup-token), which `cockpit-tui accounts switch` writes. The mod's
`http.fetch` hook reads both with one tmux call at each engine request that is
exactly `POST /v1/messages`. A model request on a pane with no bill goes on to
the engine as it came, its `authorization` included. Under tmux every
model request, billed or not, waits on that tmux call, bounded at 1500 ms. When
the call fails or tmux answers with an error, as for a `TMUX_PANE` that names a
closed pane, the mod cannot tell whether the pane has a bill, and refuses the
request through the hook's `.catch`, on a pane with no bill too.

For a billed request it drops `authorization` and `x-api-key`, sets
`authorization: Bearer <token>` and keeps every other header. It first runs the
checks whose refusals docs/accounts.md lists, and sends nothing when one fails. It
reads the token file between two runs of `agent-state token-kept`, which runs
`cockpit-tui accounts kept` on the file and its folder, links not followed. The first run names the
account too, and gets a word for its login after the sig. The
rule is `refusal` in tui/src/fleet/accounts_token.rs alone, which `accounts switch`
asks too before it bills a pane. A file whose sig from `accounts kept` differs
after the read from before it is refused. Any answer of `agent-state token-kept`
but an exit 0 with one line that starts `file|`, or an exit 1 with one line, the why,
refuses the request with `the token file could not be checked` and why (`kept` in
mods/cockpit-events/hooks/account.js).

No check before the send can tell a dead token in the setup-token shape, so its
first request goes out. A switched response of 401 marks the file refused in
the mod's `$.store`, under its path and its sig from `accounts kept`, so a file
that is written again is a new key. When the store cannot keep that mark, the deny
says so, and the next prompt goes out on that token once more. A hook
that fails before the request went out refuses it through the hook's `.catch`,
since a hook that fails is skipped and the request would go out on the login
(API types, http.fetch).

What the mod saw goes to the cockpit through `agent-state account-mod <pane>`,
awaited with a 1500 ms bound, on its own pane alone. Into `@cockpit_bill_mod` it
writes `loaded` at the first engine request its `http.fetch` hook gets, and again when
the mark was lost (below), and
`held` at the end of a main-loop turn the model answered when it has got none
since the session started, and into `@cockpit_bill_said` `on <account>`
after a request went out on a token and `refused <account> <why>` when it
refused one. A bill that names no account is refused with no mark, since
agent-state takes no such name and writes nothing. `closed <account> <seconds>|unknown <org>|-`
says a plan limit was answered on the token (`limited`, #3089), and which organization the answer's
`anthropic-organization-id` header names. It writes no option:
`cockpit-tui accounts closed` keeps it in `accounts/<account>.closed`
([reference/states.md](reference/states.md)), as it holds for every pane.
`token <account> <org>|-` asks whose the token is (`foreign`, #3088), and writes `on` or `refused` in
`@cockpit_bill_said` itself, so an answer waits for one call. `cockpit-tui accounts whose` decides it,
and writes it in the log. An exit of 6 with why on stdout is another account's token. The mod marks it
refused in the store, and in its memory for a store that cannot, under the file's key and the word for
the account's login that `token-kept` gives with it. It asks once for each organization, file and login
while the claude runs, and answers that come together share one ask. So a new login asks again, and a
refusal ends with the login it was made for. Any other failure refuses nothing, and the next answer
asks again.

Before any word writes, `account-mod` asks cockpit-tui's launch gate, the rule
the hooks ask (`hook launch`, #1992, #2797). A claude -p that a turn's Bash
runs inherits the pane's `TMUX_PANE` and loads the mod too, so without the gate
its `loaded` would name itself on the pane and its `held` would drop the pane's
bill. Under such a claude each word writes nothing, prints `agent-state
account-mod: a nested claude marks nothing on the pane it inherited, so <word>
was not written` and exits 3. So does each word of a claude that a restart or an account switch
replaced, with `a restart put another claude in <pane>` (#3070): the gate prints the test that each
tmux call of `account-mod` starts with, and tmux drops the call when it fails. The mod in that claude then runs no more marks
for the pane and says nothing of its own for it: its `loaded` is not tried
again, and its `held` reads no bill again and says no bill dropped. Its
requests still go on the account the pane is billed to, as the pane's own do,
and a token it refuses is still refused to that claude. A gate that fails, as a
walk that cannot read a process does, writes nothing: `account-mod` prints why
and exits 2, with the fix for a board older than the plugin or on another hook
ABI. A session that starts while the board is on another hook ABI gets no
`loaded` mark at first. After `make tui` the hook of its next prompt names the
claude on the pane, and the mod writes the mark at the request that follows.

agent-state writes `loaded` as `loaded <pid>:<start>`: the claude process the
mod runs in, and that process's start time (#2290, #2646). The mod names its claude
by the `CLAUDE_PID` that `$.process.hookEnv()` gives, the variables "as its
command hook gets them", which `$.process.run` sets none of (API types of Claude
Code 2.1.330, `process.hookEnv`). It passes that one value as the run's `env`,
which is "set over the host process's own environment", so a `CLAUDE_PID` its
claude inherited from a claude that started it does not count, and it passes it
empty when `hookEnv` gives none. So the mark names the claude the mod runs in
even when the mod's first engine request comes before that claude's
`SessionStart` hook, and that hook keeps a mark that names its own claude while it
drops the rest of the bill. agent-state has `cockpit-tui accounts claude` read that
process's start time. The mod sends the bare word, and its own record of the mark
keeps it. With no `CLAUDE_PID`, or an empty one, `account-mod` prints
`agent-state account-mod: CLAUDE_PID is not set, or names no claude that /proc shows above this process, so loaded was not written` and
exits 1, and with one that names no process whose start time can be read,
`agent-state account-mod: CLAUDE_PID "<pid>" names no process whose start time can be read, so loaded was not written`.
A board that `lib/tui.sh` refuses, or one older than the plugin, writes no mark
for any word: `account-mod` prints why and exits 2. When `hookEnv` rejects, no run is made.
The mod says each as it says any write that failed (below). The switch takes the mod's way only while the pane's claude is the
process the mark names (docs/accounts.md).

A pane holds one mark, and two claudes can share a shell, one stopped with ^Z
(#2969). A prompt in the one that `fg` brought back drops the other's mark, and
the other's end drops the mark and the name too. So the
call that reads the bill at each model request reads `@cockpit_bill_mod` and
`@cockpit_claude_pid` too. When the hooks last named the mod's own claude there,
or name none, and the mark is not that claude's, the mod writes `loaded` again, beside the request, one
write at a time. A write that fails is tried again at the next model request, unless Claude Code never
gave the mod its claude's process.
agent-state writes it only for a claude in front of its terminal
(`accounts claude %N`). For any other it prints why, as `agent-state account-mod:
another program is in front in its pane, so loaded was not written`, and exits 5,
which the mod says nowhere. When tmux or the pane's process cannot be read it exits
1, and the mod treats that as any write that failed.

`account-mod` writes on the named pane alone. For a pane that is not
`%<digits>`, an account with a character other than letters, digits, `_` and
`-`, a `refused` with an empty why or one holding a control character, or any
other word or argument count, it writes nothing, prints its usage on stderr
and exits 1.

The `loaded` write starts at the session's first engine request, and no request
waits for it: the request goes on beside it. The main turn's end awaits it in
`accountTurn` before anything else, so the mod's own turn end never reads past
it. Auto mode's Stop hook reads the mark at that end too, and nothing orders it
against the mod's `turn.complete`: the mark is in place for it when the write,
bounded at 1500 ms, ends while the model answers that first request. Every
engine request counts, `count_tokens` and a pane with no bill too: a pane on its
login needs the mark, or its first switch by hand restarts it. An agent-state that fails or hangs holds up no
request. Its failure
goes to the debug log alone, and the main turn's end, after it awaits the write,
tries it once more, never in a request path. A retry that fails too is said on
the transcript, once per pane, with `So m restarts %N until a model request writes
it.` after its why, or `So m restarts %N.` when Claude Code never gave the mod its claude's
process, as a switch by hand restarts a pane with no `loaded` mark. Auto
mode leaves such a pane (#2975). A retry that writes the mark
says nothing. A `held` comes only before that first request, which then writes
`loaded`. The mod also keeps, per pane, whether its hook has got an engine
request since the session's start. At a main turn's end (`turn.complete` with no
`agentId`) on a pane that has got none, a turn the model answered
(`TurnCompleteReason` `answer`, API types) writes `held`, from `accountTurn`
alone, and agent-state then also unsets the pane's `@cockpit_bill`,
`@cockpit_bill_file` and `@cockpit_bill_said`. agent-state writes each of the four
sets twice with `-q`, as tmux's format time limit can cut an option's name and
lose that set while one call takes one cut, and then checks them through
`cockpit-tui panes` (#2774). It exits 1 with
`agent-state account-mod: %N's <options> did not take held's write, so held did
not land`, naming the options and none of their values, or
`tmux lists no pane %N, so held was not written`, and 4 with the check's own
words before `, so held could not be checked` when the check cannot run. A bill
it drops is said on the transcript, in the line docs/accounts.md gives. A `held`
that agent-state did not confirm may still have dropped the bill, so the mod
reads the bill again then and says a bill gone by then the same way. When that
second read fails, it says `cockpit: the account mod could not read %N's bill
again after its held mark, so a bill that held dropped is not said`, on the
transcript once per pane, then in the debug log. A read of the pane or the bill
that fails before the mark writes no mark and says
`cockpit: the account mod wrote no mark at this turn's end: its read of the pane
or the bill failed`, on the transcript once, then in the debug log. A turn that
was interrupted, refused or ended on an error may have sent no request, and
writes nothing. An answered turn may send none too: a `turn.step` hook can
answer without the model (API types, `TurnCompleteFields.usage`), and no doc
says whether a local command such as `/cost` ends a turn. So one engine request
in the session keeps the pane `loaded`: such a turn after it writes nothing, and
before it the claude has sent nothing, so the restart a `held` brings loses no
conversation. `held` is the built-in guard's mark: where Claude Code's built-in
guard loads, only its organization's mods get the engine's own requests
(code.claude.com/docs/en/plugins/mods/reference.md, "Fields on Claude Code's own
http.fetch requests"), so this mod's bill would change nothing. `turn.complete`
still reaches the mod there, as a run with the guard seated showed, whose
debug log has the mod's `turn.complete` and no `http.fetch` of it. The mark
rests on a guess no doc states: a session's first turn the model answered sent
at least one engine request. Claude Code 2.1.339's debug log shows one before
each answered turn's end. A session start writes no mark, so a claude that has
sent no request yet has none.

A mark that agent-state did not write is said on the transcript, but for the
`loaded` write's first try, through `$.ui.log`. The API types of Claude Code
2.1.339 give that line as one "drawn like a system notice", dim and not sent to
the model, which the debug log also has. It goes through `$.session.redact`, and
names the mark's first word and its option, never the account or the why:

- A run of agent-state that rejects: `cockpit: the account mod's <word> mark,
  <option>, was not written on %N: agent-state account-mod was refused, did not
  start or timed out`. That text is fixed. The API types give `$.process.run`
  a rejection when the command "cannot start or is still running" at its
  timeout, and a hook's `{ deny }` rejects it with any reason (`ValueOrDeny`).
  They give the rejection no shape to tell these apart, and its message could
  hold the argv, whose account `$.session.redact` does not mask, as it masks
  credentials only. The fixed text still tells a rejected run apart from an
  exit. For `held` it says `may not have been written` in place of `was not
  written`, as a run still going at its timeout may have written the mark
  (#2774).
- An exit but 0: `... was not written on %N: agent-state account-mod exited
  <code>: <the first line of stderr>`, or "nothing on stderr". agent-state's
  account-mod writes only its fixed usage line, its `loaded` lines for a
  `CLAUDE_PID` it cannot name a claude by (#2646), the line of any word for a
  board it cannot run or a launch gate that fails, with the fix where there is
  one (#2797), or bash's own error when its source of `lib/pane.sh` or
  `lib/tui.sh` fails. Its exit 3, a nested or a replaced claude's, is said nowhere by the
  mod (above). `held`'s exits 1 and 4, its `lib/tmpdir.sh` line among them,
  are in the paragraph on `held` above.
- A `loaded` write whose `$.process.hookEnv()` rejects, which it does when it
  cannot make the plugin's data folder (API types): `... was not written on %N:
  Claude Code's hookEnv was refused or failed, so no CLAUDE_PID names this
  claude`. That text is fixed, and no run of agent-state is made (#2646).
- A `held` agent-state wrote and could not check, its exit 4:
  `cockpit: the account mod's held mark, @cockpit_bill_mod, could not be checked
  on %N: agent-state account-mod exited 4: <the first line of stderr>` (#2774).
- A line that `$.session.redact` rejects: `... was not written on %N: its why
  could not be masked`, with no stderr in it.

`register.js` does not catch what `accountStart` rejects with, so Claude Code
reports that hook's failure by name (API types, the events' hook failures).

A session start with no `TMUX_PANE` says
`cockpit: the account mod writes no mark: TMUX_PANE is not set` in the
debug log alone, "nothing on screen" (API types, UiLogSink), as outside tmux no
switch reaches the claude.

A mark that was not written is tried again the next time it is due: `loaded` at
the next engine request, `held` at the next main turn's end that writes it, `on`
and `refused` at the next request that writes them. Its failure is said on the
transcript once per pane and mark word. Each failure after that goes to the
debug log alone, until a write of that word succeeds on that pane. The debug log
has every one of these lines, as the transcript's lines go there too (API types,
UiLogSink).

The token lives in the module's memory for one request. It never goes in a tmux
option, an argument, the environment, a file or a log. The deny and each why go
through `$.session.redact` first. A why that redact rejects is replaced by `its
why could not be masked`, in the deny and in the `refused` mark alike. The
account's name goes to agent-state as the bill names it, unredacted:
agent-state takes only letters, digits, `_` and `-`, a name holds no secret,
and a redacted name would no longer match its account.

## Draft mark

`hooks/draft.js` writes `@cockpit_draft` on the mod's own pane, for the
account switch: auto mode restarts a pane only while the mark reads `0`, and
the switch by hand and the board's `m` ask first otherwise
([accounts.md](accounts.md), #2673). Claude Code's settings hooks and status
line give no text the person has not sent: `UserPromptSubmit` runs only once
a prompt is submitted (code.claude.com/docs/en/hooks). A mod's `prompt.edit`
fires on each edit of the person's draft, and `prompt.change` on what no edit
did: a submit or a clear that empties the box, a recalled history entry, a
plugin's fill (API types, `prompt.edit`, `prompt.change`). The built-in
guard passes over neither: its list of a user's hooks that do not run holds
no `prompt.*` event but `compose`, `section`, `context` and `attachment`
(code.claude.com/docs/en/plugins/mods/admin.md, "Know which hooks of a
user's mod don't run").

The mark is `0 <pid>:<start>` while the box is empty and `1 <pid>:<start>`
while it holds text or a sent prompt is counted (below), naming the claude
the mod runs in by the `CLAUDE_PID` that `$.process.hookEnv()` gives, as the
account mod's `loaded` mark does. It holds no text. At the session's start
the mod writes the box as it stands
(`$.prompt.read()`), since a start also comes at an enable or a reload with
text in the box. Then each edit writes the box it leaves, and each
`prompt.change` but one of kind `clear` the box as it stands. A clear keeps
the mark: the kind covers "a submit took the draft, a clear, a stash" (API
types, `PromptChangeOrigin`). The prompt the person sends, typed, through
Remote Control or as a Slack ping (the wake limit's own list of origins), is
counted, as below, so its `0` comes from its own turn start's line alone
(#2862). One whose hooks beneath reject, or whose dispatch aborts first,
still starts its wait. A box
read, at the start or after a turn start, writes nothing when an edit, a
change but a
clear, or an unload came while it ran, as that one marked a newer box. A clear
marks nothing, so a read it came during still writes the box it read. An
unload of the plugin (`session.end`, reason `unload`) unsets the mark, and its
end waits for that write.

A prompt the person sends while a turn runs (`prompt.submit` with a `turnId`)
waits in Claude Code's queue: it goes into the running turn, or starts a turn
of its own once that turn ends, after its Stop hooks (#2806). A prompt sent
with no turn running starts its own turn, or none, as `/cost`, an empty prompt
or one stopped with Escape before its turn started does, so it is counted too,
and the mod waits 10 s from its submit for a main turn to start. With none
started by then, the count goes and the mod asks once for the retry below: no
Stop's auto run left the pane, so only a spent mark of its own claude runs
one. The `UserPromptSubmit` settings hooks set the pane `running`
too, but tmux may answer that write late, after a `0` written at the submit,
and with no settings hook nothing sets it before the start's line, so the
submit writes no `0`. A restart while a prompt waits would lose it, so the
mark is `1`
while such a prompt is counted, whatever the box holds: `1` is text of the
person's that a restart would lose, typed or queued. The mod counts each
prompt by its text, held in memory alone and never written, logged or kept,
and writes its `1` before the prompt goes down, as its turn may start first. A
prompt the hooks beneath dropped is taken off. A main turn's start whose text
is a counted prompt's takes that one off, and a notification's or a peer's
turn takes none: in Claude Code's logs 21 of 23 queued prompts' turns held
their text unchanged. The prompt goes off the count at the start, but the mark
keeps its `1` until the start's own `turn.start` line has run, as that line
sets the pane `running`: a `0` that landed first, with the pane still `done`,
would let the Stop's auto run restart the turn the prompt just started. A start
whose line did not run puts the prompt back on the count, so the `1` stays and
that turn's own end waits and lets it go, as below. An unload meanwhile keeps
the `1`. A main turn's end with one counted notes the turns
started so far and, once the hooks beneath it ran, waits 10 s
(`$.clock.after`) for the turn the prompt starts: in the logs the queue went
out after the Stop hooks, a queued prompt's turn 0.04 to 2.82 s after them.
The mod sees no event once the Stop hooks end, as the built-in guard passes
over a user's mod's `classic.Stop` hook (see Wake limit), so the wait may
start before them. 10 s is twice the slowest of 119,047 Stop hook runs in
Claude Code's logs on 2026-12-23, 5.02 s. 11 of those runs took over 4 s, 6
over 5 s, and the 99.9th percentile was 1.63 s. With no main turn started by
then the count goes. A prompt that went into the turn starts no turn, and no
row of the mods API tells it from a notification that went in, as the API
types name both the engine's (`PromptAttachmentOrigin`). A wait that ends with
a compaction of the main conversation (`session.compact`) running, or after
one ended or a prompt was counted during it, waits once more: a queued
`/compact` starts no model turn, and a prompt sent at idle starts its own a
moment later. A compaction's end starts no wait, as an automatic one inside a
running turn would let the count go mid-turn. The session's start and an
unload empty the count. Each change of the count reads the box again, through
the same read, so a read already running writes nothing.

A count that a turn end's wait lets go is most often a prompt that went into
the turn. The Stop's auto run found the mark at `1` and left the pane, and
nothing runs auto mode again until the next turn ends. So once the wait's `0`
is written, and only when the mark reads `0`, the mod runs
`agent-state request auto %N`: the Stop's own account-auto
(`panestate::auto_start`), started by tmux's `run-shell` outside this
claude, which a restart ends, when the switch is set and the pane reads
`done` or `error`, as a turn may have started since. account-auto tests the
pane once more in the restart's own tmux call. A
request that fails is tried once more at once. A second failure, or a
`TMUX_PANE` read that rejects, is said through `$.ui.log`: on the transcript
the first time while `@cockpit_switch` reads `auto`, and again after a request
that went through or a new session, else in the debug log. A `0` write that
fails twice, or a box read that rejects, asks for nothing, and is said as any
failed write or box read of the mark is.

A `1` may also have made auto mode leave the pane on its closed account as
spent (#2673), and nothing runs auto mode on it again until its next turn end
or its account's next closing edge. So an edit, or a change but a clear, that
empties the box over a `1` writes the `0`. 10 s after that write, with no
edit, change, unload or change of the count since and the mark still `0`,
the mod runs `agent-state request retry %N`: the same run, which also runs
only while the pane's spent mark names its own claude
(`panestate::auto_when`), tried and said as the auto request is. The wait
runs outside the write queue, so a `1` typed meanwhile is written at once and
a person who empties the box to type anew gets no restart. It also lets a
spent mark auto mode writes after it read the `1` land before the retry. A `0`
written at a turn's start or the session's start asks for none, and so does a
`0` asked after a `1` whose failure the mod already knew, a `0` that fails,
and a nested claude's. A prompt sent at idle that started no turn asks for the
same retry once its 10 s wait lets its count go (#2862).

Each write goes through `agent-state account-mod %N draft 0|1|-`, behind the
board check and the launch gate every `account-mod` word asks (#2797). Its `0`
and `1` name the claude as `loaded` does, with `loaded`'s exits. A claude -p
that a turn's Bash runs inherits the pane's `TMUX_PANE` and loads the mod too:
its word writes nothing and exits 3, and the mod then writes no more draft
marks in that claude. Else it sets the mark twice with `-q` in one tmux call:
tmux reads an option's name as a format, and its format time limit can cut it,
which fails that one set, while one call takes one cut. `-q` hides a cut of
both copies, so the same call reads the mark back, and a mark that differs
exits 4. The mod writes only when the mark changes, one write at a time in the
order the edits came, so a late `1` never lands after a `0`, and no keystroke
waits for it. A write the verb refuses, or a run that rejects, is tried once
more at once, as one paste is one edit and no edit may follow. A `1` that
fails twice would leave the older `0`, and so would an unload's `-` that
fails twice, for the next load. So once a `0` or `1` of this claude has
landed since its session start, either makes the mod unset `@cockpit_draft`
with tmux itself, twice in one call, and read it back with `@cockpit_switch`.
Before any write landed it removes nothing, so a mark from before a reload can
still stand. No mark
is one auto mode cannot tell, so it leaves the pane. A nested claude never
lands a write, so it never removes the mark of the pane it inherited. The
removal waits in the queue, so a `0` or an unload asked for meanwhile lands
after it. After any failed write the next edit or change writes again. The
mod says the failure through `$.ui.log` with the exit and the first line of
stderr, through `$.session.redact`: on the transcript once per mark until a
write of it lands, then in the debug log, and in the debug log alone while
`@cockpit_switch` is not `auto`. A line that redact rejects is said without
its reason.

When auto mode trusts a `0` is in [accounts.md](accounts.md#auto-mode). A restart and a `SessionEnd`
unset the mark, but for a `/clear` or a resume, after which the same claude goes on.

## How it runs

- `register.js` hooks `turn.start` and `turn.complete`. A main turn's start
  and end also go to `draft.js`'s count of queued prompts (see Draft mark).
  At a main turn's end it first awaits `account.js`'s mark for that turn.
  It also holds the mod's one `session.start` hook: a second one with no
  matcher is refused at load, "a repeat throws" (API types, On). That hook
  starts the wake count through `wakes.js` and registers the send tool through
  `send.js`. `wakes.js` adds the wake limit's other hooks, on `session.receive`,
  `prompt.submit`, `session.load` and `session.end`, and keeps its queue
  in a module variable. The start hook also awaits `account.js`'s start, which
  forgets the pane's engine requests and marks nothing, and `account.js` adds
  the account mod's `http.fetch` hook. Second, before the send tool, the start
  hook starts `draft.js`'s start, which writes the draft mark for the box as it
  stands, and waits for none of it. `draft.js` adds the draft mark's hooks on
  `prompt.edit`, `prompt.change`, `prompt.submit` and `session.end` (see
  Draft mark). `send.js` adds the send tool's hook on
  `tool.run`,
  matched on that tool's name alone: Claude Code's API types say a hook that may
  match a tool turns off for that tool the move to the background and its live
  output.
- The pane is read with `$.env.get("TMUX_PANE")` at each of those events, since
  no `session.start` follows `/clear`. With no pane (Claude Code outside tmux)
  the mod runs nothing.
- The line goes on stdin to `scripts/cockpit-event`, found at
  `$.plugin.root/../../scripts/cockpit-event`. That ties the mod to a checkout
  of this repo: it must stay at `mods/cockpit-events` inside it. It holds
  because the marketplace `install.sh` adds is that checkout, a local folder:
  Claude Code loads a plugin from such a marketplace "in place from its path
  inside the marketplace folder" (Claude Code's plugins/loading.md, "In-place
  and copied plugins"). So the mod and the core always come from one commit.
- The runs go through one queue in `register.js`, each with a 1500 ms bound,
  so a turn's lines land in the order the turn sent them (#2799). The
  `turn.complete` hook never waits for its run and returns `next(e)`'s result.
  The `turn.start` hook waits for its own run, so the pane reads `running`
  before the turn's first model call. A missing core or a dead tmux server
  cannot fail a turn. It holds a turn's start up to 3 s for its own run, two
  tries, and up to 1500 ms more for each run queued before it. Each
  hook also waits for two local lookups: the pane and the session id.

## Installing it

`install.sh --hooks` installs the mod. The repo root holds a marketplace,
`.claude-plugin/marketplace.json`, named `tmux-cockpit`, with one plugin,
`cockpit-events` from `./mods/cockpit-events`. `install.sh` asks claude's own
plugin CLI, at user scope:

1. `claude plugin marketplace list --json`, for a marketplace named
   `tmux-cockpit`.
2. With none, `claude plugin marketplace add <this checkout> --scope user`.
3. `claude plugin install cockpit-events@tmux-cockpit --scope user`.

A `tmux-cockpit` marketplace that is another folder or a repository is not
this checkout's: `install.sh` names it and installs nothing. One whose source
names no kind may be this checkout or not: `install.sh` prints a FAILED line, runs no
other `claude` call and exits 1, here and in the two removals below (#2134). To move the mod
to this checkout, run `install.sh --uninstall --hooks` from the other one, or
`claude plugin marketplace remove tmux-cockpit`, first. With no `claude` on
PATH, `install.sh` says so and skips the mod. `install.sh --hooks --only=mod` makes these calls
alone, runs `claude plugin enable` for a mod that is off, and exits 1 where a plain `--hooks`
skips the mod (#3168). A failed call prints a FAILED
line naming the command, and `install.sh` exits 1. `--dry-run` runs no
`claude` and prints the calls it would make. Each call runs without
`TMUX_PANE`: a `claude plugin` call can fire the SessionEnd hooks, and their
`agent-state sub-end` would otherwise end the pane `install.sh` runs in.

A new session loads the mod at start, and a session already open loads it
after `/reload-plugins`. Edits to the checkout, a `git pull` among them,
reach the next session or `/reload-plugins` with no reinstall.

`install.sh --uninstall --hooks` and `install.sh --hooks --remove` remove it
with `claude plugin marketplace remove tmux-cockpit --scope user`, which also
uninstalls the plugin. They run it only when the marketplace is this checkout,
and name any other one and leave it.

`install.sh --check` reports the mod on its `mod` row. It reads what the
plugin CLI wrote to the `settings.json` in Claude Code's config dir
(`$CLAUDE_CONFIG_DIR`, else `~/.claude`), with `jq`, and starts no
`claude`. The row is ok when the `tmux-cockpit` marketplace there is this
checkout's folder and `cockpit-events@tmux-cockpit` is enabled. It warns, with
the fix, when the mod is not installed (`install.sh --hooks`), is disabled
(`claude plugin enable cockpit-events@tmux-cockpit`), or comes from another
marketplace, which it names. It fails, and names the key, when one of the values
it reads has a type other than the one Claude Code's
[settings reference](https://code.claude.com/docs/en/settings-reference) gives:
`extraKnownMarketplaces`, one of its entries or an entry's `source` that is no object,
`enabledPlugins` that is no object, or a value for the mod there that is no boolean. A
null is such a value. A key that is absent is not, but for an entry's `source` and
the kind that source names, a string, which each entry has to hold (#2134). Of
a file with a value its schema rejects, Claude Code's
[settings page](https://code.claude.com/docs/en/settings) says the settings did not
load (#2034). A read that fails any other way is a fail row as well. Until the
cockpit hooks are merged it skips, and
the hooks row says what to run. A `tmux-cockpit` marketplace known only to
`plugins/known_marketplaces.json` in that dir, and not to settings.json, reads as
not installed, and `install.sh --hooks` does not change that.

`install.sh` is the one supported install. A marketplace added from the
GitHub repository is copied into Claude Code's plugin cache, which keeps the
mod's folder alone, so the mod cannot reach `scripts/cockpit-event` and
reports nothing.

The settings hooks work the same with or without the mod.

Tested with Claude Code 2.1.334, by `claude plugin test` and the real-session
runs of 2026-12-02 and 2026-12-03 (see Wake limit). A line above that names
2.1.330 or 2.1.332 records a source read then, or one part's measurement from
before the floor: the Esc rounds of #1332, the send tool's real-session runs,
and the guard passing over `classic.SessionStart`. The mod's `plugin.json`
declares the floor, 2.1.333, the release whose CHANGELOG adds the
`session.load` event, as `"engines": { "claude-code": ">=2.1.333" }`. The
Plugin manifest reference
gives the field as "The Claude Code versions that the plugin works on, as a
[semver range](https://github.com/npm/node-semver#ranges) under the
`claude-code` key", which "Requires Claude Code v2.1.323 or later", and says
"To keep the plugin working on v2.0.15 through v2.1.75, omit `engines`. Those
versions reject the manifest with an `Unrecognized key` error when it has the
field" (https://code.claude.com/docs/en/plugins/manifest-reference.md, read
2026-12-02). A Claude Code from 2.1.323 that is older than the floor does not
install, update or load the mod: the 2.1.323 CHANGELOG says "plugins outside
their stated Claude Code version range are not installed, updated or loaded".
What versions from 2.1.76 to 2.1.322 do with the field is not documented. The
floor itself is not tested. The wake limit's tests passed on Claude Code 2.1.334
(2026-12-02). Its rows where a swap binds an id ran through the mod's own hooks,
not the kit's engine (see "Testing it"). The row "a clear, a resume and a branch
each start the new id's count at 0" runs one path three times: the hook reads
only the id `next` hands up, never the kind of swap.

## Testing it

```sh
claude plugin test mods/cockpit-events       # the contract tests, no model call
claude plugin validate mods/cockpit-events   # what the module hooks, calls and reads
```

`tests/register.test.ts` runs the mod against stub engine hooks and reads the
lines it hands to a stub `process.run`. `tests/map.test.ts` checks `map.js`
alone. `tests/wakes.test.ts` runs the wake limit against a stub store, a stub
delivery queue and the session's start and end, which each test raises itself.
Five of its rows, those where a swap binds an id, run outside the kit's engine:
they call the mod's own hooks with a `$` and a `next` of their own, because the
kit skips a test's hook that answers `session.load` with an id ("test's
session.load hook was skipped: test: returned neither { skip } nor the { id }
next() answered", Claude Code 2.1.334). The engine's side of those swaps, that
it runs the hook and binds the id the hook hands up, is what the real-session
slot for #1583 measures.
`tests/send.test.ts` runs the send tool against a stub registration, store,
process run and delivery. `tests/account.test.ts` runs the account mod against
a stub tmux, `agent-state` (its marks and `token-kept`), token file, store and
network, with made-up tokens, so no request leaves the machine.
CI runs both commands in the `mod-tests` job of `shell-suite`, on the Claude
Code version that `.github/claude-code/package.json` pins and on the newest one
published (see docs/contributing/testing.md, "CI").

`tsconfig.json` is tracked as Claude Code writes it, so a session leaves git clean (#1423).
