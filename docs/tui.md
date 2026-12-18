# cockpit-tui: screens and contracts

`prefix w` opens a list of every agent pane, grouped by tmux session, the
sessions that need you first. Each row carries the pane's state glyph, what the
agent is doing and how long it has been doing it; a group folds to one header
that still shows every agent waiting on you. `v` swaps to the tiles, one live
`capture-pane` per agent. `↵` jumps to the selected agent and closes the board.

It is a small Rust binary, `bin/cockpit-tui`. It is **required**: the board and
the panel run on it, and the follow-up #199 PRs move the shell scripts'
transcript, diff-count and git-safety readers onto its `transcript`, `diffstat`
and `git-flags`. Install fetches it with your own `gh` login or builds it from
source (Rust ≥ 1.88), and stops with a message when it can do neither
([install.md](install.md#the-binary)).

## The screens

The board, the right pane, the tiles, the return trip, the help, the triage overlay, the info
screen and the board as the review queue are in [docs/board.md](board.md).
The panel's text boxes, asking about code, code in the panel, explore first, batched
questions, the flow renderer, what changed since you last looked, the panel on a small screen,
the panel in tablet mode, hiding the panel and the markdown viewer are in
[docs/panel.md](panel.md).
`tm` and its sessions picker, layout saves, the plan of a restore, the restore, the saves
picker and the resume rules are in [docs/layouts.md](layouts.md).

### The picker

`cockpit-tui pick` is the one list-and-filter component (#228, decision 6). It
replaces fzf wherever cockpit asked a person to choose a row.

```
printf 'main\tmain\nfeat/x\tfeat/x  Add x\n' | cockpit-tui pick --prompt branch --header 'switch to' --preview notes.txt
```

Rows come on stdin as `<key>TAB<display>`; a line with no tab is its own key and
display, and a line with no key is skipped. The chosen key is the only thing on
stdout. The screen is drawn on `/dev/tty` and keys are read from it, since stdin
is the rows and stdout is the answer.

| exit | meaning |
|------|---------|
| 0 | a row was chosen; its key is on stdout |
| 1 | `esc` or ctrl-c, or no rows; stdout is empty |
| 2 | a bad argument, an unreadable `--preview` file, no terminal, or a stdout that cannot be written |
| 10 | `alt-c` on a row, only with `--copy`; its key is on stdout |

A screen built on `pick` whose letters are commands sets `Pick.filter` off: its prompt row then
shows the prompt with no cursor, and letters, ⌫ and ^U type nothing (the saves picker, `s` saves).

`--copy` (open-at-line, #228) adds `alt-c` and its footer hint; without it `alt-c`
does nothing. A `cockpit-tui` that predates the flag exits 2 with `pick: unknown
argument --copy`, which `tui_stale` (`scripts/lib/tui.sh`) reads as a stale binary.

`--preview <file>` is static text shown right of the list when the screen is 60
columns or wider (the first 64 KiB, no scrolling). Nothing mutates: the caller
acts on the key. Row, header and preview text have control characters stripped
before they are drawn, and every text is drawn in `value` (D17). Under 28x12 the
screen is the floor card.

The filter is a case-insensitive substring over the display text, never the key.
The picker is a text-entry screen: every printable key, `j` `k` `q` `g` `G` `?`
included, is a letter of the query, so the first letter of a name is never a
command. Ctrl and Alt chords are not letters.

| key | does |
|-----|------|
| letters | add to the filter |
| `⌫` `^U` | delete a letter / clear the filter |
| `↑` `↓` `^P` `^N` `PgUp` `PgDn` | move the selection (`chrome::scroll`) |
| `Home` `End` | first / last row |
| `↵` | print the selected row's key, exit 0 |
| click | select the row under the pointer; `↵` chooses |
| wheel | scroll the window three rows, the selection stays inside it |
| `F1` | the keys; any key but a scroll key closes it |
| `esc` `^C` | cancel |

The key is bytes: rows are split on `\n` and the first tab as bytes and the key is
printed exactly as sent (a path need not be UTF-8); only the display is decoded.
Input is read up to 8 MiB and cut at a line boundary; the header then ends with
`(first N rows)`. Bidi and zero-width controls are stripped with the other
controls, so a row cannot show one name and print another. If stdout cannot be
written the exit is 2. At the narrowest popup the footer keeps `↵ choose` and
`esc cancel`.

Mouse capture is on for the picker, unlike the board: a list you click is the
point of it.

**stderr.** A line with a tab but nothing before it has no key and is skipped.
When that happens, `cockpit-tui pick` says so once on stderr, whatever else
happens: `cockpit-tui: pick: skipped 3 rows with no key` (`1 row` when it is
one). If every row was skipped there is nothing to choose, so no screen opens,
stdout is empty and the exit is 1.

**Reusing it.** `sessions` (and the branch picker) build on the same `Pick`:
`Pick::set_rows` swaps the rows of an open list and keeps the query and the
selection on the row with the same key; `Look` swaps the floor card's title, the
footer's hints, the `F1` help, each row's line and the empty-list text without
redrawing the screen; `Pick::entry` borrows the prompt line to ask for something
else; `Pick::list_pct` moves the divider when a preview sits beside the list;
`open_screen` and `screen` are the tty setup both pickers share.

## Rules

### The hard rules

- **Never enable `Wrap`** on a preview. ratatui #2679 (open) panics on
  double-width graphemes in a wrapped `Paragraph`, and wrapping folds
  200-column pane lines into `↳` fragments. A `Paragraph` with no `Wrap` clips
  at the widget edge for free.
- **Send no terminal queries**, and pin `crossterm = "=0.29.0"` exactly, never a
  caret range. crossterm #1104 (open): an unrecognised `CSI ? … $y` report
  wedges the parser and swallows all later input, and tmux emits exactly that
  family around a popup. Keep `q` as an exit that does not route through Escape
  parsing.
- **No mouse on the board, and on the panel only in tablet mode,** which turns it
  off on every exit path. Capture takes the terminal's text selection away.
- **No tokio, no `notify`, no clap, no anyhow, no color-eyre, no chrono, no
  git2.** One input source, one timer, about four forks a tick. `main`
  matches `args[0]` against the verbs and flags of the usage
  ([reference/cli.md](reference/cli.md#cockpit-tui-verbs)), `--help`, and the `hook`, `git-flags`
  and `diffstat` verbs it leaves out. Each verb parses its own few arguments by hand.
- **`panic = "unwind"` with one abort hook**, never a Drop-based terminal
  guard: `panics::install()`, main's first call, ends the process by SIGABRT
  on every panic outside a hook plugin, on any thread, once the cleanups given
  to it have run.
  `backend::init()`, `pick::open_screen()` and `Push::start()` give theirs
  through `panics::on_panic()`, and the newest runs first, so the terminal is
  restored before the board's channel cleanup. None sets a hook of its own:
  between a `take_hook` and a `set_hook` std's default hook is in, and a panic
  on another thread there would end that thread alone (#2125). Outside a
  plugin's own frames no unwind reaches a Drop. The release profile unwinds so
  that the hook dispatcher catches a plugin's panic: `panics::in_plugin()`
  sets a per-thread flag around one plugin's call, and the hook returns for a
  panic under it. A panic that cannot unwind, such as a Drop that panics while
  a plugin unwinds, still aborts (#2119). `tests/tui-hook-canary.sh` checks
  the catch on a release binary.
- **Emit truecolor unconditionally** from `@thm_*`. Measured on 3.7c: tmux
  downgrades per attached client, to nearest-256 without RGB and to 16 on a
  16-colour client, and the inner `TERM` has no effect. There is no 16-colour
  tier to write, and `#{client_termfeatures}` is at most a shortcut.
- **Honour `NO_COLOR` in-app**, every role set to `Reset`, and leave crossterm's
  own `NO_COLOR` handling off: it emits an empty SGR, which also drops bold, dim
  and reverse, the three attributes the colourless fallback is built on.
- **Actions are printed, never executed.** The panel's `claude -p` fork is a
  read only because of its `request::Profile`: the panel's calls run with
  `--tools ""` (an explore-first write, #416, and a local Explain at `medium`
  effort or above, #1647, #1666, with the read-only profile), and a
  read-only profile (#365) has only Read, Grep and Glob (and,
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
  `redact::redact_clean`, the envelope's own call, would hide any of (#966).
  The system prompt and `--add-dir` carry the path whole, and a redacted one
  names no folder, so such a folder is never read, and the refusal shows it
  redacted. It reads the whole path as one string, so a parent folder's name
  counts as the folder's own does (#911), and the glob characters are `*`, `?`, `[`,
  `]`, `{`, `}` and a backslash. A caller runs it to refuse up front. The
  secret denies stay as a second wall. They name Claude's credentials and its
  global config, which holds account ids, MCP servers that can carry tokens and
  each project's last prompt: `.claude*.json*` (`.claude.json`,
  `.claude-custom-oauth.json`, or the `.claude.json.backup` an older Claude Code
  kept beside it), the older `.config.json*` (`.config.json`, which Claude Code
  still reads in its place, and its `.config.json.<x>` copies), and the copies in
  `backups/`. Each is denied at its default place
  (`~/.claude*.json*`, the rest under `~/.claude`) and, when `CLAUDE_CONFIG_DIR` is
  set, under that dir as well (#1428, #1431). `~/.claude/.claude*.json*` is denied
  too: it is the global config of a claude run with `CLAUDE_CONFIG_DIR=~/.claude`,
  which the panel's own environment need not share. A `*` in a rule never crosses
  a `/`, so the rest of `~/.claude` stays readable. A set value that no rule can
  name exactly (relative, not UTF-8, or holding a control, bidi, line separator,
  paragraph separator or glob character or a `)`) refuses a read-only call
  before claude starts, in a line that names the variable. Claude Code 2.1.331
  kept the rule whole for a dir holding one comma, `(`, `)`, space, tab, newline
  or U+3000, and split it, so it denied nothing, where a comma or a space came
  after a `)`
  ([#1433](https://github.com/TzachiSh/tmux-cockpit/issues/1433#issuecomment-7126564592)).
  Every panel call loads no setting source (`--setting-sources ""`, #623), so a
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
  issues (#18, #32, #36, #44, #47) were wall-clock gates measuring this box
  under peer load; `tests/run.sh` already has `until_cap` and `until_file`.
- **Comments are at most 2 lines** of why the code cannot say: a constraint or
  a trap. History and measurements go in the commit message.

## Contracts

The CLI's contract (the verbs, `--json`, `--rows`, the action file, the log and the exit
codes) is in [reference/cli.md](reference/cli.md) and the options and variables are in
[reference/options.md](reference/options.md). The in-process
contract is below.

### data::Pane

Field for field:

```
id, wher, name, cmd, state, state_from_transcript, title, msg, sess, path, dir,
root, spool, pinned, delivered, pid, review, doing, said, asked, loc, pm,
since: Option<u64>, asked_since: Option<u64>, idle_since: Option<u64>, win,
subs_n, subs, ended, job, agent_name, doing_failed, model, ctx: Option<u64>,
role, allow: Option<Allowance>, account: Option<String>
```

Derives `Default, Clone, PartialEq`. `Hash` is written by hand and skips the three ages
and the whole allowance, which change every tick and would defeat the redraw gate.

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
ended agent sorts after the live agents of its group and never counts as needing you: the
needs count, `u`, the hot band, a fold's kept rows and the error count all skip it. A group
header counts it under `◌`, last, and find reads its state word as `ended`.

**`model` and `ctx`:** from the newest main-thread assistant row with usage.
`ctx` is input plus cache_read plus cache_creation tokens, never output. A row
whose sum is 0 and a sidechain row are skipped. `model` is the word after
`claude-` when it is all a-z (`opus`), else the raw id with control and bidi
characters dropped, cut at 64 characters. The tile's border cuts the model at 12
columns and floors the context to thousands, raw under 1000. Nothing shows without
usage, and a line that does not fit is left out whole.

**`asked` and `asked_since` (#337):** the newest human prompt of the session and its
age. The reader finds it in the last 256 KB of the transcript. A turn that writes
more pushes the prompt out of that window, so the reader keeps the prompt it last
saw per transcript path, for as long as its thread lives, and gives it back when
the window has none. It drops the memory when the file is shorter than at the last
read or is another file (device and inode), and a prompt in the window replaces
it. After a gap it reads back to the last read, up to 2 MB, so a prompt written and
buried between two reads is not missed; a gap over 2 MB drops the memory, since a
newer prompt may sit in it. A prompt that carries an image is an array row, and
its text block counts as the prompt. The board's worker polls, so it keeps the
anchor for the whole turn. A one-shot `--json` or `--rows` reads each transcript
once: a prompt already past the window reads `""` and `null`, as before.

**`dir` (#452, #1343):** the tree the git facts came from, as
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

**`active-in` (#462):** Claude Code keeps a session's cwd where it launched, so a
`cd X && ...` in one Bash call moves neither the hooks' cwd nor the transcript's.
The fold reads each main-thread tool call in the same window as the facts above:
a Bash call's first `cd`, `pushd` or `git -C` (quotes, `~` and a leading `$HOME`
read as the shell reads them; any other `$`, a glob or a command substitution
names nothing, and ends the read), and the folder of an Edit, MultiEdit, Write or
Read `file_path` (NotebookEdit's `notebook_path`). A relative path is read against
the row's `cwd`. Each folder is kept at its newest call's timestamp, eight at most.
The reader turns them into git trees by walking up to a `.git` (a directory with
`HEAD`, or a file whose `gitdir:` exists), with no git fork, and keeps each
answer 10 s; a folder in no tree is left out. A subagent's calls are not the
pane's and never count. A call pushed out of the 256 KB window by a bigger
stretch with an assistant row in it is not seen until the next one.

**Which transcript (#500):** the board, `workdir %N` and the info screen share one
lookup, `transcript::locate`: `@cockpit_transcript` when it passes the hook's test
(docs/reference/states.md "Session identity"), since an agent can set the option: an
absolute path with no `..` component, `#`, control character or backslash, resolving
to a regular file below the projects dir (`$CLAUDE_CONFIG_DIR/projects`, else
`~/.claude/projects`, and none with neither it nor HOME set) by a path that passes
the same test. `tests/fixtures/transcript-rule.tsv` holds the cases for both (#1623).
Else `<projects>/<cwd's slug>/<session>.jsonl`, else the first
`<projects>/*/<session>.jsonl`, sorted. Each step looks in every projects dir, the board's own
first and then each account's in the accounts' order, before the next step starts. The
board polls, so it keeps that last step's find until the file is gone and a miss for 10 s;
the info screen looks once. How the
session id is found is each one's own: `@cockpit_session`, else a bound viewer's
`@cockpit_job_session` (#448), else `claude agents` on the board and the info screen,
and never for `workdir`.

**`job` (#460):** `@cockpit_job_name`, the background job the poller bound this
viewer pane to by its job marker (docs/reference/states.md), with control and bidi
characters dropped since a job's name is untrusted; `""` when unbound. The board
draws `→ <job>` (`-> <job>` in ASCII) in place of the title on the row, the tile
and the pane header, so a bind to the wrong job is plain to see, and find (`/`)
reads it. In place of the title, not beside it: the name column has no room for
both. What it hides is the agent's session or folder name (#2116). The title the
bind matched is the job's name, which `→ <job>` shows. A bound row's name column
grows by the mark's width, so even at its 6-column floor the job keeps a few
characters. The kill confirm names the job too.

**`role` (#1409):** the pane's own name, `@cockpit_role` (FIELDS' field 20), which
`scripts/tmux-rename pane` sets with `set -p`, with control and bidi characters
dropped; `""` for a pane with none. The board draws it before the title, `name ·
title`, never in its place: on the row, the tile, the pane header and the confirm's
title, before a bound row's `→ <job>` too. The pane header, the confirm's title, the
info screen, the panel and the kill question name a pane by its label, `session:window
· name · title`, place and title cleaned of control and bidi characters. A named
row's name column grows by the name and its dot, as a bound row's does by its mark,
so the title keeps its share. Find (`/`) reads it. FIELDS is a format, which reads a
window's or the server's `@cockpit_role` for a pane with none of its own, and the
server's ahead of the pane's (tmux's `format_find`). cockpit sets neither, and a name
here only shows, as on the tabs and borders. `cockpit-tui pane <name>`, which acts on
a name, reads each pane's own value with `show-options -p`. `--json` and `--rows` do
not carry it.

**`allow` (#1600):** the 5-hour and weekly allowance `scripts/agent-context` read
from the status line, `@panestate_rl` (FIELDS' field 21, docs/reference/states.md),
as the fetch saw it: how old the reading is and, per window, the share used and the
seconds left to its reset. The fetch reads the clock, so the drawing does not. `-_-`
is the one spelling of a missing window: a value not of the shim's shape, a bad window
included, is `None`. A window whose reset is past, or more than 7 days and 1 hour away,
is left out, and a value with no window left is `None`. The tile's bottom border draws
it before the model and the context, ` 5h 58% 2h10m · 7d 82% 3d · opus · 84k `: what
is left of each window and the time to its reset. A reading 5 minutes old or more adds
its age, ` · 12m ago`, counted from the minute the shim stamped, so it can read up to a
minute high. The border holds the account and the allowance, then the model and the context,
when all of it fits. Else it holds the account and the allowance alone, and when that does not
fit either, the context alone. Each part is drawn whole or not at all, so the account name and
the allowance show together. The rows' hash skips the whole allowance, and the redraw gate
takes it as printed, so the countdown moves on screen while the fleet is quiet. The gate also takes
whether each part warns, which changes its colour and not its text (#1709). It takes each
pane's preview, age and allowance in that pane's place, so one that moves to another pane
redraws too (#1855). `--json` and `--rows` do not carry it.

Each window also says whether its share left is at or under its warning line (#1602),
`@cockpit_warn_5h` or `@cockpit_warn_7d`, 10 and 3 unset. The fetch reads each at the first
reading it parses. A value that is not a whole number from 0 to 100 is refused: that window
has no line, and the log says why. A value already read, a refused one too, stays until the
board restarts. A read that fails gives that window no line. It is tried again at the next
reading, and the log says so once (#1709). The weekly window is `ahead` when its
used share is 15 points or more over the share of the week gone since its reset, both as of
the reading, and never in the first 24 hours after it: claude-swap's rule
(`src/claude_swap/pace.py`). The border draws a window
at its line in the error colour and writes `ahead` after an ahead weekly window,
` 7d 34% 3d ahead `. Nothing projects when an allowance runs out. Only the board's fetch sets
`allow`: `workdir`, info and goto's work dirs read the same row and leave it `None`.

**`account` (#1601):** the name of the account, a config folder (#1814), whose dir the pane's
claude uses. That dir is the hooks' `@cockpit_cfg` (FIELDS' field 22), or `~/.claude` when they recorded
none, and both sides are resolved, symlinks followed, before they are compared. `?` when the
hooks marked the pane `@cockpit_cfg_unseen` (field 23): they could not record its dir, as Claude
Code's env scrub hid it or it holds a control character, so the default is not assumed. `None`
with fewer than two accounts or none with that dir, and for a pane with no `@panestate` unless it
runs Claude Code and holds a session id in `@cockpit_session` (field 7, #2013): `agent-state`
unsets `@panestate` for `off`, `interrupted` and `input-ended` while the claude runs on, and a
pane whose claude ended keeps the id while it runs another agent. Only the fetch sets
it. The tile's bottom border draws it first, and the rows' hash takes it. `--json` and `--rows`
do not carry it. A pane billed to another account through the account mod (#1817), its
`@cockpit_bill` (field 29), names the bill. A bill that names no listed account gives the
pane no account. The switch and auto mode read a pane's account by the same rule. `acct-note`
files no reading for a pane whose `@cockpit_bill` is set, so such a pane makes no closing edge.

### Signatures and the transcript reader

**Signatures.**

```
tmux(&[&str])           -> Option<String>   None = unreachable, or a non-zero exit
preview(&str, usize)    -> Option<String>   None = capture-pane failed
```

Neither returns an empty string for a failure. A `None` from `preview` renders
as one line, `capture failed`, never a blank tile: an empty preview and a dead
pane are different facts and a blank tile tells you which one it is.

**The transcript reader (#199):** `data::transcript` (`file`, `doing`, `tail`) is a library
module the board and the info screen read in-process; there is no `transcript`
subcommand and no shell shim. It is byte-identical to the jq reader it replaced,
with two #193 changes: a row whose `message` is not an object is
skipped where jq failed the whole read, and
`<bash-input>`, `<bash-stdout>` and `<bash-stderr>` prompts are dropped like the
other harness tags. It also departs from jq in three declared places:
- a content item that would raise a jq runtime error is skipped, not fatal;
- JSON only jq accepts (NaN, leading zeros, nesting deeper than 128) skips the line;
- `file` sorts project directories in byte order, not the locale's.

Every failure is `None`.

### Modules

The module list is fixed: no lane adds, removes or renames a
module without a comment on #61. `lib.rs` re-exports and nothing else; no
workspace, no crate split.

| module | owns |
|--------|------|
| `backend` | the VS16 wide-glyph shim over the Crossterm backend, whose cursor show writes its own failure so that ratatui-core's `Terminal` drop never prints one (#2176); `init()` / `restore()` with the panel's bracketed paste and tablet-mode mouse capture; the OSC 52 copy; `exit_on_hangup()`, the tty hangup watch; and `secret_line()`, a line read from a terminal with echo off, its settings put back after Enter, Ctrl-D, Ctrl-C and a panic (#1817). `restore()` is the terminal restore of every screen, on stdout or /dev/tty (#2181), except in the board's SIGHUP and SIGTERM handler, which uses `push`'s `restore_now()`. `init()` restores its own failure once raw mode is on (#2188) |
| `data` | every tmux and transcript read, `Pane`, the truncation helpers |
| `board` | the tile grid and its event loop |
| `chrome` | what the board and the panel share: the footer's hint fit, the full-popup `?` help and its scroll, the floor card, and the question view with its option tiles (#1516) |
| `fleet` | the headless `--rows` / `--json` formatters and the list widths, and the `accounts` verbs, with `fleet::accounts_pick`, the accounts picker on `pick`'s screen, and `fleet::accounts_token`, which keeps an account's pasted setup-token (#1817) |
| `theme` | the `@thm_*` colour roles and the glyph tiers |
| `push` | `@cockpit_board_wake`, the `tmux wait-for` waiter, the exit-path cleanup, and the board's SIGHUP and SIGTERM handler, which also removes the scans' scratch folders (#2387), and whose `restore_now()` hands the terminal back with async-signal-safe calls only; and `cockpit-tui poke`, the poller's wake: one byte to each FIFO in `tmux-cockpit/wake`, which the poller has `wake_make` make (#2255) |
| `poll` | `cockpit-tui poll [--once]`, the poller (#2255): it names itself `cockpit-poll`, claims its slot with a compare-and-set (`alive`, the one check of a published pid), makes and holds its wake FIFO, and waits on it with a `ppoll(2)` that HUP, INT and TERM cut short. Each tick (`tick.rs`) scans the panes, binds the job markers, reads `claude agents --json --all` under a 5 s deadline and writes the states in process through `panestate::poll` (#2112). The rest: the interval read as it starts and first in each tick (`read_interval`), which ends it at `off`, and whose failure is `E_IVAL`, a read error: no start, or, for a tick's read with no answer in `TMUX_WAIT`, the tick ends and the read is tried again after a 1 s retry, while a tick's read that tmux refuses ends the poller (#2377), the messages for a claim or a wake that failed (`E_CLAIM`, `E_WAKE`, and `E_PID` for the wake's read of the server pid, #2364), for a start whose read of `@cockpit_poll_err` failed (`E_HELD`) and for a tick whose `list-panes` failed or listed no pane (`E_PANES`, #2356), which ends it, and for one whose `list-panes` gave no answer in `TMUX_WAIT`, which ends that tick only (`E_LATE`, a read error, #2372), and for a pane's ask whose read failed, which the tick does not write (`E_ASK`, a read error, #2112), their take-backs, the release, and the timed layout save, which it runs as `layout save --auto timer` by `COCKPIT_TUI_BIN` and records as failed itself when that cannot run (#2422). A signal ends it by that signal, after release (#2255). The start is here too (#2112): `ensure`, which `state sweep` runs after a walk ([The state verb](#the-state-verb)), and `ensure_one`, which the hook's dispatcher runs after the agent view's relay: it starts a dir's poller, or the default dir's for none, unless its slot holds a live one, and returns a slot read that fails as the hook verb's error. `start` skips a dir with a control character, writes the key clash message when the key's dir option names another dir (#194), publishes the dir option when it is empty, and runs the board's `poll` by `COCKPIT_TUI_BIN` through `run-shell -b`, with `COCKPIT_TUI_BIN` exported to it. A run-shell tmux refuses is the start's error, with tmux's words, and the dir option it published goes back while the slot holds no pid (#2421) |
| `panestate` | a pane's agent state and the bar's sums in one guarded tmux call (#2112): `State`, the closed set the poller writes, `poll()`, its write with the ask's read and write for needs-input, and `poll_call()` and `tail()`, the call it makes, with `guard()`, its wrapper, and `off_unset()`, `since_clear()` and `ask_unset()`, its clauses, and `ask_text()`, the one rule for an ask's text, the poller's and a Notification's. The tail is the formats' write under their `stamp()`, the window, session and fleet sums and the boards' wake. `recount()`, its call `recount_call()`, and `sweep()`, which sends its clauses in `batches()` under 12000 bytes, are agent-state's recount and sweep, run as `cockpit-tui state` (`main`). `request()` is agent-state's request: `Req`, a request for each of the eight verbs and the ones only the pane-state plugin sends, its call `request_call()` with `ended_unset()` and `subs_clear()`, and the launch gate, which `data::acts` decides for it and for the hook's verbs alike. `send()` sends `request_call()` under `TMUX_WAIT` with tmux's words on a refusal, for a request, and `send_with()` the hook's pane writes and its pane-state plugin's state in that one call: TeammateIdle's wake, `Req::Wake`, a prompt's running, `Req::Prompt`, with `bg_clear()` first, a subagent's start, `Req::SubagentStart`, a tool call's start and end, `Req::PreTool` and `Req::PostTool` with their `Caller`, a PermissionRequest's ask, `Req::Asked`, a failed turn's error, `Req::Failed`, a Stop's done or its counts, `Req::Stopped` and `Req::Held` (`counts()`), a session's start, `Req::Off`, and its end, `Req::Ended` with what its `End` does with the folder (`end_part()`), and a Notification's needs-input, `Req::Notice` with what its `Msg` does with the ask's text (`msg_writes()`), and idle, `Req::Idle`, the plugin's alone but Off, with auto mode's clause, `auto_part()`, the one copy of it, and the agent view's relay, `Req::Relayed`, with its text and needs-input's call when it carries a `Msg` and its view part, `view_part()`, from `own_part_with()`, which also builds the own part. No shell path writes a pane's state (#2112) |
| `hook` | the Claude Code hooks' verbs (epic #1618): `cockpit-tui hook --abi` and the closed exit set, 0, 1, 3 or 4, never 2. Its verbs are agent-state's `pre-tool`, `post-tool`, `needs-input`, `error` and `notify` (#2112) and its five `sub-*`: `sub-start`, `sub-stop`, `sub-idle`, `sub-end` and `sub-reconcile` (#1621), which the dispatcher (`hook::dispatch`) hands to the subagent-log and wake plugins, keeping only the writes and the wake their grants allow and appending a line to `trace/` as `@cockpit_trace` asks, which a dispatched verb in a tmux pane, a sub verb or `session`, reads with each plugin's `@cockpit_plugin_<name>` switch in one tmux call (`hook::trace`, `hook::plugin`, #2119, #2112), and agent-context's `acct-note`, which keeps each account's newest reading in `accounts/` (#1603), the session's pane options: agent-state's `session` and, for `Stop`'s id alone, `sub-reconcile`, which the dispatcher hands to the session plugin, keeping its pane writes under its grant (#1624, #2112), and `session` to the wake plugin too, for the board's wake at a start or a prompt (#2112), and `sub-idle`'s TeammateIdle, `session`'s UserPromptSubmit, `sub-start`'s SubagentStart, `pre-tool`'s PreToolUse, `post-tool`'s PostToolUse, `needs-input`'s PermissionRequest, `error`'s PostToolUseFailure and StopFailure, `sub-reconcile`'s Stop, `session`'s SessionStart, `sub-end`'s SessionEnd and `notify`'s Notification to the pane-state plugin, PostToolUse also to the writes plugin, which keeps a file tool's file in `writes/` (#1658), and to subagent-log on TaskStop, `sub-reconcile`'s Stop also to the review-gate plugin, which keeps the ◆ by `tmux-review --delta`, whose states the dispatcher sends after the pane writes, in plugin order, in one tmux call through `panestate::send_with`, the recount of a changed ◆ in a call of its own after it (`panestate::alone`), as it reads the switches and the plugins' pane reads in one through `data::options_and_reads` (#2112, #2398), and `launch`, which agent-state, review-gate and agent-context run before they write on the pane, and whose answer every verb but `acct-note` asks first (#1992); and `refused_dir`, the first of its folders the store refuses, which the board puts on its footer (#1921); and `cockpit-tui trace`, the trace's reader, which writes nothing and with `--otlp` prints OTLP JSON (`hook::trace`, #2119); and `cockpit-tui concede`, review-gate --concede's write of a concession in `review/` (`hook::review`, #2112) |
| `info` | the pane info screen (`cockpit-tui info %N`, the board's `i` overlay) and `data::info`, its facts: git root, review base, the transcript rows |
| `mdview` | the `cockpit-tui view` viewer (#283, #365): loading with its cap, the find, the keys and its screen on `pick`'s /dev/tty; `mdview::render` lays markdown out as rows, `mdview::code` any other text file as numbered highlighted rows, both pure |
| `pick` | the `cockpit-tui pick` list: row parsing, the case-insensitive filter, selection, click and wheel, and its screen; draws on /dev/tty |
| `files` | the `cockpit-tui files <dir>` browser (#363) on `pick`'s list and screen: one folder, folders first, `↵` in or view, `alt-e` edit, `←` up, `.` hidden, `alt-i` ignored, `alt-c` copy, `alt-a` add; prints `view <path>`, `open <path>`, `copy <path>` or `add <path>` |
| `sessions` | the `cockpit-tui sessions` view (#245) on `pick`'s screen; `data::sessions` the one `list-panes -a` read, the order and the freeze |
| `layouts` | the `cockpit-tui layouts` saves picker (#1691 task 5) on `pick`'s screen, with no filter: `layout::listed`, `layout::plan_text` and `layout::last_report` give it the saves, each one's plan and the last report ([The saves picker](layouts.md#the-saves-picker)) |
| `panel` | the type-panel port: capture, redaction, prompt envelope, the `claude -p` request, reply parsing; `panel::action` the action, text, cmd and state files |
| `highlight` | the code lexer (#282) and `split`, the one fence rule the panel's view and its reply parsing share (#283) |
| `store` | the `Store` trait (`get`, `put_if_revision`, `watch`), `Key`, `Revision` and `LocalStore`, one 0600 file per key under XDG state (#1020), unwired, nothing calls it; and the file rules others call: `xdg_dir`, the XDG base folders, and `state_root`, the plugin's state folder; `replace_file` and `create_file`; the private-folder rule, `own_dir`, `own_leaf` (its parents made first) and `present_dir`, whose refusal ends with what to do for its reason (#1933), with `euid` and `shown`; and `hold`, a bounded `flock` (#1691) |
| `ask` | an agent's open AskUserQuestion (epic #1500, [docs/ask.md](ask.md)): `ask::model` holds every question, header, option label, description, preview and multiSelect of its input, and `data::transcript::open_ask` reads it from the transcript (#1504); `ask::rules` loads and checks the owner's auto-answer rules file and `cockpit-tui ask-rules accept` accepts it (#1508) |
| `msg` | `cockpit-tui msg send`, `msg read` and `msg who` (#1575, epic #1573): one agent session's message to another, in a private store under XDG state, and the sessions that can receive one ([Messages between sessions](reference/states.md#messages-between-sessions)) |
| `layout` | `cockpit-tui layout save` (`--auto` too), `layout list`, `layout last`, `layout pinned` and `layout every` (epic #1691): the tmux layout as one JSON file per save under XDG state, the last save's record in `@cockpit_layout_last`, and `data::layout_panes`, its one read ([Layout saves](layouts.md#layout-saves)); `layout/restore`, `layout plan <save>` and `layout restore <save>`: what a restore of a save does on the live server, per window and pane, and the restore itself ([The plan of a restore](layouts.md#the-plan-of-a-restore), [The restore](layouts.md#the-restore)) |
| `resume` | `cockpit-tui resume running`, `resume live` and `resume command` (epic #1691): whether a session runs already, which sessions run, and the line that resumes one in a folder under its account ([Resume rules](layouts.md#resume-rules)); `resume::in_folder`, what a pane runs to enter its folder before its program starts (#1796) |
| `panics` | the process's one panic hook (#2119): `install()`, main's first call, and `on_panic()`, through which `backend::init()`, `pick::open_screen()` and `Push::start()` give it their terminal restore or channel cleanup. Under the release profile's unwind every panic outside a hook plugin, on any thread, runs those cleanups newest first, then std's message, then ends the process by SIGABRT. No other module takes or sets the panic hook (#2125). `in_plugin()` holds the one `catch_unwind`: the hook dispatcher runs each plugin's call through it, and a panic there becomes the plugin's fault in the trace (#2119) |
| `out` | the lines that a print macro used to print. On stdout through `out::line()` and `out::print()` (#2156): a reader that has gone ends the process with exit 0 and no line, and any other failed write with exit 1 and `cockpit-tui: cannot print: <error>` on stderr, never a panic. The verbs that write stdout themselves (pick, files, branch, resume, `accounts dirs`, msg, layout, hook) keep their own writes and exits (#2164). On stderr through `out::err_line()` (#2165), which drops a failed write, so the line is lost and the exit code stays. `lib.rs` and `main.rs` deny clippy's `print_stdout` and `print_stderr`, so no `println!` or `eprintln!` comes back. A failed restore of a screen `backend::init()` opens goes through it too (#2170). A failed cursor show at a screen's exit goes through it too: the backend writes it and returns `Ok`, so ratatui-core's `Terminal` drop prints nothing (#2176) |

Every action the user takes on a pane, a session or a repository stays a shell script:
the binary prints `<verb> <target>` and a wrapper runs it. These verbs act on tmux
themselves, through the one write path (`data::tmux_write`, or `tmux_write_said` for tmux's
words): `cockpit-tui branch` goes to a worktree's pane or opens a window there (#303),
`cockpit-tui accounts start` opens a window running claude under an account (#1724),
`accounts switch` moves a pane's claude to the next open account, through the account mod or by
a restart (#1725, #1817),
`accounts add` opens one that logs a new account in (#1815),
and `cockpit-tui layout restore` makes a save's
sessions, windows and panes (#1691), as its report needs each step's outcome
([The restore](layouts.md#the-restore)). The binary still writes its
own state: 0600 files (the board's state, agents.json, the accepted copy of the ask
rules, #1508, the message store, #1575, the layout saves, #1691) and its own tmux options (`@cockpit_board_wake`
in `push.rs`, a pane's basket in `basket.rs`).

### Push wakeups

A hook says "look now" with `tmux run-shell -C '#{@cockpit_board_wake}'`
instead of the board finding out on its next tick. The wake carries no payload
and needs none: the board reads the truth from tmux, it only needs to be told
when. No pid is signalled, so nothing has to be verified first (#224).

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
storm is always fetched (#492). A new selection, a scroll, `v` and a resize to a
new size fetch nothing: they recapture what is on screen at once, off the last
fetch's panes. `^L` fetches at once. Each wake also raises SIGWINCH, which
crossterm reports as a resize to the same size; that one asks for nothing.

The waiter goes with the board on every exit path:

- `q`, a panic and the tty hangup watch (`backend::exit_on_hangup`) remove the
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
worker's hook may not touch tmux (#174), and the worker's poke comes next (#2255).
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
the call, and 1 when tmux refused it or gave no answer within `TMUX_WAIT`, with tmux's words on
stderr. sweep writes the formats, then every window's sums, every session's and the fleet's, in
`if-shell -F 1` batches under 12000 bytes, as tmux's client refuses a command over 16384 bytes. With
a SEQ of digits it waits 200 ms and lists the windows only while `@cockpit_sweep_seq` still holds
it, so of a burst of window events the newest walks (#258). It exits 0 after a walk tmux took
whole, 1 after a walk with a refused call or a window list tmux gave no answer to within
`TMUX_WAIT`, each named on stderr, and 3 when it walked nothing (no server, no window, or a newer
seq). After a walk, 0 or 1, it makes sure one poller runs for each config dir in use
(`poll::ensure`), the start that was lib/hook.sh's: one tmux read of the default slot,
`@cockpit_bg_poll`, `@cockpit_cfg_any` and `@cockpit_poll_err`, the take-back of a hook's message
for a dir that is not known once no pane holds its mark (#1996), `alive` on the slot's pid, and,
with a dir in use, one `list-panes` for the dirs and the take-back of a dead dir slot no pane
holds. Each start is `run-shell -b` of the board's `poll` by `COCKPIT_TUI_BIN`, the path lib/tui.sh
resolves and agent-state passes, never the running file, which a `make tui` may have moved over.
An unset or empty one is said on stderr and starts nothing, and `COCKPIT_NO_AUTOSTART` stops
every start (#1111).
`cockpit-tui state <verb> %N` is `agent-state request <verb> %N`: cockpit-event's call for each
agent-event line, and review-gate's running when its Stop hands a queued review over. The verbs
are running, needs-input, error, done, off, interrupted, input-ended and wake, and each one's
guard and body are agent-state's verb of the same name with no payload (docs/events.md has the
table). Each writes the sums and the boards' wake in the same guarded tmux call, and done first
clears the subagent and held counts. A request writes no ask and sets no count of its own: done
clears the counts first, and off drops them with the marks. It writes no own part of the pane's
(the agent view's mark, `@cockpit_fg`, the config dir and the scrub's note) and starts no auto
mode: the pane's hooks write those. When TMUX_PANE is the pane it asks the launch gate first
(#1992). It exits 0 when tmux took the call, 4 when a nested claude asked and nothing was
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
(`ratatui-crossterm-0.1.2/src/lib.rs:241-247`); it tracks position, never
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
drop never prints one (#2176). `init()` and `restore()` stay too, since
they also own the panel's bracketed paste. Do not add a CJK `suppress_until` branch: it is unreachable
given the diff above, and would silently drop a real cell if it ever were
reached.

## `cockpit-tui branch` (#246)

The branch popup behind `prefix b` and the status-bar branch click, built on the
shared picker (`pick.rs`). `scripts/tmux-branch` runs `cockpit-tui branch -C <dir>`.
The popup runs switch, track, create and the goto to another worktree itself, and
exits 0 with nothing printed (#228). The script hands goto the pane the popup came
from and the client that pressed the key in `COCKPIT_BRANCH_PANE` and
`COCKPIT_BRANCH_CLIENT`.

| key | does |
|---|---|
| type | filters the list (case-insensitive substring) |
| `↵` | `git switch <branch>`, `git switch --track <remote>/<branch>` on a remote-only row, or a goto to the worktree that holds the branch (#303) |
| `alt-↵` | `git switch -c <name>` from the filter text, after `git check-ref-format --branch` accepts it |
| `esc` `^C` | cancels, prints nothing, exit 1 |

Rows are local branches by most recent commit, then remote-only branches. `●` marks
the current branch. `⑂` marks a branch checked out in another worktree: git refuses
to switch to it, so `↵` selects the pane working in that tree, or opens a window there
beside the pane the popup came from, and never `cd`s a pane. A pane's tree is the
deepest worktree holding its work dir: `@cockpit_dir` when it is a directory, else,
for an agent's pane, its transcript's cwd as `workdir` reads it, else its cwd. An
agent's pane comes before a shell, by the board's own test: `@panestate`, the agent glob,
a version-shaped command, or an agent in its process tree (#2159). Each tree is read from
/proc; where that read fails, one `ps` serves the rest of the list. So a wrapper with no
`@panestate` whose tree holds claude is an agent's. A path with a newline in it gives a
`✕` note and does nothing. That needs git 2.36 or later, for `worktree list -z`. Older
git (2.7 to 2.35) prints a newline path across two lines.
A tree with one is usually left out, since its second line is no worktree attribute,
but a crafted name can print lines that read like git's own and pair its branch with
some other path. That path must be this repository's: its `.git` is the common dir
(the main checkout), or a `.git` file naming an entry in the common dir's `worktrees/`
that names that file back (a linked tree). A `.git` that is a symlink or hard link to
one of these counts, as it does for git, so a directory need not be a real checkout to
pass. Another repository's checkout, or a directory with no `.git`, is no worktree. The
board also wants the branch to be the one that tree's `HEAD` names, so a forged line
pairing a real tree with another branch gives that branch no `⑂`. A `HEAD` that is a
symlink to `refs/heads/<branch>` (written under `core.preferSymlinkRefs`) names that
branch too. A path that is gone is kept only when some `worktrees/*/gitdir` in the
common dir names `<path>/.git`, the test git uses to call a tree prunable: its branch
shows `⑂`, and `↵` says it is gone and suggests `git worktree prune`. A forged line
naming a missing path names no such entry, so it is no worktree. When the main
checkout's `.git` is a file (`git init --separate-git-dir`, or a submodule), git lists
the git dir as the main checkout's path, on any version. That dir is no tree, so its
branch gets no `⑂`, and `↵` reaches `git switch`, which refuses it. The preview is
`git log --graph --oneline -30` of the selection, read on a worker thread and cached
per branch; it shows `loading…` until it arrives, and below 60 columns it is hidden.

Every git read uses the `gitsafe` flags. A branch name is untrusted text: control and
bidi characters are dropped from what is drawn, and the action line carries the exact
ref. Before it runs, the line is checked as untrusted text (`branch::parse`): a verb
from `switch track create`, one line, a name `git check-ref-format --branch` accepts,
and for `switch`/`track` a ref that exists under `refs/heads` or `refs/remotes`. The
switch runs through `gitsafe::git_write`: the `gitsafe` flags but the protocol pins (a
switch may lazy-fetch a partial clone's blobs), every filter driver the repo names
blanked, a repo whose driver name holds `=` refused
(#331), no submodule checked out (`-c submodule.recurse=false`: a submodule's own
config names drivers no blanking reads, #1272), the inherited `GIT_DIR` and its kin
unset, and no prompt on the popup's terminal. Git's own refusal (a dirty tree) is the
`✕` note, its first line, with the whole message in the preview until the next key;
the picker stays. goto checks its path the same way before it acts: a path that `git
worktree list` names, else `not a worktree of this repository`, and still a directory,
else `is gone`. A tree that can't be entered gets no new window, and the note is
`<path> can't be entered` (#1796). A pane already in it is still selected. A line the
binary prints on stdout is from one older than the plugin: the script acts on none, and
refuses it with the stale-binary message (#1271).

A branch name cannot contain a space, so the filter text `my branch` is refused with a
note on `alt-↵`.

## `cockpit-tui files` (#363)

The file browser behind the cockpit table's `o`, the menu's Browse folder row and a tap on the
pane-border path, built on the shared picker (`pick.rs`) and `files.rs`.
`scripts/tmux-open-path --folder` opens it in a popup on the pane's folder and
acts on the one line it prints; the binary never mutates.

| key | does |
|---|---|
| type | filters the folder (case-insensitive substring) |
| `↵` | on a folder, goes into it and clears the filter; on a file, prints `view <path>` (the viewer) |
| `alt-e` | on a file, prints `open <path>` (the editor); on a folder, nothing |
| `←`, `⌫` on an empty filter | goes up, landing on the folder it left; stops at `/` |
| `.` on an empty filter | shows or hides dotfiles; elsewhere it is a letter of the filter |
| `alt-i` | shows or hides what `.gitignore`, `.ignore` and git's global excludes hide (the `ignore` crate, one level); shown entries are dim; `.git` is never listed |
| `alt-c` | prints `copy <path>` for the row, a folder included |
| `alt-a` | on a file, prints `add <path>`: the pane's prompt basket (#365 child 5, [The prompt basket](panel.md#the-prompt-basket)). On a folder, a `✕` note and nothing |
| `esc` `^C` | cancels, prints nothing, exit 1 |

Folders come first, then names without regard to case; a symlink to a folder is a
folder, a broken one a file. A folder over 20000 entries lists the first 20000 and
says so in the header. The path printed is the folder as `realpath` sees it joined to
the row's own bytes, so a name that is not UTF-8 still prints exactly. A name with a
newline cannot ride one line: `↵`, `alt-c` and `alt-a` give a `✕` note and print nothing.
Exit 2 is a bad argument, a folder that cannot be read or no terminal.

On a touch client the script opens a file in a terminal editor window instead of
VS Code. See [pickers-and-menus.md](pickers-and-menus.md#the-path-picker).

`cockpit-tui files <dir> --select <name>` starts on the entry `name` of the
folder: the dotfiles on when it is a dotfile, the ignored entries on when the
ignore files hide it, the first row when the folder does not hold it. The name is
one entry, never a path: an empty name, a `/` or a control character is exit 2.
The script passes it when the viewer it opened closes with nothing printed, and
runs that viewer with `COCKPIT_VIEW_BACK=1`, which makes its `q` hint and help
say `back` instead of `close`.

The browser keeps its state across a view and back (#574). `--hidden` turns the
dotfiles on, `--ignored` the ignored entries, and `--filter <text>` types the
filter in; the selection stays on `--select`'s entry when the filter shows it.
Each flag comes at most once, in any order after the folder. The filter is one
line of up to 200 characters with no control, bidi, line separator or paragraph
separator character (#1872), else exit 2 naming `--filter`. With
`COCKPIT_FILES_STATE=1` the browser prints a second line
after its answer, `state <dotfiles 0|1> <ignored 0|1> <filter>`, and leaves out a
filter the flag would refuse. Without the variable the answer stays one line.
`tmux-open-path`'s browse loop sets the variable, turns the state line back into
the flags when it reopens the browser, and drops a filter with a control, bidi,
line separator or paragraph separator character or over 200 characters, counted
as characters in any locale.
A second line that is not a state line is
refused with the answer. A binary that refuses the flags reopens the folder
fresh, as one without `--select` does.

## The agents cache (#492)

`claude agents --json` maps an agent's pid to its session id, for panes whose
hooks never set `@cockpit_session`. It takes 170-210 ms, so the board's fetch
never waits on it. A pane with no session asks the cache; the fetch's end starts
the call on a thread of its own, one at a time, under the 2.5 s deadline (#294)
that kills its process group. A session the cache holds is served whatever its
age, and asked about again once the answer is 60 s old, so an id that changed
under its pid shows within a minute. The one-shot `--json` and `--rows` have no
later fetch: they ask and wait, under the same deadline and kill. A board that
quits, or is hung up on or signalled, mid-call kills the call's process group.
Until the first answer lands that pane shows what it
shows when the call fails, no session; the next fetch has it. A pid the call
did not list is cached as a negative for 60 s, so it is not asked again; the
call runs only for an agent pid that is neither a known positive nor a fresh
negative.

The answer is kept in memory and in
`${XDG_CACHE_HOME:-~/.cache}/tmux-cockpit/agents.json`, mode 600 in a mode 700
directory, written to a temp file in that directory and renamed over. With no
cache folder (`HOME` and `XDG_CACHE_HOME` both unset or relative) it is kept in
memory only (#1597). The file:

```json
{"v":1,"at":1790000000,
 "by_pid":{"4242:81234567":{"session":"<id>","cwd":"/abs/launch/dir","kind":"interactive"}},
 "none":["4300:81234999"]}
```

- `at` is the epoch second of the write. `kind` is `interactive` or `background`.
- A key is `<pid>:<start>`, `start` being field 22 of `/proc/<pid>/stat`, in
  clock ticks. A reused pid has another start, so it never matches.
- `none` holds the negatives, keyed the same way.
- `cwd` is the session's LAUNCH dir, not where it works now (#448). A reader
  prefers the transcript's newest main-thread cwd, as the board does, and uses
  this only when it finds no transcript.
- `at` is when a `claude agents --json` call answered with a JSON array, and
  nothing else moves it: a failed or empty-handed call writes nothing.
- A reader treats the file as absent when `at` is more than 90 s old, `v` is not
  1, it does not parse, it is not a regular file (a FIFO, a symlink) or it is over
  1 MiB. It drops an entry whose session is not 1 to 64 letters, digits and
  dashes. It drops a key whose pid's start differs from the key's.
- While any agent pane lacks `@cockpit_session` the board asks at most once a
  minute, so the file is under 90 s old for as long as it matters. A second board
  starts from a fresh file.

`data::agents::cached(pid)` is the read-only reader (`read_file` takes the path,
proc root and clock, for a test).
