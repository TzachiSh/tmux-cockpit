# Working on cockpit-tui

This page holds the rules cockpit-tui's code keeps and the contracts between its modules.

## Rules

### The hard rules

- **Never enable `Wrap`** on a preview. ratatui #2679 (open) panics on
  double-width graphemes in a wrapped `Paragraph`, and wrapping folds
  200-column pane lines into `↳` fragments. A `Paragraph` with no `Wrap` clips
  at the widget edge for free.
- **Send no terminal queries**, and pin `crossterm = "=0.29.0"` exactly, never a
  caret range. crossterm #1104 (open): an unrecognised `CSI ? … $y` report
  wedges the parser and swallows all later input, and tmux emits exactly that
  family around a popup. Keep an exit that does not route through Escape
  parsing: `^C` in the panel, `q` on the other screens.
- **A screen that takes the mouse turns it off on every exit path.** With tmux's `mouse off`, capture takes
  the terminal's text selection away. A list, the board and the hints read taps through `chrome::Taps`.
- **No tokio, no `notify`, no clap, no anyhow, no color-eyre, no chrono, no
  git2.** One input source, one timer, about four forks a tick. `main`
  matches `args[0]` against the verbs and flags of the usage
  ([reference/cli.md](../reference/cli.md#cockpit-tui-verbs)), `--help`, and the `hook`, `git-flags`,
  `diffstat` and `nested-repos` verbs it leaves out. Each verb parses its own few arguments by hand.
- **`panic = "unwind"` with one abort hook**, never a Drop-based terminal
  guard: `panics::install()`, main's first call, ends the process by SIGABRT
  on every panic outside a hook plugin, on any thread, once the cleanups given
  to it have run.
  `backend::init()`, `pick::open_screen()` and `Push::start()` give theirs
  through `panics::on_panic()`, and the newest runs first, so the terminal is
  restored before the board's channel cleanup. None sets a hook of its own:
  between a `take_hook` and a `set_hook` std's default hook is in, and a panic
  on another thread there would end that thread alone. Outside a
  plugin's own frames no unwind reaches a Drop. The release profile unwinds so
  that the hook dispatcher catches a plugin's panic: `panics::in_plugin()`
  sets a per-thread flag around one plugin's call, and the hook returns for a
  panic under it. A panic that cannot unwind, such as a Drop that panics while
  a plugin unwinds, still aborts. `tests/tui-hook-canary.sh` checks
  the catch on a release binary.
- **Emit truecolor unconditionally** from `@thm_*`. Measured on 3.7c: tmux
  downgrades per attached client, to nearest-256 without RGB and to 16 on a
  16-colour client, and the inner `TERM` has no effect. There is no 16-colour
  tier to write, and `#{client_termfeatures}` is at most a shortcut.
- **Honour `NO_COLOR` in-app**, every role set to `Reset`, and leave crossterm's
  own `NO_COLOR` handling off, as it emits an empty SGR, which also drops bold, dim
  and reverse, the three attributes the colourless fallback is built on.
- **Actions are printed, never executed.** The panel's `claude -p` fork is a
  read only because of its `request::Profile`: the panel's calls run with
  `--tools ""` (an explore-first write, and a local Explain at `medium`
  effort or above, with the read-only profile), and a
  read-only profile has only Read, Grep and Glob (and,
  for research, WebSearch, WebFetch and skills), each pre-approved, with Bash,
  Edit, Write, NotebookEdit and Agent denied by rule as well and every permission
  prompt refused. A tool that writes or runs a command breaks this rule, and so
  does a read-only fork that runs with a pane's folder as its cwd or setting
  source: the repo's settings, hooks and env would load (a hook runs a command,
  `env` can send the request and the key elsewhere, `apiKeyHelper` runs). The
  folder goes in by `--add-dir`, which loads its skills and nothing else, and
  the cwd stays the panel's cache dir. A read-only fork also runs no hook of the
  user's or a plugin's (`disableAllHooks`). Its reads stop at that folder: the
  permission mode is pinned to `dontAsk`, under which the `--add-dir` folder is
  readable and every other read is refused, a symlink that leads out included,
  so a user's `defaultMode` cannot approve the rest. No Read, Grep or Glob allow
  rule is passed (a bare Grep or Glob one approved outside reads). One check,
  `request::read_dir_ok`, refuses a read dir that is `/`, home or above it, or
  whose path is empty, not UTF-8, or holds a control, bidi, line separator,
  paragraph separator or glob character.
  Before those, it refuses a path that `request::secret_dir` names: one that
  `redact::redact_clean`, the envelope's own call, would hide any of.
  The system prompt and `--add-dir` carry the path whole, and a redacted one
  names no folder, so such a folder is never read, and the refusal shows it
  redacted. It reads the whole path as one string, so a parent folder's name
  counts as the folder's own does, and the glob characters are `*`, `?`, `[`,
  `]`, `{`, `}` and a backslash. A caller runs it to refuse up front. The
  secret denies stay as a second wall. They name Claude's credentials and its
  global config, which holds account ids, MCP servers that can carry tokens and
  each project's last prompt: `.claude*.json*` (`.claude.json`,
  `.claude-custom-oauth.json`, or the `.claude.json.backup` an older Claude Code
  kept beside it), the older `.config.json*` (`.config.json`, which Claude Code
  still reads in its place, and its `.config.json.<x>` copies), and the copies in
  `backups/`. Each is denied at its default place
  (`~/.claude*.json*`, the rest under `~/.claude`) and, when `CLAUDE_CONFIG_DIR` is
  set, under that dir as well. `~/.claude/.claude*.json*` is denied
  too: it is the global config of a claude run with `CLAUDE_CONFIG_DIR=~/.claude`,
  which the panel's own environment need not share. A `*` in a rule never crosses
  a `/`, so the rest of `~/.claude` stays readable. A set value that no rule can
  name exactly (relative, not UTF-8, or holding a control, bidi, line separator,
  paragraph separator or glob character or a `)`) refuses a read-only call
  before claude starts, in a line that names the variable. Claude Code 2.1.331
  kept the rule whole for a dir holding one comma, `(`, `)`, space, tab, newline
  or U+3000, and split it, so it denied nothing, where a comma or a space came
  after a `)`
  ([the measurement](https://github.com/TzachiSh/tmux-cockpit/issues/1433#issuecomment-7126564592)).
  Every panel call loads no setting source (`--setting-sources ""`), so a
  user's or a repo's `settings.json` adds no allow rule, `additionalDirectories`
  entry, hook or `env`. Only managed settings, which sit above every source,
  still apply. Auth set in a settings file (`apiKeyHelper`, an `env` block for
  Bedrock or a base URL) does not reach the calls either. A `/login` and the
  environment tmux runs with do.
  Pasting into a pane stays a printed action that a wrapper runs.
- **Every tmux write goes through one function** that `COCKPIT_READONLY`
  disables, the pid publish included.
- **Tests run on private `-L` sockets**, registered in `SOCKS`, killed after.
  Never a binding, hook or option on the live server.
- **Pin a count or poll a condition. Never a clock, never a `sleep`.** Five
  issues were wall-clock gates measuring this box
  under peer load; `tests/run.sh` already has `until_cap` and `until_file`.
- **Comments are at most 2 lines** of why the code cannot say: a constraint or
  a trap. History and measurements go in the commit message.

## Contracts

The CLI's contract (the verbs, `--json`, `--rows`, the action file, the log and the exit
codes) is in [reference/cli.md](../reference/cli.md) and the options and variables are in
[reference/options.md](../reference/options.md). The in-process
contract is below.

### data::Pane

Field for field:

```
id, wher, name, cmd, state, state_from_transcript, title, msg, sess, path, dir,
root, queued, pid, review, doing, said, asked, loc, pm,
since: Option<u64>, asked_since: Option<u64>, idle_since: Option<u64>, win,
subs_n, subs, ended, job, agent_name, doing_to, model, ctx: Option<u64>,
role, allow: Option<Allowance>, account: Option<String>, bg: Count, ask: Option<Ask>,
other: bool
```

Derives `Default, Clone, PartialEq`. `Hash` is written by hand and skips the three ages
and the whole allowance, which change every tick and would defeat the redraw gate. It takes
`ask` by its `use_id` alone, as `msg` holds the text drawn.

**`ask`:** the open main-thread AskUserQuestion or finished plan, read whole by the transcript fold, the rule
`data::transcript::open_ask` names (#1506). The board's question window opens from it, so the board
reads no transcript at the key.

**`other`:** what a claude's hooks left in the pane is not of the program in front (`other_in_front`,
#2976, #3009): its command is neither a shell's nor the one in `@cockpit_agent_cmd`, or this `/proc`
shows the claude the hooks named behind it. So a wrapper's or a sandbox's claude keeps its own. The fields a claude's hooks and transcript fill
are then empty, `state` is unknown, or needs-input while the claude the hooks named still runs, and
`dir` is a `@cockpit_dir` set by hand, else the pane's cwd. Nothing is written to tmux for it. A
shell in front is no other agent while a claude is stopped behind it.

**`ended`:** the hooks marked the pane (`@panestate` is set) but no process in it
is an agent. It is never ended while the agent list (`@cockpit_agents_glob`) is
empty or unread, since a live claude then cannot be told from a shell. Nothing is
written to tmux for it, and `--json` and `--rows` do not carry it. For a marked
pane whose command is not an agent the fleet read asks the process tree, one `ps`
a fetch, and keeps the verdict per pane id, pane pid and command for 10 s. A new
command or process asks again at once, so an agent that exits under an unchanged
foreground, such as an editor, reads ended up to 10 s late. When the flag flips,
tui.log gets one line,
`fleet ended-flip pane=%N ended=true|false live_by=command|tree|none cmd="..." pid=...`. An
ended agent stands under the board's done line and never counts as waiting for you: the
needs count, `u` and the error count all skip it. The done line counts it as ended, and find reads its state word as `ended`.

**`model` and `ctx`:** from the newest main-thread assistant row with usage.
`ctx` is input plus cache_read plus cache_creation tokens, never output. A row
whose sum is 0 and a sidechain row are skipped. `model` is the word after
`claude-` when it is all a-z (`opus`), else the raw id with control and bidi
characters dropped, cut at 64 characters. The tile's border cuts the model at 12
columns and floors the context to thousands, raw under 1000. Nothing shows without
usage, and a line that does not fit is left out whole.

**`asked` and `asked_since`:** the newest human prompt of the session and its
age. The reader finds it in the last 256 KB of the transcript. A turn that writes
more pushes the prompt out of that window, so the reader keeps the prompt it last
saw per transcript path, for as long as its thread lives, and gives it back when
the window has none. It drops the memory when the file is shorter than at the last
read or is another file (device and inode), and a prompt in the window replaces
it. After a gap it reads back to the last read, up to 2 MB, so a prompt written and
buried between two reads is not missed. A gap over 2 MB drops the memory, since a
newer prompt may sit in it. A prompt that carries an image is an array row, and
its text block counts as the prompt. The board's worker polls, so it keeps the
anchor for the whole turn. A one-shot `--json` or `--rows` reads each transcript
once: a prompt already past the window reads `""` and `null`, as before.

**`dir`:** the tree the git facts came from, as
`data::workdir::choose` picks it: `@cockpit_dir` when it
differs from `@cockpit_cwd` (set by hand, `declared`), else the newest tree the
agent's commands reached in the last 10 minutes (`active-in`), else `@cockpit_cwd`
(else `@cockpit_dir`), else the session transcript's newest main-thread `cwd` (both
`session`), else `path` (`pane-cwd`). The first that is an absolute path naming a
directory wins; `path` stays the pane's launch cwd. The hooks write `@cockpit_dir`
and `@cockpit_cwd` together, so only a dir set by hand differs. The reader keeps
the last cwd it saw per transcript path, for the same file only
(device and inode, and not shorter than at the last read), so a stretch of rows
without one does not lose it.

**`active-in`:** Claude Code keeps a session's cwd where it launched, so a
`cd X && ...` in one Bash call moves neither the hooks' cwd nor the transcript's.
The fold reads each main-thread tool call in the same window as the facts above:
a Bash call's first `cd`, `pushd` or `git -C` (quotes, `~` and a leading `$HOME`
read as the shell reads them, and any other `$`, a glob or a command substitution
names nothing, and ends the read), and the folder of an Edit, MultiEdit, Write or
Read `file_path` (NotebookEdit's `notebook_path`). A relative path is read against
the row's `cwd`. Each folder is kept at its newest call's timestamp, eight at most.
The reader turns them into git trees by walking up to a `.git` (a directory with
`HEAD`, or a file whose `gitdir:` exists), with no git fork, and keeps each
answer 10 s. A folder in no tree is left out. A subagent's calls are not the
pane's and never count. A call pushed out of the 256 KB window by a bigger
stretch with an assistant row in it is not seen until the next one.

**Which transcript:** the board, `workdir %N` and the info screen share one
lookup, `transcript::locate`: `@cockpit_transcript` when it passes the hook's test
(docs/reference/states.md "Session identity"), since an agent can set the option.
The test asks for an absolute path with no `..` component, `#`, control character or backslash,
resolving to a regular file below the projects dir (`$CLAUDE_CONFIG_DIR/projects`, else
`~/.claude/projects`, and none with neither it nor HOME set) by a path that passes
the same test. `tests/fixtures/transcript-rule.tsv` holds the cases for both.
Else `<projects>/<cwd's slug>/<session>.jsonl`, else the first
`<projects>/*/<session>.jsonl`, sorted. Each step looks in every projects dir, the board's own
first and then each account's in the accounts' order, before the next step starts. The
board polls, so it keeps that last step's find until the file is gone and a miss for 10 s;
the info screen looks once. How the
session id is found is each one's own: `@cockpit_session`, else a bound viewer's
`@cockpit_job_session`, else `claude agents` on the board and the info screen,
and never for `workdir`.

**`job`:** `@cockpit_job_name`, the background job the poller bound this
viewer pane to by its job marker (docs/reference/states.md), with control and bidi
characters dropped since a job's name is untrusted; `""` when unbound. The board
draws `→ <job>` (`-> <job>` in ASCII) right after the pane's own name on the row, the tile
and the pane header, so a bind to the wrong job is plain to see, and find (`/`)
reads it. Such a pane shows no title: the one the bind matched is the job's name, which
`→ <job>` shows. A bound row's name column has room for the pane's name, the mark and 6 cells of
the job, as far as the message keeps its 8.

**`role`:** the pane's own name, `@cockpit_role` (FIELDS' `Field::Role`), which
`cockpit-tui name` (`tui/src/name.rs`) sets with `set -p`, with control and bidi characters
dropped; `""` for a pane with none. A row of the board has it alone, and
with the project where two agents share it, by `row_label` in `tui/src/board.rs`. A tile has `name · session`, by
`tile_label` (#3064, [board.md](../board.md)). The info screen's border has `name · session:window`, by `Label::short`. A message names a pane by its label, `session:window
· name · title`, place and title cleaned of control and bidi characters. A named
row's name column keeps the whole name, as far as the message keeps its 8 cells. Find (`/`) reads it. FIELDS is a format, which reads a
window's or the server's `@cockpit_role` for a pane with none of its own, and the
server's ahead of the pane's (tmux's `format_find`). cockpit sets neither, and a name
here only shows, as on the tabs and borders. `cockpit-tui pane <name>`, which acts on
a name, reads each pane's own value with `show-options -p`. `--json` and `--rows` do
not carry it.

**`allow`:** the 5-hour and weekly allowance `scripts/agent-context` read
from the status line, `@panestate_rl` (FIELDS' `Field::Allowance`, docs/reference/states.md),
as the fetch saw it, and `None` on a pane with a bill, as the reading is the login's (#3254): how old the reading is and, per window, the share used and the
seconds left to its reset. The fetch reads the clock, so the drawing does not. `-_-`
is the one spelling of a missing window: a value not of the shim's shape, a bad window
included, is `None`. A window whose reset is past, or more than 7 days and 1 hour away,
is left out, and a value with no window left is `None`. The tile's bottom border draws
it before the model and the context, ` 5h 42% used, resets in 2h10m · 7d 18%, resets in 3d · opus · 84k `: what
is used of each window and the time to its reset. A reading 5 minutes old or more adds
its age, ` · 12m ago`, counted from the minute the shim stamped, so it can read up to a
minute high. The border holds the account and the allowance, then the model and the context,
when all of it fits. What does not fit goes in this order: when a window that is not low resets, the
model and the context, that whole window, the less full one of two low windows and the word `ahead`, the end of the account's name, and the name where fewer than 3 cells are left for it. From
the step that leaves out a whole window on, the age goes too. A low window
with its reset stays. With no low window the context alone is last. Each part is drawn whole or not at all. The rows' hash skips the whole allowance, and the redraw gate
takes it as printed, so the countdown moves on screen while the fleet is quiet. The gate also takes
whether each part warns, which changes its colour and not its text. It takes each
pane's preview, age and allowance in that pane's place, so one that moves to another pane
redraws too. `--json` and `--rows` do not carry it.

Each window also says whether its share left is at or under its warning line,
`@cockpit_warn_5h` or `@cockpit_warn_7d`, 10 and 3 unset. The fetch reads each at the first
reading it parses. A value that is not a whole number from 0 to 100 is refused: that window
has no line, and the log says why. A value already read, a refused one too, stays until the
board restarts. A read that fails gives that window no line. It is tried again at the next
reading, and the log says so once. The weekly window is `ahead` when its
used share is 15 points or more over the share of the week gone since its reset, both as of
the reading, and never in the first 24 hours after it: claude-swap's rule
(`src/claude_swap/pace.py`). The border draws a window
that is at its line or ahead in the warning colour, one that is used up in `@thm_needs`, and writes `ahead` after an ahead weekly window,
` 7d 66%, ahead, resets in 3d `. The board draws no time for it.
The toolbar under Claude Code's text box and the accounts picker say when a window runs out at that speed, from the same `runs_out` (#3238). Only the board's fetch sets
`allow`: `workdir`, info and goto's work dirs read the same row and leave it `None`.

**`account`:** the name of the account that pays for the pane's claude, and in `account_more` its email, or why nobody can
tell it (`named_account`). The account is a config folder, whose dir the claude uses. That dir is the hooks' `@cockpit_cfg` (FIELDS' `Field::Cfg`), or `~/.claude` when they
recorded none, and both sides are resolved, symlinks followed, before they are compared. `?` when
the hooks marked the pane `@cockpit_cfg_unseen` (`Field::CfgUnseen`): they could not record its dir,
as Claude Code's env scrub hid it or it holds a control character, so the default is not assumed. The mark `key` says that
the claude has a key or token of its own (`accounts::own_login`): its dir is recorded and is not the account that pays.
`?` also for a dir that is no account, and for a pane with no `@panestate`
unless it runs Claude Code and holds a session id in `@cockpit_session` (`Field::Sess`):
`agent-state` unsets `@panestate` for `off`, `interrupted` and `input-ended` while the claude runs
on, and a pane whose claude ended keeps the id while it runs another agent. `None` with fewer than two accounts, and for
an ended claude with no known account. Only the fetch sets
it. The list, its top part and `i` draw it by `accounts::shown`, as the toolbar and the accounts window do. The tile's bottom border draws it first, and the rows' hash takes it. `--json` and `--rows`
do not carry it. A pane billed to another account through the account mod (#1817), its
`@cockpit_bill` (`Field::Bill`), names the bill. A bill that names no listed account gives the
pane a `?`. The switch and auto mode read a pane's account by the same rule. The status line
files no reading for a pane whose `@cockpit_bill` is set, so such a pane makes no closing edge.

**`poll_err`:** why the agent view cannot poll, `@cockpit_poll_err` (FIELDS' `Field::PollErr`,
docs/reference/states.md). It is a global option, which a format reads for every pane (tmux's
`format_find`), so each row holds the same text. `list_fleet` gives it beside the panes and the
sessions (`Fleet`), not on a `Pane`. The worker keeps the last good read's, as it keeps the
panes. While it is set the line above the board's list says that the states may be old (`data::STATE_OLD`), cut to fit
beside `not updated for 12s`, the one part that outlasts it, and the redraw gate takes it, so a change
to it alone redraws a settled board (#1738).

**`turn`, `behind`, `quiet_at`:** `@cockpit_turn`, `@cockpit_behind` and `@cockpit_quiet`, read by `tui/src/behind.rs`
([What still runs](../reference/states.md#what-still-runs)). A row in `State::Behind` has all of `behind`. While a turn runs or waits it has
only the commands, monitors and workflows, as the agents count for the turn. `quiet_at` is there only in `State::Running`. `Pane::sign` gives the sign and colour, and `Pane::works` whether a turn of its own runs.

### Signatures and the transcript reader

**Signatures.**

```
tmux(&[&str])           -> Option<String>   None = unreachable, or a non-zero exit
preview(&str, usize)    -> Option<String>   None = capture-pane failed
```

Neither returns an empty string for a failure. A `None` from `preview` renders
as one line, `capture failed`, never a blank tile: an empty preview and a dead
pane are different facts and a blank tile tells you which one it is.

**The transcript reader:** `data::transcript` (`file`, `doing`) is a library
module the board and the info screen read in-process. There is no `transcript`
subcommand and no shell shim. It reads the rows as the jq reader it replaced did,
with two changes: a row whose `message` is not an object is
skipped where jq failed the whole read, and
`<bash-input>`, `<bash-stdout>` and `<bash-stderr>` prompts are dropped like the
other harness tags. It also departs from jq in three declared places:
- a content item that would raise a jq runtime error is skipped, not fatal;
- JSON only jq accepts (NaN, leading zeros, nesting deeper than 128) skips the line;
- `file` sorts project directories in byte order, not the locale's.

Every failure is `None`.

### Modules

The module list is fixed: no lane adds, removes or renames a
module without a comment on https://github.com/TzachiSh/tmux-cockpit/issues/61.
`lib.rs` re-exports and nothing else. No workspace, no crate split.

| module | owns |
|--------|------|
| `backend` | the VS16 wide-glyph shim over the Crossterm backend, whose cursor show writes its own failure so that ratatui-core's `Terminal` drop never prints one. `init()` / `restore()` with the panel's bracketed paste and its mouse capture (`App::mouse`). `copy()`, the one copy: through tmux by `data::tmux_copy`, or OSC 52 outside it (#3012). `open_input()`, every screen's first look at its terminal, which starts the tty hangup watch first (#3223). `secret_line()`, a line read from a terminal with echo off, its settings put back after Enter, Ctrl-D, Ctrl-C and a panic (#1817), and `shown_line()`, an answer that is drawn as it is typed. `restore()` is the terminal restore of every screen, on stdout or /dev/tty, except in the board's SIGHUP and SIGTERM handler, which uses `push`'s `restore_now()`. `init()` restores its own failure once raw mode is on |
| `data` | every tmux and transcript read, `Pane`, the truncation helpers |
| `board` | the tile grid and its event loop |
| `buttons` | the button row (#3117): the buttons with one lit and the line that says what it does and what it costs, wrapped to the width, the keys that move the light, and `Wait`, which says when a loop's screen takes an Enter or a tap. The panel uses both |
| `chrome` | what the screens share: the frame of a screen (`Shell`: first row, text's room, key line, count, with no border of its own, #3238), the name of the open view in a popup's border (`name_border`), its "too small" card (`small`, and `small_card` for the panel, whose `esc` does not always close), what a frame drew that takes a tap and where (`Drawn`), a screen's draw and input with the taps on it (`Taps`), the key that a hint names (`pressed`), a heading's style (`heading`), the name of a row, blue and bold when lit (`name`), the colour of a line that says what failed or warns (`said`), the footer's hint fit, the full-popup `?` help and its scroll, the question view with its option tiles and their lead (`lead`), the cut of a text's first lines (`cut`, the picker's and the question window's preview) and the `… N more lines` line (`more`, the panel's body and the question window's preview) |
| `fleet` | the headless `--rows` / `--json` formatters and the list widths, and the `accounts` verbs, with `fleet::accounts_pick`, the accounts picker on `pick`'s screen, and `fleet::accounts_token`, which keeps an account's pasted setup-token (#1817), and `fleet::accounts_rename`, which plans the steps of a rename that `data::accounts::rename` takes or takes back |
| `theme` | the `@thm_*` colour roles and the glyph tiers |
| `push` | `@cockpit_board_wake`, the `tmux wait-for` waiter, the exit-path cleanup, and the board's SIGHUP and SIGTERM handler, which also removes the scans' scratch folders, and whose `restore_now()` hands the terminal back with async-signal-safe calls only. `cockpit-tui poke`, the poller's wake: one byte to each FIFO in `tmux-cockpit/wake`, which the poller has `wake_make` make |
| `poll` | `cockpit-tui poll [--once]`, the poller: it names itself `cockpit-poll`, claims its slot with a compare-and-set (`current`: `alive`, the one liveness check of a published pid, and not a poller whose board an update replaced, #2844), makes and holds its wake FIFO, and waits on it with a `ppoll(2)` that HUP, INT and TERM cut short. Each tick (`tick.rs`) scans the panes, binds the job markers, reads `claude agents --json --all` under a 5 s deadline and writes the states in process through `panestate::poll` (#2112). The rest: the interval read as it starts and first in each tick (`read_interval`), which ends it at `off`, and whose failure is `E_IVAL`, a read error: no start, or, for a tick's read with no answer in `TMUX_WAIT`, the tick ends and the read is tried again after a 1 s retry, while a tick's read that tmux refuses ends the poller, the messages for a claim or a wake that failed (`E_CLAIM`, `E_WAKE`, and `E_PID` for the wake's read of the server pid), for a start whose read of `@cockpit_poll_err` failed (`E_HELD`) and for a tick whose `list-panes` failed or listed no pane (`E_PANES`), which ends it, and for one whose `list-panes` gave no answer in `TMUX_WAIT` or came back cut at all three reads (#2700), which ends that tick only (`E_LATE`, a read error), and for a pane's ask whose read failed, which the tick does not write (`E_ASK`, a read error, #2112), their take-backs, the release, and the timed layout save, which it runs as `layout save --auto timer` by `COCKPIT_TUI_BIN` and records as failed itself when that cannot run. A signal ends it by that signal, after release. The start is here too (#2112): `ensure`, which `state sweep` runs after a walk ([The state verb](#the-state-verb)), and `ensure_one`, which the hook's dispatcher runs after the agent view's relay. It starts a dir's poller, or the default dir's for none, unless its slot holds a live one that runs no replaced board (`current`), and returns a slot read that fails as the hook verb's error. `start` skips a dir with a control character, writes the key clash message when the key's dir option names another dir, publishes the dir option when it is empty, and runs the board's `poll` by `COCKPIT_TUI_BIN` through `run-shell -b`, with `COCKPIT_TUI_BIN` exported to it, and `COCKPIT_LOG` as `scripts/lib/xdg.sh`'s `tui_log` names it, the lib read from `TMUX_COCKPIT_DIR`: a job with no lib to read or no state folder writes `E_LIB` or `E_LOG` to `@cockpit_poll_err`, runs no poller and exits 0 (#2544). A run-shell tmux refuses is the start's error, with tmux's words, and the dir option it published goes back while the slot holds no pid |
| `panestate` | a pane's agent state and the bar's sums in one guarded tmux call (#2112): `State`, the closed set the poller writes, `poll()`, its write with the ask's read and write for needs-input, and `poll_call()` and `tail()`, the call it makes, with `guard()`, its wrapper, and `off_unset()`, `since_clear()` and `ask_unset()`, its clauses, and `ask_text()`, the one rule for an ask's text, the poller's and a Notification's. The tail is the formats' write under their `stamp()`, the window, session and fleet sums and the boards' wake. `recount()`, its call `recount_call()`, and `sweep()`, which sends its clauses in `batches()` under 12000 bytes, are agent-state's recount and sweep, run as `cockpit-tui state` (`main`). `request()` is agent-state's request: `Req`, a request for each of the eight verbs and the ones only the pane-state plugin sends, its call `request_call()` with `ended_unset()` and `subs_clear()`, and the launch gate, which `data::acts` decides for it and for the hook's verbs alike. `send()` sends `request_call()` under `TMUX_WAIT` with tmux's words on a refusal, for a request, and `send_with()` the hook's pane writes and its pane-state plugin's state in that one call: TeammateIdle's wake, `Req::Wake`, a prompt's running, `Req::Prompt`, with `bg_clear()` first, a subagent's start, `Req::SubagentStart`, a tool call's start and end, `Req::PreTool` and `Req::PostTool` with their `Caller`, a PermissionRequest's ask, `Req::Asked`, a failed turn's error, `Req::Failed`, a Stop's done or its counts, `Req::Stopped` and `Req::Held` (`counts()`), a session's start, `Req::Off`, and its end, `Req::Ended` with what its `End` does with the folder (`end_part()`), and a Notification's needs-input, `Req::Notice` with what its `Msg` does with the ask's text (`msg_writes()`), and idle, `Req::Idle`, the plugin's alone but Off, and the agent view's relay, `Req::Relayed`, with its text and needs-input's call when it carries a `Msg` and its view part, `view_part()`, from `own_part_with()`, which also builds the own part. `auto_start()` starts auto mode's account-auto once the state is written, for the dispatcher, the poller (`end_held()`) and the draft mark's two requests (`auto_when()`, `auto_request()`), through `data::start_job()`. No shell path writes a pane's state (#2112) |
| `hook` | the Claude Code hooks' verbs (epic #1618): `cockpit-tui hook --abi` and the closed exit set, 0, 1, 3 or 4, never 2. Its verbs are agent-state's `pre-tool`, `post-tool`, `needs-input`, `error` and `notify` (#2112) and its five `sub-*` verbs (`sub-start`, `sub-stop`, `sub-idle`, `sub-end` and `sub-reconcile`), which the dispatcher (`hook::dispatch`) hands to the subagent-log and wake plugins, keeping only the writes and the wake their grants allow and appending a line to `trace/` as `@cockpit_trace` asks, and printing on stdout, after the writes, the one line of hook JSON a plugin granted the pane's options plans (`hook::plugin`'s `Effects.out`), which `hook_run` hands to Claude Code for `sub-reconcile`, `session` and `needs-input`, the ask plugin's decision after its wait for the board's answer (`ask::answer`, #1507) and the session plugin's start note among them (`msg::start_note`, #2672), which a dispatched verb in a tmux pane, a sub verb or `session`, reads with each plugin's `@cockpit_plugin_<name>` switch in one tmux call (`hook::trace`, `hook::plugin`, #2112), and agent-context's `statusline` (`hook::statusline`, #1627), which writes the pane's context fill, allowance and title, prints the status line and keeps each account's newest reading in `accounts/`, and its closing edge there until auto mode has taken it (#2952), and its `job-mark`, a background worker's marker alone, for a wrapped status line, the session's pane options: agent-state's `session` and, for `Stop`'s id alone, `sub-reconcile`, which the dispatcher hands to the session plugin, keeping its pane writes under its grant (#2112), and `session` to the wake plugin too, for the board's wake at a start or a prompt (#2112), and `sub-idle`'s TeammateIdle, `session`'s UserPromptSubmit, `sub-start`'s SubagentStart, `pre-tool`'s PreToolUse, `post-tool`'s PostToolUse, `needs-input`'s PermissionRequest, `error`'s PostToolUseFailure and StopFailure, `sub-reconcile`'s Stop, `session`'s SessionStart, `sub-end`'s SessionEnd and `notify`'s Notification to the pane-state plugin, PostToolUse also to the writes plugin, which keeps a file tool's file in `writes/`, and with `session`'s UserPromptExpansion to the used plugin, which keeps the skills and MCP servers a session used in `used/` (#3238), and to subagent-log on TaskStop, `sub-reconcile`'s Stop also to the review-gate plugin, which ends the turn on a /goal concession or at the rewake cap, hands over a queued review in its drain, a take and a release call, and keeps the ◆ by `tmux-review --delta`, and alone when the walk faults, for its concession and cap, whose states the dispatcher sends after the pane writes, in plugin order, in one tmux call through `panestate::send_with`, the recount of a changed ◆ in a call of its own after it (`panestate::alone`), as it reads the switches and the plugins' pane reads in one through `data::options_and_reads` (#2112), and `launch`, which agent-state runs before it writes on the pane, and whose answer every verb but a background worker's status line asks first. `refused_dir`, the first of its folders the store refuses, which the board puts on its footer. `cockpit-tui trace`, the trace's reader, which writes nothing and with `--otlp` prints OTLP JSON (`hook::trace`). `cockpit-tui concede`, review-gate `--concede`'s write of a concession in `review/` (`hook::review`, #2112) |
| `info` | the pane info screen (`cockpit-tui info %N`, the board's `i` overlay) and `data::info`, its facts: git root, review base, the transcript rows |
| `mdview` | the `cockpit-tui view` viewer: loading with its cap, the find, the keys and its screen on `pick`'s /dev/tty; `mdview::render` lays markdown out as rows, `mdview::code` any other text file as numbered highlighted rows, both pure |
| `choose` | the `cockpit-tui choose` question of a script: a sentence and one row for each answer, the safe one first and lit, on /dev/tty. A key that came too soon answers nothing (`buttons::Wait`, `view::Pace`) (#3238) |
| `pick` | the `cockpit-tui pick` list: row parsing, the case-insensitive filter, selection, click and wheel, and its screen. It draws on /dev/tty |
| `files` | the `cockpit-tui files <dir>` browser on `pick`'s list and screen: one folder, folders first, `Enter` in or view, `alt-e` edit, `←` up, `.` hidden, `alt-i` ignored, `alt-c` copy, `alt-a` add. It prints `view <path>`, `open <path>`, `copy <path>` or `add <path>` |
| `sessions` | the `cockpit-tui sessions` view on `pick`'s screen; `data::sessions` the one `list-panes -a` read, the order and the freeze |
| `layouts` | the `cockpit-tui layouts` saves picker on `pick`'s screen, with no filter: `layout::listed`, `layout::plan_text` and `layout::last_report` give it the saves, each one's plan and the last report ([The saves picker](../layouts.md#the-saves-picker)) |
| `kill` | the question before a kill, the same on the board, in the sessions and in the menu: what closes, what runs there and what is lost, and `seen`, what the yes is about (#3238) |
| `used_list` | the `cockpit-tui used %N` list on `pick`'s screen: the skills and MCP servers the pane's session used, from the used plugin's file (#3238). It only shows |
| `panel` | the type-panel port: capture, redaction, prompt envelope, the `claude -p` request, reply parsing; `panel::action` the action, text, cmd and state files; `panel::history` the kept copy of each text it writes (#2920), `panel::saved` the one list of them and of the templates (#3193), `panel::project` what counts as one project, for it and the templates (#3030), `panel::shelf` the templates' folder: list, count and delete (#2922), `panel::fill` a template filled in for a pane (#2923), `panel::again` the one question that a second press answers (#2962), `panel::reuse` the changes that make a template of a text or edit a saved one (#3124, #3164), `panel::template` a template and its file (#2922) |
| `highlight` | the code lexer and `split`, the one fence rule the panel's view and its reply parsing share |
| `store` | the `Store` trait (`get`, `put_if_revision`, `watch`), `Key`, `Revision` and `LocalStore`, one 0600 file per key under XDG state, which `ask::answer` calls. The file rules others call: `xdg_dir`, the XDG base folders, and `state_root`, the plugin's state folder. `replace_file` and `create_file`. The private-folder rule, `own_dir`, `own_leaf` (its parents made first) and `present_dir`, whose refusal ends with what to do for its reason, with `euid` and `shown`. `hold`, a bounded `flock`. For files kept by a count, `stamped`, the time at the front of a name, `keep_count`, the option that sets the count, and `remove_names` |
| `ask` | an agent's open AskUserQuestion or finished plan (epic #1500, #3467, [docs/contributing/ask.md](ask.md)): `ask::model` holds every question, header, option label, description, preview and multiSelect of its input, and `data::transcript::open_ask` reads it from the transcript; `ask::rules` loads and checks the owner's auto-answer rules file and `cockpit-tui ask-rules accept` accepts it; `ask::popup` is the board's question window (#1506) and `ask::give` the answer given in it (#1507); `ask::answer` is the PermissionRequest hook's wait for the board's answer (#1507) |
| `msg` | `cockpit-tui msg` (#1575, #2670, #3406): one agent session's message to another, in a private store under XDG state, every rule of the mod's `message` tool, the sessions that can receive one, the sweep of old messages, and the start note (#2672) ([Messages between sessions](../reference/states.md#messages-between-sessions)) |
| `layout` | `cockpit-tui layout save` (`--auto` too), `layout list`, `layout last`, `layout pinned` and `layout every`: the tmux layout as one JSON file per save under XDG state, the last save's record in `@cockpit_layout_last`, and `data::layout_panes`, its one read ([Layout saves](../layouts.md#layout-saves)). `layout/restore`, `layout plan <save>` and `layout restore <save>`: what a restore of a save does on the live server, per window and pane, and the restore itself ([The plan of a restore](../layouts.md#the-plan-of-a-restore), [The restore](../layouts.md#the-restore)) |
| `settings` | the one table of cockpit's settings (#3119): option, name, group, what it does, allowed values, default, when a change counts, and whether a screen may change it; `cockpit-tui settings`, which prints it, and below it what a screen only shows: environment variables, files by their existence, and fixed limits (`SHOWN`). The board takes its colour defaults from it. The defaults of `cockpit.tmux` and `statusbar.conf` stay in those files, and the module's test compares them |
| `resume` | `cockpit-tui resume running` and `resume command`: whether a session runs already, and the line that resumes one in a folder under its account ([Resume rules](../layouts.md#resume-rules)); `resume restart`, which restarts a pane's claude in that pane and resumes its session there, and waits for the new claude (#2671); `resume::in_folder`, what a pane runs to enter its folder before its program starts, and `resume::resume_line`, a layout restore's line that resumes a session with its flags under its account in its folder |
| `panes` | `cockpit-tui panes <name>[,<name>...]`: the one pane listing, `data::pane_listing`, for the scripts by named fields, `id`, `state`, `review`, `session`, `runs`, `made` and the bill's `bill_mod`, `bill`, `bill_file` and `bill_said`, with cockpit's own panes left out and a listing tmux cut read again; `runs` is `data::session_runs` as 1 or 0, for the pane's own session (#1719), `state` is the one the bar shows, `@cockpit_pstate` (#3036), and `review` is read only on a pane that runs an agent by `data::runs_agent`. lib/tui.sh's `tui_panes` runs it, and tmux-jump, lib/writes.sh's `writes_elsewhere` and the board's kill call that (#2718), the board's resume (`id,made`, #2746) and agent-state's account-mod held (`id,bill_mod,bill,bill_file,bill_said`, #2774) |
| `panics` | the process's one panic hook: `install()`, main's first call, and `on_panic()`, through which `backend::init()`, `pick::open_screen()` and `Push::start()` give it their terminal restore or channel cleanup. Under the release profile's unwind every panic outside a hook plugin, on any thread, runs those cleanups newest first, then std's message, then ends the process by SIGABRT. No other module takes or sets the panic hook. `in_plugin()` holds the one `catch_unwind`: the hook dispatcher runs each plugin's call through it, and a panic there becomes the plugin's fault in the trace |
| `out` | the lines that a print macro used to print. On stdout through `out::line()` and `out::print()`: a reader that has gone ends the process with exit 0 and no line, and any other failed write with exit 1 and `cockpit-tui: cannot print: <error>` on stderr, never a panic. The verbs that write stdout themselves (pick, files, branch, resume, panes, `accounts dirs`, msg, layout, hook) keep their own writes and exits. On stderr through `out::err_line()`, which drops a failed write, so the line is lost and the exit code stays. `lib.rs` and `main.rs` deny clippy's `print_stdout` and `print_stderr`, so no `println!` or `eprintln!` comes back. A failed restore of a screen `backend::init()` opens goes through it too. A failed cursor show at a screen's exit goes through it too: the backend writes it and returns `Ok`, so ratatui-core's `Terminal` drop prints nothing |

Every action the user takes on a pane, a session or a repository stays a shell script:
the binary prints `<verb> <target>` and a wrapper runs it. These verbs act on tmux
themselves, through the one write path (`data::tmux_write`, or `tmux_write_said` for tmux's
words): `cockpit-tui branch` goes to a worktree's pane or opens a window there,
`cockpit-tui accounts start` opens a window running claude under an account,
`accounts switch` moves a pane's claude to the next open account, through the account mod or by
a restart (#1817),
`accounts add` opens one that logs a new account in,
`accounts rename` changes the options and the environment that name an account,
and `cockpit-tui layout restore` makes a save's
sessions, windows and panes, as its report needs each step's outcome
([The restore](../layouts.md#the-restore)). The binary still writes its
own state: 0600 files (the board's state, agents.json, the accepted copy of the ask
rules, the message store, the layout saves) and its own tmux options (`@cockpit_board_wake`
in `push.rs`, a pane's basket in `basket.rs`).

### Push wakeups

A hook says "look now" with `tmux run-shell -C '#{@cockpit_board_wake}'`
instead of the board finding out on its next tick. The wake carries no payload
and needs none: the board reads the truth from tmux, it only needs to be told
when. No pid is signalled, so nothing has to be verified first.

Each board waits in a `tmux wait-for cockpit-board-<pid>` child and lists
`wait-for -S cockpit-board-<pid> ; ` in the option. A channel of its own,
because tmux latches a `wait-for -S` only when nobody waits: on a shared
channel the waiter a SIGKILLed board left behind would take a wake that lands
while a live board is between two waits, and that board would never see it.

When the child returns the board asks for a fetch and starts another wait.
Between the two nobody waits, and tmux keeps one bit per channel: the first
`-S` in that window latches it, so the next wait returns at once, and a second
`-S` in the same window frees it again. That refresh then waits for the 1 s
tick.

A wake asks for a fetch no sooner than `PUSH_GAP` (250 ms) after the last one
ended: at once after a quiet gap, else at the gap's end, so the last wake of a
storm is always fetched. A new selection, a scroll, `v` and a resize to a
new size fetch nothing: they recapture what is on screen at once, off the last
fetch's panes. `^L` fetches at once. Each wake also raises SIGWINCH, which
crossterm reports as a resize to the same size, and that one asks for nothing.

The waiter goes with the board on every exit path:

- `q`, a panic and the tty hangup watch (`backend::open_input`) remove the
  entry and wake the waiter with three `-S`: wake, latch, free, and tmux then
  holds nothing for the channel. A cleanup that lands between two waits, with
  no wake pending, goes latch, free, latch instead, and the latched bit stays
  for the server's life. Nothing reads it: the entry is gone and no board
  waits on that name.
- SIGHUP and SIGTERM kill it from the handler, which runs no tmux command, and
  leave the entry.
- PDEATHSIG kills it when the board is SIGKILLed.

A left entry costs a hook one `wait-for -S` inside tmux, toggling one latched
bit on a channel nobody waits on. The next board's start drops every entry
whose pid is not a running cockpit-tui (read from `/proc/<pid>/comm`), and
sends that channel one last `-S`, which releases a waiter left behind. Only
entries of the exact form `cockpit-board-<digits>` are read.

#### The poller's wake

The poller, `cockpit-tui poll`, is woken through a FIFO, not a tmux channel: an agent-view
worker's hook may not touch tmux, and the worker's poke comes next.
Each poller makes `<server pid>.<key or 0>` (mode 600) in
`tmux-cockpit/wake` in the state folder, holds it open read-write, and waits on it with its tick
as the timeout.
`cockpit-tui poke` opens each FIFO there `O_WRONLY | O_NONBLOCK | O_NOFOLLOW` and writes one
byte, so it never waits. ENXIO (no reader), ENOENT (gone since the folder was read) and EAGAIN
(a full pipe, whose reader has wakes waiting) are no-ops, an entry that is no FIFO is never
opened, and a missing folder makes none. Any other failure, no state folder among them, exits 1
and says so on stderr, and in tmux on the client too. tmux runs it from `[11]` hooks on
`pane-title-changed`, `after-split-window`, `after-new-window`, `pane-exited`,
`window-layout-changed` and `after-resize-pane`, with its output dropped and `|| :`, as tmux
shows a failed `run-shell`'s status in the pane. docs/reference/states.md, "The wake", has the
poller's side.

The hook pokes too: the `wake` plugin (`hook/plugins/wake.rs`) holds the board's wake on
`SessionStart`, `UserPromptSubmit` and `Stop`, `Cap::State(Scope::Board)`, and asks for it on
each one (#2112). After the call's writes the dispatcher pokes `wake/` in the hook's state
folder, as `cockpit-tui poke` does (`push::poke`), so the poller reads a job's start, prompt or
ended turn without waiting for its tick. A poke that fails is the `session` or `sub-reconcile`
call's error, exit 1. A wake beyond a plugin's grant, or an
observed plugin's, is dropped and named `board` in the trace line. docs/reference/states.md,
"Agent view and background jobs", has the worker's side.

#### The state verb

`cockpit-tui state recount %N` and `cockpit-tui state sweep [SEQ]` write the bar's sums for
`agent-state recount` and `agent-state sweep`, which run them (#2112). recount sends the pane's
window, session and fleet sums and the boards' wake in one guarded tmux call, whatever the pane's
state, and writes nothing of the pane's own, which the hook verbs write. It exits 0 when tmux took
the call, also for a pane that is gone, as the sweep of what closed it writes the sums, and 1 when tmux refused it or gave no answer within `TMUX_WAIT`, with tmux's words on
stderr. sweep first ends the state of each pane whose claude is gone with no SessionEnd
(`panestate::heal` and `panestate::gone`, #2711): from one `list-panes` of the panes with a
`@cockpit_claude_pid`, a pane that cockpit isn't restarting and whose mark names a pid that is gone or another start time, or for a `sandbox:`
mark whose pane runs its `@cockpit_agent_cmd` no more, or with none saved no other agent of
`scripts/lib/agent-names`, gets off's call,
the mark unset and its queued review's buffer deleted, under a guard that tmux tests again and
that clears only on a test that reads 1 whole. The poller's tick sends the same call for a pane
of its dir. The hook's dispatcher runs the same heal after its writes at a turn's edge (a
prompt, a Stop, a SessionStart's off) when its poke woke no poller: `push::poke` counts the FIFOs
whose reader it reached, a full pipe's included. With no poke (the wake plugin off or observed, or
no state folder) it does not heal. The trace's `tmux_calls` leaves the heal's calls out, as the
line is written before them. Then sweep writes the formats, every window's sums, every session's and the fleet's, in
`if-shell -F 1` batches under 12000 bytes, as tmux's client refuses a command over 16384 bytes. With
a SEQ of digits it waits 200 ms and lists the windows only while `@cockpit_sweep_seq` still holds
it, so of a burst of window events the newest walks. It exits 0 after a walk tmux took
whole, 1 after a walk with a refused call, a refused or unanswered pane list, or a window list tmux
gave no answer to within `TMUX_WAIT`, each named on stderr, and 3 when it walked nothing (no server, no window, or a newer
seq). After a walk, 0 or 1, it makes sure one poller runs for each config dir in use
(`poll::ensure`), the start that was lib/hook.sh's: one tmux read of the default slot,
`@cockpit_bg_poll`, `@cockpit_cfg_any` and `@cockpit_poll_err`, the take-back of a hook's message
for a dir that is not known once no pane holds its mark, `alive` on the slot's pid, and,
with a dir in use, one `list-panes` for the dirs, read again up to three times when tmux cut it,
and the take-back of a dead dir slot no pane holds. Each start is `run-shell -b` of the board's
`poll` by `COCKPIT_TUI_BIN`, the path lib/tui.sh resolves and agent-state passes, never the
running file, which a `make tui` may have moved over. An unset or empty one is said on stderr and
starts nothing, and `COCKPIT_NO_AUTOSTART` stops every start.
`cockpit-tui state <verb> %N` is `agent-state request <verb> %N`: cockpit-event's call for each
agent-event line, and the draft mark's auto (#2806) and retry (#2673). The verbs
are running, needs-input, error, done, off, interrupted, input-ended and turn-start, and each one's
guard and body are agent-state's verb of the same name with no payload
([states.md](../reference/states.md#what-the-core-does-with-each-kind) has the
table). Each writes the sums and the boards' wake in the same guarded tmux call, and done first
clears the subagent and held counts. A request writes no ask and sets no count of its own: done
clears the counts first, and off drops them with the marks. It writes no own part of the pane's
(the agent view's mark, `@cockpit_fg`, the config dir and the scrub's note), which the pane's
hooks write. auto writes no state: it reads that the pane is done or error (`auto_when`) and then
makes the Stop's start of account-auto (`auto_start`), which tests the pane again in the restart's
own call, so a turn begun since keeps its claude. retry is auto behind `data::SPENT_MINE` too, so it runs only on a pane auto mode left as spent. When TMUX_PANE
is the pane it asks the launch gate first.
It exits 0 when tmux took the call, 4 when a nested claude asked, or one a restart replaced (#3070), and nothing was
written, which agent-state says nowhere, and 1 when the gate could not read a process or tmux
refused the call or gave no answer within
`TMUX_WAIT`, with why on stderr, which agent-state says through hook_fault. A sweep
whose board is missing or below TUI_MIN says nothing and exits 0, as the load hint names both and
the sweep hooks fire at a server's first start, where a fault would replace that hint. Any other
failure of a recount or a request is said through hook_fault, and of a sweep on stderr. Both refuse
to write under `COCKPIT_READONLY`, as every cockpit-tui tmux write does, and any other argument is
a usage exit 2.

### The VS16 backend shim

The Crossterm backend in ratatui-crossterm 0.1.2 emits an absolute `MoveTo`
only when the next changed cell is not `prev.x + 1`
(`ratatui-crossterm-0.1.2/src/lib.rs:241-247`). It tracks position, never
width. For an ordinary wide grapheme `Buffer::diff` skips the covered column,
so the next cell lands at `x + 2` and a `MoveTo` follows: CJK and
emoji-modifier sequences are safe. For an emoji presentation sequence (U+FE0F)
the diff deliberately re-emits the covered trailing column at `x + 1`
(`ratatui-core-0.1.2/src/buffer/diff.rs:158-165`). That is contiguous, so no
`MoveTo` is emitted, and on a terminal that draws the glyph two cells wide
everything after it shifts one column. Agent panes carry emoji, so this fires in
practice.

The shim fabricates nothing: when a changed cell lands on a column the
preceding VS16 glyph covers, the batch is flushed and that cell starts a fresh
delegated `draw`, so the backend emits an absolute `MoveTo` while the cell keeps
its real symbol and style.

The upstream fix is ratatui#2721. Once a ratatui-crossterm newer than 0.1.2
ships, the shim's `draw` goes back to forwarding. `WideCellBackend` itself stays
for its cursor show, which writes its own failure, so ratatui-core's `Terminal`
drop never prints one. `init()` and `restore()` stay too, since
they also own the panel's bracketed paste. Do not add a CJK `suppress_until` branch: it is unreachable
given the diff above, and would silently drop a real cell if it ever were
reached.
