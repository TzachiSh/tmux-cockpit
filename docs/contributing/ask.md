# How answering from the board is built

This page is for contributors who build the ask modules and the hook behind [ask.md](../ask.md).

## Modules

`tui/src/ask.rs` and `tui/src/ask/*.rs`, one module `ask`, declared by `pub mod ask;` in
`tui/src/lib.rs`, with its row in docs/contributing/tui-code.md "Modules". The module list is
frozen (tui/src/lib.rs's module doc, docs/contributing/tui-code.md "Modules"). "Files and
order" says how a child joins the module.

| module | child | interface |
|--------|-------|-----------|
| `ask::model` | built | `Ask { use_id: String, questions: Vec<Question>, plan: bool }`, `Question { text, header, multi: bool, options: Vec<Choice> }`, `Choice { label, description, preview: Option<String> }`. `parse(use_id: &str, input: &Value) -> Option<Ask>`: `None` on any missing or mistyped field but `multiSelect`, which Claude Code's tool reference calls optional and a missing one reads as `false` (#2855), never a panic. `read(name, use_id, input)` is the one place that says which tools make an ask: a question by `parse`, or a finished plan (#3467), whose text is its one question. `offered(plan, screen)` reads a plan's answers off its window in the pane, and `mode(label)` is the mode that each yes stands for. Both use one table. |
| `data::transcript` | built | `open_ask(path) -> Option<Ask>`: the newest `tool_use` with no `tool_result` yet, when it is an AskUserQuestion or an ExitPlanMode, by fold's rule (fold.rs:89-93, 193). `question()` builds the row text from `parse`: the first line of the first question. |
| `ask::tags` | option tags and the action tag built | `option_tags(description: &str) -> (String, Tags)`, the text before the tags, trimmed of trailing spaces and line breaks, with any `[qty: ...]` group kept in it, and the tags (see [ask.md, "Tags"](../ask.md#tags)). `Tags { rec: Option<String>, risk: Option<Risk>, undo: Option<bool>, qty: Option<Qty> }`, `Risk { Low, Medium, High }`, `Qty { name, value: f64, text: String, unit: String, group: String }`, `text` the number and `group` the whole group as written; the popup takes `group` out of the text and gives the qty a line of its own. `bars(&[Option<&Qty>]) -> Option<Vec<u16>>`: one bar per option in eighths of a cell, the largest `BAR_MAX` (80, 10 cells), rounded half up, at least 1 for a value above 0, and `None` unless two options or more all have a qty of one name and one non-empty unit, not all 0. `question_action(text: &str) -> (String, Option<Action>)`: the question's text before a well-formed action tag, trimmed, and the action, or the text and `None`. `Action { kind: rules::ActionKind, args: Vec<(String, String)> }`, exactly the keys the action takes (see [ask.md, "Tags"](../ask.md#tags)). |
| `ask::give` | #1507 | what a person picks and types in a `Popup`, for the window and the box alike: `enter` takes an answer and sends the last, `over(now, there)` says what became of it when a new snapshot has another ask or none. With a person at it the question stays and keeps the keys until `leave`. The words are kept from the first letter on |
| `ask::popup` | #1506, the option tags, the bars and the action line built, the answer #1507 | `Popup::open` takes the ask, its pane and transcript and the file that keeps what is typed. `key` and `tap` give a `Step`, `render` draws the window and `boxed` the lines for the box beside the agent's screen (tui/src/board/live.rs). The ask comes from `data::Pane::ask`, which the board's transcript fold fills by fold's rule, and `board::ask_go` decides what `a` does. Each question is drawn by `chrome::question` (see [ask.md, "One question view"](../ask.md#one-question-view)). |
| `ask::answer` | #1507 | `Reply { picks: Vec<usize>, own: String, yes: String }`, one for each question, `yes` for a plan alone. `put(store, transcript, use_id, replies) -> Result<(), Refused>` hands them to the hook that waits, `Refused { MovedOn, Changed, Hidden, TooLate, Answered, Failed }`, `Changed` and `Hidden` from the board's own look at a plan's window. `open(store, transcript, use_id) -> Open` says whether one waits, and `clear` empties an answer that nobody reads any more. `answers(ask: &Ask, replies: &[Reply]) -> Option<Map<String, Value>>`, and `Wait::run(self) -> Result<Option<Value>, String>`, the hook's wait and the decision JSON it gives. |
| `data::transcript` | built | `ask_state(path: &Path, input: &Value) -> AskState`, the hook's lookup. `AskState { NotYet, Open { use_id: String }, Closed { at: Option<SystemTime> } }`: the newest ask whose `input` equals `input`, and whether a `tool_result` for its id closed it, and when. The hook calls it when the transcript changed (see "What the payload holds"). |
| `ask::rules` | built | The rules vocabulary, which `ask::tags` and `ask::facts` use: `ActionKind { Merge, CleanupLane, ContinueQueue }`, the one fixed action set. `Pred`, the closed predicate list (see [ask.md, "The rules file"](../ask.md#the-rules-file)). `Facts = BTreeMap<Pred, bool>`, a fact set, where an absent predicate is unknown and fails every rule that needs it. And the file: `load(rules: &Path, accepted: &Path) -> Rules`, which fails closed. `Rules { file: Result<(), Off>, rules: Vec<(String, Result<Rule, Off>)> }`, where `Off` is the reason and every rule is off while `file` is an error; `Rules::on()` lists the rules that are on. `Rule { id, action: ActionKind, when: Vec<Pred>, mode: Mode, cap_per_hour: u32, examples: Examples }` and `Rule::matches(&Facts) -> bool`, `Mode { Shadow, Live }`, `Examples { matching: Vec<Facts>, not_matching: Vec<Facts> }`. `accept(rules: &Path, accepted: &Path, yes: impl FnOnce(&Diff) -> bool) -> Result<Diff, Error>`: it reads the file once, refuses it unless every rule is on, asks `yes` with the diff, and writes those same bytes (`yes` sees the diff of the bytes `accept` writes, so a file edited between the diff and the yes is never copied unseen). `paths_from(config_home, state_home, home)` gives both paths by `store::xdg_dir`. CLI: `cockpit-tui ask-rules check` (one line per rule, exit 0 only when every rule is on) and `accept`. |
| `ask::facts` | #1509 | `read(action: &tags::Action, pane: &Pane) -> rules::Facts`, every fact read at the moment of acting. A fact it cannot read is left out. |
| `ask::never` | #1509 | `refuses(ask: &Ask, action: Option<&tags::Action>, facts: &rules::Facts) -> Option<Never>`, `Never` holding the six items of [ask.md, "The never-list"](../ask.md#the-never-list). |
| `ask::shadow` | #1510 | `evaluate(ask: &Ask, rules: &Rules, facts: &rules::Facts) -> Verdict`, `Verdict { Would(Answer), Refused(Never), NoRule }`. The promotion count and the hourly cap are read from the log, so they have one source. |
| `ask::log` | #1510 | `append(entry: &Entry) -> io::Result<()>`, one JSON line, 0600 (see [ask.md, "The log"](../ask.md#the-log)). |
| `ask::merge` | #1513, phase 2 | Decides only. docs/contributing/tui-code.md's hard rule "Actions are printed, never executed" says every mutating action stays a shell script, so a script under `scripts/` runs `gh pr merge --squash --match-head-commit <sha>`. |

The hook has no script or settings entry of its own. The `ask` plugin
(`tui/src/hook/plugins/ask.rs`) runs on the dispatcher under `agent-state needs-input` (epic
#2112's step S5) and plans an `ask::answer::Wait`. The dispatcher runs that last, once the state,
the trace line and the board's wake are done, and only when none of them failed. `hook_run` in
`scripts/lib/tui.sh` hands its one line on. #1510 and #1512 change Rust, not a script.

## The answer channel

The channel is `PermissionRequest`, for the popup and for promoted rules alike. The owner
picked it, and R4 names it. Four measured runs are the evidence:

- The dialog stays in the pane while the hook waits. A `PreToolUse` hook that waits hides
  it, and Code Mode refuses a `PreToolUse` timeout.
- The same hook raises `!` before it waits, so the row that D1 in
  [ask.md](../ask.md#defaults) needs exists.
- A `PermissionRequest` answer fires `PostToolUse`, which clears `!` the usual way.
- An instant answer shows no dialog, so phase 2's promoted rules use the same channel.

The entry is the one `PermissionRequest` entry that was there, with a `timeout` of 3600 s. The hook ends itself at 3590 s
(`WAIT` in tui/src/ask/answer.rs). `install.sh --hooks` puts that entry in the place of an older one with no `timeout` or a
shorter one (`short` in scripts/lib/claudedir.sh). Until then Claude Code ends the hook at its default of 600 s
([hooks](https://code.claude.com/docs/en/hooks)).

Every 5 s the hook asks tmux once for the pane's state and `@cockpit_plugin_ask`. It ends when the plugin is switched off
or the state is gone, and after two looks that the server did not answer. In each case the dialog in the pane still takes the answer.

### What the payload holds

The `PermissionRequest` payload has no `tool_use_id`. A measured run's payload held `cwd`,
`effort`, `hook_event_name`, `permission_mode`, `prompt_id`, `scratchpad_dir`, `session_id`,
`tool_input`, `tool_name` and `transcript_path`, and the hooks docs say "without
`tool_use_id`". So the hook finds its ask in the transcript. Its ask is the newest open
AskUserQuestion or ExitPlanMode `tool_use` whose `input` equals the payload's `tool_input`.

The hook polls for that row through `data::transcript::ask_state`. In both cases of the
perm2 run (run-perm2-3115275) the transcript did not hold it yet when the hook started. The
probe hook looked every 0.5 s and found it 0.5 s after it started in C3 and 1.0 s after in
C4, on its first and second looks. Exact input equality and equal question texts named the
same `toolu_` id both times, so the hook matches on exact input equality.

An older ask with the same input can be the newest match until the hook's own row is in. When its
`tool_result` is older than the hook's start, the hook looks on. When it has none, as after a claude
killed with the ask open, the first look takes it for the hook's own, and the hook moves on to the
newer one, once, when that row comes. An answer already in the store as the hook starts is never
taken: only a later revision of `ask.<session>` is. When no row comes within 30 s
(`FIND`), as for an ask made from code, the hook exits with no output.

The hook looks every 0.5 s (`LOOK`): one stat of the transcript, whose last 300 lines it reads again
only when the file changed, and one read of `ask.<session>`. Its one tmux call is the look every 5 s (see "The answer channel").

### The store keys

The board and the hook share two keys of `store::LocalStore` (tui/src/store.rs), which
writes 0600 files in a 0700 folder with an atomic rename, and refuses a folder that is a link,
another user's or one others can enter (`store::own_leaf`). `<session>` is the payload's
`session_id` as 32 lowercase hex, its dashes dropped
([cli.md](../reference/cli.md#the-agent-event-line-v2)). The values hold ids, indices
and the person's own words, never agent words (R5). The hook empties `replies` as it ends, and the board that sent them does
when the question ended after a killed hook, so own words don't stay there.

| key | writer | value |
|-----|--------|-------|
| `ask.<session>.wait` | the hook, while it waits | `{"schema_version": 1, "use_id": "<id>", "until": "<UTC>"}` |
| `ask.<session>` | the board, on a send | `{"schema_version": 1, "use_id": "<id>", "replies": [{"picks": [1]}, {"picks": [0, 2], "own": "<words>"}]}` |

- `use_id` keeps Claude's own shape, `toolu_` and letters and digits. The schemas are
  `contracts/ask-wait.schema.json` and `contracts/ask-answer.schema.json`.
- The hook writes `.wait` when it has found its `tool_use`, with `until` 15 s ahead, and again
  every 5 s, never past its hour. `Store` has no delete, so on every way out it ends the key: it sets `until` to that
  moment, unless another ask's hook has the key by then. A hook that SIGKILL ended leaves `until`
  as it was, so the board offers its ask for 15 s at most.
- The board takes an answer only while `.wait` names the ask on screen and `until` is in the
  future. Otherwise it shows the ask to read, and `Enter` opens the pane.
- `replies` holds one per question, in order. `picks` are option indices, ascending, and `own` the person's own words.
  A single-select question gets one of the two, and a multiSelect one either or both. Own words stand in the label's
  place, as measured with Claude Code 2.1.358.
- A plan's one reply has `yes`, the words of the yes that the person saw, or `own`, their reason for a no. The hook gives the
  mode by these words (`setMode` for the session), so a window that changed meanwhile can't turn one yes into another.
- The hook maps `picks` to labels from its own payload's `tool_input`, joins a multiSelect
  answer with `, `, the own words last, and prints:
  `{"hookSpecificOutput": {"hookEventName": "PermissionRequest", "decision": {"behavior":
  "allow", "updatedInput": <tool_input with "answers" added>}}}`.
- A value whose `use_id` is not the hook's, or whose `replies` do not fit the questions, is
  stale. The hook ignores it and goes on waiting.
- The hook does not wait on a payload that names an agent or was cut, and prints nothing for a
  transcript it cannot read. A store it cannot write is the verb's error, which `hook_run` shows
  on the client. agent-state exits 0 either way, so no fault blocks the agent.

### A finished plan

Measured with Claude Code 2.1.358 (#3467): the plan's `tool_use` is in the transcript about 0.1 s before the hook starts, with the
same text as the payload in 10 of 10 plans, one of 120 KB among them. After a yes in the pane Claude Code leaves the hook
running, and a later answer changes nothing. The payload does not hold the window's answers, so `data::plan_answers` reads
them off the pane, once for each snapshot while a plan waits and once more at the send. A plan that a Code Mode script hands in
has no row in the transcript, so the hook finds none to wait for. With `CLAUDE_CODE_EXPERIMENTAL_CODE_MODE` set the plugin
plans no wait for a plan, as an answer there was not measured.

An agent can write the window's words itself, in its plan or in a message, and a view such as the transcript's can cover the
real window. So `offered` takes the answers only where the screen ends as the window ends it: the question, the numbered rows
right under it with `❯` on one of them, and the key line that ends in `esc to cancel`, with at most the prompt's border below.
In all the measured screens with no plan's window the last row was another. A plan that has the question in its own text gets no
answers on the board at all.

After a no the hook writes running, as Claude Code fires no `PostToolUse` for a refused call. It ends the plan's ask alone.

### A pane answer while the hook waits

The perm2 run (run-perm2-3115275: Claude Code 2.1.332, Code Mode on, auto mode, $0.0030)
measured it with a `PermissionRequest` hook that sleeps 45 s and then answers:

- **C3, a pane answer.** `PostToolUse` came 50 ms after the last key, and the dialog closed
  10.1 s after the ask. The `tool_result` holds the pane's labels. Claude Code did not end the
  hook. The hook saw the `tool_result` 180 ms after the last key, slept on, and printed its
  own answer 45.1 s after it started, 34 s after the turn's `Stop`. That late `allow` changed
  nothing: one `PostToolUse`, one `Stop`, no second result and no error.
- **C4, an Escape in the dialog.** Claude Code sent the hook SIGTERM 90 ms after the Escape.
  The `tool_result` is `User rejected tool use` with `is_error` true, and neither
  `PostToolUse` nor `Stop` fired.

The rules that follow:

- The hook waits for `ask.<session>` or for the ask's `tool_result` in the transcript,
  whichever comes first. On the `tool_result` it exits 0 with no output. Claude Code applies a
  pane answer at once and leaves the hook running, so without this exit the hook would sleep
  until its timeout.
- On SIGTERM, SIGHUP or SIGINT the hook ends `.wait` and exits. The handler only sets a flag, which
  ends the sleep.
- The hook sleeps in a poll of its own stdout, which Claude Code reads. When Claude Code ends, that
  pipe closes and the hook exits. It reads no pid.
- The popup takes its pane's ask from every board snapshot, which the transcript fold reads
  each tick, closes on the `tool_result`, and checks again just before `put`. Both use
  fold's rule, the one rule for "this ask is still open".
- A popup answer that loses a race with the pane is a late `allow`, which C3 shows Claude Code
  ignores.

Two other ends were weighed and dropped:

- `!` clearing. It never comes for a subagent's ask, and reading it takes a tmux call a look.
- A short hook timeout as the bound. It cuts the popup off, and C3 shows the hook needs no
  bound to let a pane answer through.

## Files and order

| child | files |
|-------|-------|
| #1505 | `tui/src/ask/tags.rs`, `skills/cockpit-ask/SKILL.md` |
| #1509 | `tui/src/ask/facts.rs`, `tui/src/ask/never.rs` |
| #1506 | `tui/src/ask/popup.rs`, `tui/src/board.rs` (the key), `tui/src/data.rs` and `tui/src/data/fold.rs` (the ask on the pane), the docs/board.md row for `a` |
| #1507 | the hook: `tui/src/ask/answer.rs`, `tui/src/hook/plugins/ask.rs`, `tui/src/data/transcript.rs` (`ask_state`), `scripts/lib/tui.sh` (`hook_run`), the two `contracts/` schemas. The board: `tui/src/ask/give.rs`, `tui/src/ask/popup.rs`, `tui/src/board.rs`, `tui/src/board/live.rs` |
| #1510 | `tui/src/ask/shadow.rs`, `tui/src/ask/log.rs`, `tui/src/board.rs` (the list) |
| #1512 | `tui/src/ask/shadow.rs` (live answers) |
| #1513 | `tui/src/ask/merge.rs`, the merge script |

Each child that adds a file under `tui/src/ask/` also adds its `mod` line to `tui/src/ask.rs`.

- #1509 waits for #1505: `facts::read` and `never::refuses` take `Ask`,
  `tags::Action` and `rules::Facts`.
- #1506 lands in two PRs: PR 1, the read-only popup, now; PR 2, the tags and the bars,
  after #1505.
- #1507 waits for #1506.
- #1510 waits for #1506 and #1509, since it shares `board.rs` with #1506.
- #1511 to #1513 are phase 2 and stay parked until the owner promotes a rule.

## Open items

- **#1512, `!` after an instant answer.** In a run whose hook answered at once, `PostToolUse` came
  30 ms after `PermissionRequest`. If `agent-state needs-input` lands after that `PostToolUse`'s
  `running`, `!` stays, because the guards of `done` and the idle `off` refuse both over
  `needs-input`. It clears at the agent's next main-thread call or prompt. #1507's answers come
  seconds later and do not meet it.
- **#1510, the evaluator's process.** #1510 says the hook starts the evaluator in the
  background. Claude Code sends a hook SIGTERM on an Escape and at its timeout. Whether a child
  the hook leaves behind survives that is unmeasured.
  #1510 decides between that and the board.
- **#1507, the key's life.** `ask.<session>` stays after its answer is used, one small file per
  session that answered from the popup. `Store` has no delete. A sweep would add one to
  `Store`.
- **#1510, the log's size.** Nothing caps it.
- **#1513, the merge script's caller.** docs/contributing/tui-code.md's hard rule "Actions
  are printed, never executed" has the binary print a verb that a wrapper runs, and a hook has no
  wrapper. #1513 settles the shape.
- **Not measured.** Asks in default and `bypassPermissions` modes, an ask made from inside Code
  Mode code, two asks at once, and labels holding `, ` or a double quote.
