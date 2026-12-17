# Configuration

## Keys and the options that rebind them

| key | does |
|-----|------|
| tap the branch on the border | the branch popup, `cockpit-tui branch` |
| `prefix + b` | the same popup, without the mouse |
| `prefix + a` | the menu: every cockpit and window action, one letter each, no Shift; `≡` on the border opens it too — `@cockpit_menu_key` rebinds, `off` disables |
| `prefix + u` | jump to the pane that needs you (again: next one) — `@cockpit_jump_key` rebinds, `off` disables; like every key option it is global (`set -g`) and read at load, so a change needs a reload |
| `prefix + s` | the sessions screen (`cockpit-tui sessions`, what `tm` shows), replacing stock `choose-tree` — `@cockpit_sessions_key` rebinds, `off` keeps stock |
| `prefix + r` | the board, the same one `prefix + w` opens; `r` on a row reviews that agent's uncommitted diff (replaces stock `refresh-client`) — `@cockpit_review_key` rebinds, `off` restores stock; `@cockpit_review_window on` opens a window instead of the popup |
| `prefix + i` | one screen for the pane you are on: cwd, the git root the review diffs, state, review mark, review base, session id and review dir; it replaces stock window info, `@cockpit_info_key` rebinds, `off` restores stock; the board's `i` draws the same screen |
| `prefix + f` | the panel: ask a text-only `claude -p` about this pane and paste the answer back into it ([docs/panel.md](panel.md)). It needs the `cockpit-tui` binary and replaces stock `find-window`. `@cockpit_panel_key` rebinds, `off` restores stock |
| `prefix + w` | the board: every agent pane as a live tile, blocked first, each previewing the pane itself; needs the `cockpit-tui` binary, `@cockpit_board_key` rebinds, `off` keeps stock; `@cockpit_board_window on` opens a window instead of the popup; after `r`, `f` or `i` the board comes back on the same pane with the outcome as a note, and so it does after a cancelled `L` (the layout saves); `@cockpit_board_return off` makes them one-way |
| `prefix + R` | reload the tmux config — the file tmux actually loaded, XDG included — `@cockpit_reload_key` rebinds, `off` disables |
| `prefix + M` | move this window to another session, or a new one, picked from a menu; the client follows it, and moving your last window out will not detach you (replaces stock `select-pane -M`) — `@cockpit_move_key` rebinds, `off` restores stock; also `prefix + a M` |
| `prefix + y` | the accounts picker: a row per account with its login's email and what is left of its 5-hour and weekly allowance, a closed one too; `1` to `9` or ↵ opens a new window beside this one, in this pane's folder, running `claude` with `CLAUDE_CONFIG_DIR` set to that account's folder; `a` logs a new `~/.claude-<N>` in; the menu's `Accounts…` row opens it too — `@cockpit_start_key` rebinds, `off` disables; see [Accounts](#accounts), and [tmux-yank and prefix + y](#tmux-yank-and-prefix--y) when you use tmux-yank |

A `;` key is written `';'` or `'\;'` in tmux.conf; a bare `;` ends the `set`
command there, and tmux refuses it.

Every key on one page, a line each: [KEYS.md](../KEYS.md).

### tmux-yank and prefix + y

tmux-yank binds `prefix + y` as well, to copy the command line, and tmux keeps the last binding
of a key. tpm loads plugins at its run line, in the order of your `@plugin` lines. So with
tmux-yank listed after cockpit, or with cockpit loaded by its own `run-shell` line before tpm's,
`prefix + y` is tmux-yank's. This line, after tpm's run line, gives it back to the accounts picker:

```tmux
run '~/.tmux/plugins/tpm/tpm'
bind-key y switch-client -T cockpit \; send-keys -K y
```

It presses `y` in cockpit's own key table, which holds the picker. A reload runs your config again
in the same order, so the line still comes last. `examples/full.tmux.conf` ends with it. To keep
tmux-yank's copy-line on `prefix + y`, leave the line out and give the picker another key with
`@cockpit_start_key`. The menu's `Accounts…` row (`prefix + a y`) opens it either way.

## Review options

The options the review and its keys read, with their defaults, in one block.
None of them has to be set; as with the rest, set them before the `run-shell`
line.

```sh
set -g @cockpit_review_key     r       # the board; off restores stock refresh-client
set -g @cockpit_review_window  off     # on: the board in a window instead of the popup
set -g @cockpit_info_key       i       # off restores stock window info
set -g @cockpit_jump_key       u
set -g @cockpit_sessions_key   s       # off keeps stock choose-tree
set -g @cockpit_move_key       M       # off restores stock select-pane -M
set -g @cockpit_menu_key       a       # the menu; n if you never use next-window
set -g @cockpit_start_key      y       # the accounts picker; off disables
set -g @cockpit_popup_width    70%
set -g @cockpit_popup_height   70%
```

## Popup size

One pair of options sizes both popups (default `70%` × `70%`). Set them
**before** the `run-shell` line, like `@cockpit_agents`:

```tmux
set -g @cockpit_popup_width  60%
set -g @cockpit_popup_height 50%
```

Anything `display-popup` accepts works, absolute columns/rows included. The
path picker re-reads them on every click, so changing them needs no reload.

The sessions screen (`prefix + s`) reads them as **ceilings**, not sizes: it
shrinks to fit its sessions, at most 70% of the client on a desktop, 90% wide
below 160 columns, and full width in touch mode.

## Accounts

Claude Code keeps each login in its own config dir, the `CLAUDE_CONFIG_DIR` a `claude` runs
with ([authentication](https://code.claude.com/docs/en/authentication)). The accounts are those
folders in your home, with nothing to set (#1814):

- `~/.claude`, Claude Code's default, is `main`.
- Each `~/.claude-<name>` folder is `<name>`: `~/.claude-2` is `2`. The name is letters, digits,
  `-` and `_`, and not `main`. A folder is an account whether or not it is logged in: the
  picker asks its claude and marks one that is not (#1846). A link to a folder listed already is
  left out.
- `cockpit-tui accounts` lists them, and then, on stderr, each `~/.claude` or `~/.claude-…` it
  skipped and why: a bad name, one named `main`, not a folder, one it cannot resolve such as a
  broken link, or the same folder as an account listed. When it cannot read your home folder it
  lists none and says why. The board then names no account and logs why at each refresh.
- They are listed `main` first, then all-digit names by number, then the rest.
- `cockpit-tui accounts dirs` prints each account's name and folder, a tab apart, a line each,
  for a script (#2062).
- The board reads the folders at each refresh, so a new one shows with no restart.

With two accounts or more, the board names the account on each agent's tile, before its
allowance; with one there is none to tell apart.

- The name is that of the folder the pane's hooks saw, `@cockpit_cfg`. A pane whose hooks saw none
  runs on `~/.claude`. With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the hooks see no dir at all, so
  the tile shows `?` and never guesses the default
  ([Agent view and background jobs](reference/states.md#agent-view-and-background-jobs)). So it
  does for a dir with a control character in it, a byte 0x00-0x1F or 0x7F in any locale, which the
  hooks cannot record. A dir holding a C1 character or U+2028/U+2029 is recorded since #2404, in a
  UTF-8 locale too.
- The board reads a transcript under the `projects` dir of any account, after its
  own, so a pane on another account keeps its doing line, model, context and subagents.
- Each account's newest allowance reading is kept in `tmux-cockpit/accounts/<name>` under the
  state folder (`XDG_STATE_HOME`, else `~/.local/state`), from the status line of any pane on
  that account. A pane whose last answer came before another's, and whose reading gives a window
  a lower share under the same reset, does not replace it. `cockpit-tui accounts` lists each
  account and its folder with it, and with `closed 2h10m` while the account is closed: a window of its newest
  reading at 100% whose reset, plus 60 s, is still ahead. The status line rounds a share up, so a
  window 99.01% used reads 100%. A line says `no reading` when no pane on the account has
  passed a reading yet, `reset since its reading` when each window of its reading has reset
  since, `cannot read its reading: <why>` for a file it cannot read, and
  `not a reading: "<text>"` for one that holds no reading.
  So does an `accounts/` folder that is a link, another user's or open to others: no
  reading is kept there, and each account's line gives the folder's refusal with what to do
  (#1921).

Give each folder a UTF-8 path with no control character: a hook cannot record another on its
pane, and the board then names no account for that pane
([reference/states.md](reference/states.md), #1601, #2401).

Log in once per folder, with `CLAUDE_CONFIG_DIR=~/.claude-2 claude` and so on, and start each
pane's `claude` with its account's `CLAUDE_CONFIG_DIR`. `prefix + y` does that for you. It
opens the accounts picker, a row per account: its name, the email of its login, then for the
5-hour and the weekly window a bar of what is left, the share left and the time to the window's
reset. The email is `oauthAccount.emailAddress` in the account's global config, `~/.claude.json`
for `main` and `<folder>/.claude.json` for the others. The picker reads that value and nothing
else of the file, and only draws it. A long email is cut in the middle.
The email column is at least 20 cells wide, or the longest email's width when that is less.
Narrower than that, the header shows the selected account and its email, or `no email`, in place
of the column titles. With no email on any account there is no email column. An account with no
email, or none left once its control and bidi characters are
dropped, shows a dash. A window takes `@thm_done` above its
warning line ([Allowance warnings](#allowance-warnings)), `@thm_error` at or under it, and
`@thm_needs` while it is the full window that keeps its account closed. A reading 5 minutes old or
more is drawn dim, and an account no pane has read yet says `no reading`. As the picker opens it
asks each account's `claude auth status` whether that folder is logged in: a name is faint until its
answer comes, a folder that is not logged in says `not logged in` in place of its windows, and one
whose claude gives no answer says `login unknown`. Each check runs for at most 10 s, and one still
running when the picker exits dies with it. The reason is logged in `tmux-cockpit/tui.log`
under the state folder, or in the file `COCKPIT_LOG` names, as `accounts pick: <name>: login
unknown: <reason>`. The reason is, for example, `<claude> auth status gave no answer in 10s`
for a check that ran out of time, or `the check ended with no answer` when a check ended
without answering.
On a narrow client the bars shrink, then go, then the reset times go
too. `1` to `9`, or ↵ on a row, opens a new window in the folder this pane works in, the one the
board shows, running `claude` (`COCKPIT_CLAUDE` when set) under that account. The account whose dir
is `~/.claude` starts with `CLAUDE_CONFIG_DIR` unset, as you logged it in, since with it set Claude
Code would look for its global config in that dir and not in home. Each start also removes the
variables that would log claude in from the environment instead of the folder, such as
`ANTHROPIC_API_KEY` and `CLAUDE_CODE_OAUTH_TOKEN`, since one set in tmux's environment would run
every account on that key. A closed account can be picked too. With no account at all, the key shows
why. With no state folder, when neither `XDG_STATE_HOME` nor `HOME` is an absolute path, it says so
and opens no picker. The key is bound with one account or none too.

Add account, the picker's `a`, makes the next free `~/.claude-<N>`, from 2 up, and opens
a window beside this one that runs `claude auth login` under it. Once the login ends, the window
asks `claude auth status` whether the new folder is logged in, with `CLAUDE_CONFIG_DIR` set to it
and no API key, token, cloud provider or Console profile from your environment. If the login did
not finish, the window removes the folder it made and says so. When claude gives no answer, as
when it crashes, the window says what happened and leaves the folder.

Once logged in, the window installs cockpit's hooks for the new folder, as `install.sh --hooks` does
with `CLAUDE_CONFIG_DIR` set to it. Then it gives the new folder the folders `main` trusts, so
claude does not ask again there: each `true` trust value in `~/.claude.json` moves under its
folder's path into the new folder's `.claude.json`, and nothing else of that file is copied. It
writes only while the board sees no claude on the new folder. The board does not see one started
outside tmux, or one in a pane whose cockpit hooks have not run on the folder, such as a claude
started on it before its hooks were installed. The window waits for Enter, so you can read what it
did.

The window's copy writes nothing, and says so, when `~/.claude.json` is not there or trusts no
folder, or when the account's folder has no `.claude.json`, which the copy never makes, or already
trusts every folder `main` trusts. It writes the new text to a temp file beside that file, renames
it over the file and puts the file's mode back.

Each start from the picker on an account other than `main` copies the same way, before claude
starts, so a folder you trust under `main` later does not ask again under the others. While the
board sees a claude on that account, or cannot tell, the start copies nothing. Nor does it when
`~/.claude.json` or the account's `.claude.json` cannot be read or parsed, the account's is not a
file, or the write fails. The popup shows why until you press a key. claude starts either way.
`main`'s own files are never written. The new window enters its folder itself before claude starts.
When that folder is gone by then, or can't be entered, claude does not start, the window closes,
and tmux shows `cockpit: claude for <name> did not start: <dir> is gone or can't be entered` until
a key is pressed.

With no account at all the key lists none, so start `claude` once to make `~/.claude` first.

Keep one login per folder: two folders on one login drift apart when the server rotates the
refresh token. Each folder keeps its own sessions, prompt history and settings.

`cockpit-tui accounts switch %N` moves pane `%N`'s claude to another account, the next open one
of `@cockpit_pool`, the accounts it may use, in order:

```tmux
set -g @cockpit_pool "main 2 3"
```

It takes the first account in that order that is not the pane's own and is not closed, as
`cockpit-tui accounts` lists it.

When the pane's claude has the account mod loaded (docs/mod.md, Account switch), the switch restarts
nothing. It bills the pane to that account, and the mod sends the pane's next model requests on the
account's setup-token (see An account's setup-token below), in the same claude and conversation. It
says `%N is billed to <b> through the account mod` on stderr. A pick that is the pane's own login
account drops the bill instead. The tile then names `<b>`. While a pane has a bill, its status line
files no reading for any account, as no run has shown whose allowance it reports then.

Otherwise it restarts, and says why on stderr: `%N restarts under <b>, not through the account mod:
<why>`. The reason is that its claude has not loaded the account mod, that Claude Code's built-in
guard keeps the pane's model requests from the mod, that the mod would refuse the account's
setup-token file (`<b>'s setup-token file at <path> is refused: <why>`, as the mod would refuse the
bill at the next prompt: missing, empty, a symbolic link, not mode 600 in a folder of mode 700, or
not yours), or that the mod refused the account's token, with the mod's own reason. In its words:
`its claude has not loaded the account mod`,
`Claude Code's built-in guard keeps the account mod off this pane's model requests`, or
`the account mod refused <b>'s token: <why>`. A claude that has sent no model request yet has no
mark, as the mod writes `loaded` at its first one, so it restarts too. It restarts
claude under that account, in the same pane and folder, as a new session. Onto an account other than
`main`, it first copies main's trust the same way a start from the picker does, and restarts the
pane either way. The old conversation stays in the old account's folder, and the new claude does not
resume it. The pane then runs claude directly, as a window from the picker does, so a shell you had
in that pane ends with the restart, and the pane closes when that claude exits. An account left out
of the pool, such as a work login, never takes a pane.

In the tmux call that restarts the pane, right after `respawn-pane`, the switch unsets each pane
option the hooks wrote about the old claude: `@panestate`, `@panestate_msg`, `@panestate_ask`,
`@panestate_since`, `@panestate_rl`, `@panestate_ctx`, `@cockpit_cfg`, `@cockpit_cfg_unseen`,
`@cockpit_session`, `@cockpit_transcript`, `@cockpit_resume_dir`, `@cockpit_subs`, `@cockpit_fg`,
`@cockpit_agentview`, `@cockpit_review`, `@cockpit_review_spool`, `@cockpit_review_err`,
`@cockpit_title`, `@cockpit_bill`, `@cockpit_bill_file`, `@cockpit_bill_mod` and
`@cockpit_bill_said`. tmux stops a command list at a command that fails, so a respawn it refuses
unsets nothing. The folder's options, `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and
`@cockpit_dir_before`, stay, and the new claude starts in that folder. Until the new claude's hooks
run, the tile shows no state and names no account, and a layout save records no config dir for
the pane.

It moves only a claude whose turn is over, done or stopped on an error, which is how a turn that
hits its limit ends, and none of whose background subagents still runs, since a restart would
lose a turn still running and end those subagents, and through the account mod one turn's
requests go out on one account. Otherwise it moves nothing and says why. The
reasons include no pool, the pane's account left out of it, no other account open, a reading it
cannot read, a pane that is busy, still runs background subagents or has subagent files it cannot
read, runs no claude or has no account (`?`), and a folder tmux could not enter.

The board's `m` runs the same switch on the selected agent. Its footer lists the key only
on a claude whose hooks say its turn is over, as the switch does not read the pane's own session
transcript, and a refusal stays on the footer until a key. The pane keeps its id, and the board
comes back with it selected. The board's note is the last line the switch wrote on stderr, with
the pane's label in place of its id:

- `✓ cockpit: <label> is billed to <b> through the account mod` after a bill.
- `✓ cockpit: <label> is billed to its login account <b> again` for a pick that is the pane's
  login account.
- `✓ cockpit: <label> restarts under the next open account: <why>` after a restart.
- `✕ cockpit: not switched: <reason>` for a refusal.

After a switch that went through, the board's log gets `switched %N (<label>): <lines>`, with each
line the switch wrote on stderr.

### An account's setup-token (#1817)

`cockpit-tui accounts token <name>` keeps the setup-token of account `<name>`, as
`cockpit-tui accounts` names it, for the account mod (docs/mod.md, Account switch). Run
`claude setup-token`, sign in as that account, and copy the token it shows. Then run the command
and paste the token when it asks:

```sh
cockpit-tui accounts token 2
```

On a terminal it reads one line with echo off, so the paste does not show, and gives the terminal
its settings back after Enter, Ctrl-D, Ctrl-C and a panic. A SIGINT, SIGTERM or SIGHUP sent from
outside while it reads ends it with echo still off: run `stty sane` to get echo back. Else it
reads its whole stdin, as in
`cockpit-tui accounts token 2 < token.txt`. The input, blanks around it aside, must be one token:
`sk-ant-oat01-` or `sk-ant-oat02-`, then letters, digits, `_` and `-`. It writes the token to
`tmux-cockpit/tokens/<name>` under `XDG_CONFIG_HOME`, or under `~/.config` when that is unset or
not an absolute path: a 0600 file in a 0700 folder. Run it again to replace the token. It writes
nothing, and says why, when the name is no account, when the input is empty, is not one token or
is over 4096 bytes, and when the folder is there but is a link, is not yours, or is open to your
group or others. It never prints a byte of its input, and the token is never logged, put in a
tmux option or passed on a command line. The account mod reads the file at each model request
of a pane billed to that account, and refuses the request, sending nothing, when the file or its
folder is not as written here or the file holds no setup-token.

### Auto mode

`@cockpit_switch` says when the switch runs. `key`, the default, leaves it to the board's `m`.
`auto` also runs it, at the end of a turn and when an account closes, for a claude whose own
account is closed:

```tmux
set -g @cockpit_switch auto
```

At each turn end of a pane's own claude, done or stopped on an error, its hook has tmux run
`cockpit-tui accounts auto %N`. That moves the pane as `m` would, with the same refusals, but only
when the pane's account is closed by its kept reading. A pane whose account is open, or that the
board names no account for, stays, and nothing is said. A reading that cannot be read, or that is
no reading, leaves auto mode unable to tell, so the pane stays and the log says why. A move shows
`cockpit: <pane> moved from <a> to <b>: <a> closed <time>`, with `, restarted: <why>` after it
when the move took the restart, and goes to the log, as does each refusal and why the move copied
no trust. Any other value of `@cockpit_switch` is an error in the
log, and nothing moves.

A pane that is already idle when its account closes has no turn end to wait for. Auto mode moves
it at the closing edge: when a pane's status line passes a reading that closes its account, and
the reading kept before it did not, tmux runs `cockpit-tui accounts auto-all <account>`. That takes
each pane the board names that account for through the same move: an idle one moves, and the
switch refuses a busy one, whose own turn end moves it later. An account's first reading counts as
an edge when it already closes the account, as the board has just learned it is closed.

Auto mode acts on the kept reading alone. No run has shown whether the status line's reading
reaches 100% before a turn fails on its limit. If it does not, the turn stops on an error while
the reading does not close the account, and auto mode leaves the pane: the log then says that the
turn failed on `rate_limit` and what the reading said.

A claude with background subagents moves only once they are done. At the turn end, the hook that
writes which subagents are still in flight runs beside the one that runs auto mode, so a subagent
that has just ended can still read as running. The switch then refuses, the log says why, and the
next turn end tries again.

A turn end that a background shell, monitor or workflow task holds does not run auto mode either.
The hook writes no state on that `Stop`, so the turn has not ended for it (#1561). The pane is
tried again at the turn end after the task's end wakes the session.

The closing edge comes once, when the account closes. An idle pane the switch refuses then stays
until its next turn end. Two panes on one account can pass the closing reading at the same moment,
and auto mode then runs twice. A pane that both runs move is restarted twice and ends on the same
account with no turn lost, as the second restart ends a claude that has only just started. A
move through the account mod restarts nothing, so a second one only bills the pane again.

Auto mode needs a board with `accounts auto` and `accounts auto-all`. A board below `TUI_MIN`
runs neither, and one that answers either with its usage, as cockpit-tui 0.8.4 does, is older than
the plugin. Each run then moves nothing and says so on the client with the fix: the stale line, or
`run make tui` for a board that meets `TUI_MIN` (#2087). With `@cockpit_switch key` on such a board
the line shows at each turn end too, since the board alone reads the mode. Any other failed exit
of the board is said there with its first line.

Anthropic's terms do not mention rotating between your own subscriptions, so turning auto mode on
is your own risk call.

## Allowance warnings

A tile shows what is left of its agent's 5-hour and weekly allowance. A window takes the warning
colour, `@thm_error`, when the share left is at or under its line:

```tmux
set -g @cockpit_warn_5h 10
set -g @cockpit_warn_7d 3
```

- A line is a whole number from 0 to 100, in percent. The defaults are 10 and 3. Any other value
  is refused: that window takes no warning colour, and the board's log (`COCKPIT_LOG`) says why.
- The board reads each line at the first allowance it reads. A value already read, a refused one
  too, stays until the board restarts, so a change shows on the next board.
- A read that fails gives that window no warning colour. It is tried again at the next allowance
  the board reads, and the log says so once.
- A weekly figure says `ahead`, as in ` 7d 34% 3d ahead `, when its used share is 15 points or
  more over the share of the week gone since its reset, both as of the reading. That is the rule
  [claude-swap](https://github.com/realiti4/claude-swap) uses. The mark waits 24 hours after a
  reset, when any use would read as far ahead.
- Nothing on the board projects when an allowance runs out.

## Agent names

An entry in `@cockpit_agents` matches the pane's command in any case: `Cursor` marks a
`cursor` pane as an agent, and `claude` marks a `CLAUDE` one.

The name compared is the last part of the command's path, as tmux's `#{b:}` gives it:
`./claude`, `bin/claude` and `/opt/x/claude` are all `claude`, as on the board (#840).
So an entry that holds a `/`, such as `x/claude`, never matches.

Entries are command names, not patterns. When `@cockpit_agents_glob` is unset, an
entry with any character other than letters, digits, `_` and `-` (a `*`, `[0-9]` or
`.`) makes the plugin show a message and use the default list instead of yours. In
an `@cockpit_agents_glob` you set yourself, such characters are plain text, not
wildcards. Some places count a version-shaped command such as `2.1.318`, which
some installs of Claude Code show, as an agent on their own, among them the board
(and its resume key), the info screen, the panel, the background-job poller and the
work dir. Others, such as the status bar, jump, review delivery and the sessions
screen, follow only the names.

A process name that holds glob characters (`*`, `?`, `[...]`) is a pattern to the
shell places and plain text to the board's own list, so such names are unsupported.
A process titled `*` or `c*` counts as an agent at every shell place, among them the
status bar, jump, review delivery, the background-job poller, the work dir and the
board's resume key, but not in the board's own list (#880).

## Hook trace

`@cockpit_trace` says which calls of the subagent hooks (`agent-state sub-*`) and the session hook
(`agent-state session`, #2112) leave a line in
`$XDG_STATE_HOME/tmux-cockpit/trace/<session_id>.jsonl` (`~/.local/state` if not absolute): one
JSON object a line, by `contracts/trace-line.schema.json` (#2119).

- `errors`, the default: a call whose plugin failed, panicked or planned a write beyond its grant.
- `on`: every call.
- `off`: none. A plugin's fault then leaves no sign: the hook exits 0 and prints nothing.

```tmux
set -g @cockpit_trace on
```

A line holds ids, names, counts and times: never a prompt, a tool's input or response, or an
error's text. The session and the prompt are written as 32 hex, every MCP tool as `mcp`, and a
panic's place only when it is under the crate's `src/`. `tmux_calls` counts the read of
`@cockpit_trace` and the switches with the plugins' pane reads, the one call for pane writes
and states, each state sent alone in a call of its own after it (a changed ◆'s recount), a
SessionEnd put-back's read and write, and a poller start's slot read. A plugin's own reads, as
review-gate's label read for a new reason, are not counted. A call with no
state folder, or whose session id is no UUID, writes no line in any
mode, and its fault is lost. So is the fault of a call whose `trace/` the store refuses, which
the board's footer names as `✕ hooks:`. A hook in a tmux pane reads the option and the plugin
switches below at each call, with one tmux call, so a change counts from the next call. A hook outside tmux does not read the option and keeps the default. A value
other than the three, or a server that does not answer the read, fails the call: no plugin runs and
nothing is written, and `hook_run` shows why on the hook's client while the server answers. A clock
before 1970 fails the call the same way, with exit 1, since a line's time could not be written.

A trace file past 1 MiB moves to its name with `.1` added, so one older file is kept beside it.
When a session ends, the hook deletes the trace files nobody wrote for 7 days, whatever the mode.

`cockpit-tui trace` prints a session's lines, the `.1` file first, one call a line: its time, pane,
event, tool, whether the payload was cut, its microseconds and tmux calls, then each plugin with
its time, switch, folders and fault. `--json` prints the lines as the file holds them. It takes a
session id, a pane id, whose `@cockpit_session` names the session, or nothing for the pane it runs
in. It reads its own environment's `XDG_STATE_HOME`. A hook under the env scrub writes to the tmux
server's `XDG_STATE_HOME`, so run trace with that `XDG_STATE_HOME`. A line that is no trace line
of this version (`schema_version` 3) is skipped and counted on stderr.
A session with no trace file prints nothing and
says so on stderr. It writes nothing.

`--otlp` prints the same lines as one line of OTLP JSON `TracesData`, the file exporter's format,
with one span per call. It sends nothing anywhere and opens no port. The trace id is the session's
UUID without its dashes. The span ids are derived from the line, not random: FNV-1a 64 over the line
as the file holds it and how many earlier lines hold the same text. So two reads print the same ids,
and so does a read after the file moves to `.1`, unless an identical line was in the `.1` that move
dropped. No span sets the W3C Random trace flag. An OTel SDK generates random ids by default
([ID Generators](https://opentelemetry.io/docs/specs/otel/trace/sdk/#id-generators)), and the API
asks only that an id has a non-zero byte
([SpanContext](https://opentelemetry.io/docs/specs/otel/trace/api/#spancontext)). A span starts at
the line's second, so its start is to the second, and ends its microseconds later. Each plugin is a
span event. A panic's place goes in the `code.*` keys. A place outside the schema's form writes no
`code.*` key, the fault's kind is still written, and one stderr line counts those places. A fault,
or a drop by a plugin that is not observed, makes the span's status an error. A line whose time OTLP
cannot hold, a plugin's time past the int64 range included, or whose id hashes to zero, makes no
span and is counted on stderr. A session of all zeros is refused, as OTLP has no such trace id.

```sh
cockpit-tui trace %3
```

## Plugin switches

`@cockpit_plugin_<name>` switches one plugin of the hooks (#2119). There are six:
`subagent-log`, which writes the subagent log (docs/reference/states.md, "Subagent event log"),
`session`, which keeps a pane's session id, folder and transcript as its options (#2112,
docs/reference/states.md, "Session identity"), `wake`, which wakes the board's poller when a
session starts, takes a prompt or stops (#2255, #2112, docs/reference/states.md, "Agent view and
background jobs"), `pane-state`, which lifts a finished lead to running when a teammate idles
and writes running at a prompt, a subagent's start or a tool call's start or end (#2112,
docs/reference/states.md, "Deliberately unwired" and "Hooks"), `review-gate`, which flags a
finished turn's unreviewed diff with the ◆ (#2112, docs/review.md, "Review the agent's
changes"), and
`writes`, which lists the file a file tool wrote in its session's list (#1658, the same section).

- `on`, the default: the plugin runs.
- `off`: the plugin does not run. `subagent-log` off gives the board no subagent rows. At a
  session's end it deletes nothing either: the session's log stays, and so do the logs and lists
  nobody wrote for 7 days, as that sweep is the plugin's. The trace's own sweep still runs.
  `session` off saves no session id, folder or transcript on the pane. `pane-state` off leaves a
  finished lead on done when a teammate idles, and a pane's state as it is at a prompt, a
  subagent's start or a tool call's start or end. `review-gate` off leaves the ◆ and its reason
  as they are at each `Stop`. `writes` off lists no file, so a file it
  wrote is in no list and flags every pane on its tree with the ◆. With `@cockpit_trace` `on`, each call's line names
  the plugin as `off`.
- `observe`: the plugin runs and none of its writes is made, and no wake. Under the default
  `@cockpit_trace` each call where it planned one leaves a trace line that names the plugin as
  `observe`, the dropped folders, `pane` for the pane's options, `fleet` for a state's sums, and
  `board` for the wake. A state is dropped whole, as `pane`, `fleet` and `board` (#2112).

```tmux
set -g @cockpit_plugin_subagent-log observe
```

A hook in a tmux pane reads the switches in the same tmux call as `@cockpit_trace`, so a change
counts from the next call. Outside tmux every plugin is `on`. A value other than the three fails
the call as an unknown `@cockpit_trace` does: no plugin runs and nothing is written. An option
for a name not listed here is never read.
