# cockpit-tui command line

cockpit-tui's verbs, what it prints for scripts, its action file, its exit codes and its files.

## cockpit-tui verbs

`cockpit-tui -h` or `--help` prints the usage:

```
cockpit-tui board [--select %N] [--note <file>] | pick | files <dir> [--select <name>] [--hidden] [--ignored] [--filter <text>] | branch [-C <dir>] | info [--text|--json] %N | workdir [--source] %N | workdir --set <dir> %N | pane <name> | label %N | accounts [pick | start <name> %N | switch %N | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file>] | sessions [--needs] [--current $N] | layouts [--resurrect continuum|resurrect] | panel %N [--resume <state> --last ok|failed:<why>|hidden | --ask <file> <a> <b>] | view [--line N] [--] <file> | basket add %N <file> | ask-rules check|accept | msg send --launcher <path> --session <id> <to> <summary-file> <body-file> | msg read --session <id> <msg_id> | msg who | layout save | layout list | layout plan <save>|latest | layout restore <save>|latest | resume running <id> | resume live | resume command <id> <folder> <pane> | subs reconcile | poke | poll [--once] | state recount %N | state sweep [SEQ] | trace [%N|<session-id>] [--json|--otlp] | concede <line> | --rows | --json | --version | -h
```

`info %N` is the info screen, `info --text %N` its rows as text, and `info --json %N` the work dir
as JSON ([The info screen](../board.md#the-info-screen)). `workdir %N` prints the board's dir for one
pane, and `label %N` how a message names it. `trace` prints one session's hook trace: by session id,
by pane through its `@cockpit_session`, or with no argument for the pane it runs in, as text, with
`--json` as the lines themselves, or with `--otlp` ([Hook trace](options.md#hook-trace)).
There is no `fleet` or `ask` verb: an unknown word, or none, exits 2 with
`cockpit-tui: unknown screen <word>` and the usage, and the board reaches those through the action
file and the shell scripts. An argument that is not UTF-8 is refused before any verb runs, with exit
2 and no usage, in one line that names its place (1 for the first after `cockpit-tui`) and shows its
bad bytes escaped: `cockpit-tui: argument 1 is not UTF-8: "\xFF"`.

The usage line leaves out `hook`, `git-flags` and `diffstat`, which only the
plugin's scripts call.

| verb | arguments | exit |
|------|-----------|------|
| `board` | `--select %N` and `--note <file>`, each at most once | 2 with the error and the usage line for any other argument |
| `view` | `[--line N] [--] <file>` | 0, with `edit <line>` on stdout after `e` and nothing after a close. 2 for a bad argument or no terminal. A file it cannot show is a note on screen, not an exit |
| `hook --abi` | none | 0, after it prints the hook ABI number |
| `accounts` | none | 0, with a `cockpit-tui: accounts: skipped <path>: <why>` line on stderr for each `.claude` or `.claude-…` entry that is no account, in the entries' path order. The reasons are `bad name, a name is letters, digits, - and _`, `clashes with main, the name of ~/.claude`, `not a folder`, `cannot be resolved, <error>` and `same folder as <name>`. stdout holds the accounts alone, each name and folder padded to the longest. The picker and the board show no skipped entry. 1 with `cockpit-tui: accounts: <why>` on stderr: `no account: no ~/.claude folder, and no ~/.claude-<name> folder`, a HOME that is not absolute or cannot be read (`HOME <dir> cannot be read, <error>`), or no state folder. With no account, the skipped lines come before the reason. 2 for a bad argument |
| `accounts dirs` | none | 0, with `<name>\t<folder>` a line per account in `accounts`' order, the folder resolved and printed as its bytes, and nothing with no account. 1 with nothing on stdout when HOME cannot be read or a folder holds a newline, and 1 with `cannot print: <why>` when stdout takes no write. It asks claude nothing and reads no state folder |
| `accounts token <name>` | the token on stdin | 0, with `cockpit-tui: accounts: <name>'s token is in <path>` on stdout. On a terminal it prompts `Paste <name>'s setup-token, then press Enter: ` on stderr. 1 for a refusal, its reason on stderr after `cockpit-tui: accounts: `. Before stdin is read it refuses no config folder, a HOME it cannot read, `"<name>" is not an account` and an account folder that is not UTF-8. Every refusal after that reads `nothing was written: <why>`, where an input's `<why>` is `the input is empty`, `the input is not one setup-token` or `the input is longer than a setup-token can be`, and no refusal holds a byte of the input. A setup-token starts `sk-ant-oat01-` or `sk-ant-oat02-`. 2 for a bad argument |
| `accounts pick` | none | 0 after it writes `start <name>` (`1` to `9`, ↵, or a click on the selected row) or `add` (`a`) to `COCKPIT_ACTION`'s file, else to stdout. 1 on cancel. 2 for no account, a HOME it cannot read, no state folder, a refused `accounts/` folder or no terminal, said once on stderr. 3 when the action cannot be written |
| `accounts start <name> %N` | none | 0 once tmux opens the account's window. When it copied no trust, the reason is on stderr, such as `cockpit-tui: accounts: claude runs on account <name> in <panes>, so no trust was copied` with the pane ids a space apart, and the window opens all the same. A copy that went through or found nothing to copy prints nothing. 1 with `cockpit-tui: accounts: <why>` on stderr when the accounts cannot be read, `"<name>" is not an account`, `%N is not there`, `COCKPIT_CLAUDE` holds `=` or starts with `-`, the folder the window would open in is gone or can't be entered (`no window opened for <name>: <dir> is gone`, or `... can't be entered`), or tmux opens no window. It checks that folder before it copies any trust. 2 for arguments that match none of the `accounts` forms |
| `accounts switch %N` | none | 0 after it billed the pane, dropped its bill or restarted it. Its last stderr line says which: `cockpit-tui: accounts: %N is billed to <b> through the account mod`, `... %N is billed to its login account <b> again` or `... %N restarts under <b>, not through the account mod: <why>`. A line before it says why a restart copied no trust. 1 for a refusal, with the reason on stderr and nothing restarted, such as `%N runs no claude, so there is nothing to switch`, `%N is running a turn: switch it once it is done`, `%N waits for an answer in its turn: switch it once it is done`, `%N has no state from its hooks yet, so a turn may be running: switch it once it is done`, `%N has background subagents still running: switch it once they are done`, `the board names no account for %N, so the switch cannot tell which one it leaves`, `@cockpit_pool names "<n>" twice`, `%N runs on account <a>, which @cockpit_pool leaves out, so it stays there`, `no other account in @cockpit_pool is open: <b> closed <time>`, `account <b>: <why>, so the switch cannot tell whether it is open`, `tmux gave no @cockpit_pool: <why>` or `%N was not restarted under <b>: <dir> is gone` (or `... can't be entered`). A subagent file it cannot read, or an `@cockpit_subs` that is not a count, refuses before the turn state with `%N was not restarted, as the switch cannot tell whether its background subagents still run: <reason>`, the reason `cannot read <path>: <error>` or `cannot read @cockpit_subs of %N: "<value>" is not a count`. A `@cockpit_bill_said` of `refused <b>` with no reason refuses with `%N's @cockpit_bill_said reads "refused <b>", a refusal that names no reason`. It also exits 1 when tmux does not answer the read of `@cockpit_bill_mod` and `@cockpit_bill_said`, or refuses the bill or the respawn |
| `accounts auto %N [limit]`, `accounts auto-all <name>` | none | 0 with nothing done when `@cockpit_switch` is unset or `key`. With `auto`, 0 after each move or refusal, with nothing on stdout. Each goes to the log, and a move is also shown on the pane's client. A kept reading it cannot read is logged, and the exit is 0. 1 with `@cockpit_switch is "<value>": key or auto` on stderr and in the log for any other value, `off` included. The same exit comes with `tmux gave no @cockpit_switch: <why>` when tmux does not answer the read of the option, and when the accounts cannot be read or there is no state folder. `auto-all` takes each pane the board names `<name>` for, in tmux's order: a refusal is logged and the next pane goes on, and an error ends the run. It also exits 1 when the board cannot name the account's panes, as for a name that is no listed account or an unread agent list, and logs `accounts auto-all <name>: <reason>` |
| `accounts add %N` | none | 0 once tmux opens a window after `%N`'s, named `add account <N>`, in `HOME`, that runs `<@cockpit_tui_cmd> accounts login '<dir>' '<dev>:<ino>'` on the new `~/.claude-<N>`, the folder's device and inode as it was made. `N` is the smallest from 2 to 999 that no entry holds, and the folder is made with mode 0700. 1 with the reason on stderr when `HOME` is not absolute, `%N is not there`, `@cockpit_tui_cmd` is unset or empty, no folder from 2 to 999 is free, tmux does not answer the read of `@cockpit_tui_cmd`, the folder cannot be made (`cannot make <dir>: <error>`), the claude path is refused, or tmux opens no window. Once the folder is made, any failure removes it, still empty |
| `accounts login <dir> [<dev>:<ino>]` | a line, to close | The login window's command. It runs `<claude> auth login` through `/bin/sh` with `CLAUDE_CONFIG_DIR` set to the folder and without the variables below, in its own terminal, and waits for it to end. It catches SIGINT, so Ctrl-C ends the login and not this command. A SIGHUP, the window closed, ends the login with SIGKILL. However the login ends, it then runs these steps. A Ctrl-C while it waits for `auth status` stops that wait, kills it with its process group, and removes the folder on the same terms as a login that did not finish: `stopped by Ctrl-C, so no account was added and <dir> is removed`. It takes only a folder `accounts add` makes, `$HOME/.claude-<N>` with `N` from 2 to 999, a folder and not a link. Any other path is left as it is, with `<dir> is no folder accounts add makes, so it is left as it is`. It asks `<claude> auth status` with `CLAUDE_CONFIG_DIR` set to the folder and without `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY` and `ANTHROPIC_PROFILE`, and waits up to 30 s. Exit 0 is logged in. Exit 1 with JSON whose `authMethod` is `none` is not logged in, and only that field is read. Any other end is no answer, `no word on whether <dir> is logged in, as <why>, so it is left as it is and no step ran`, with output that is not JSON or another `authMethod` escaped onto one line and cut to 120 characters. Not logged in, it removes the folder only while the mark given still matches the folder's device and inode, else it says `the login is not finished: <dir> is not logged in, and it stays, ...`. Logged in, it prints `account <N> is logged in, its folder <dir>`, installs the hooks (`its hooks are installed`) and copies main's trust. The trust step first says `no claude in tmux runs on account <N> as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen`, then what the copy did. A step that fails says why on stderr after `cockpit-tui: accounts: `. Then it prints `Enter closes this window` and reads a line, with SIGINT at its default, so Ctrl-C closes the window too, except after a SIGHUP. 1 when a step failed |
| `accounts kept <file>` | none | One line on stdout, and it reads no account. 0 with the file's sig, `file\|<mode>\|<owner>\|<size>\|<inode>\|<mtime>.<ns>`, links not followed. 1 with the refusal, checked in this order: `it is a symbolic link`, `not a regular file`, `the file is empty`, `file mode <m>, not 600`, `the file is not owned by this user`, `its folder is a symbolic link or not a folder`, `folder mode <m>, not 700`, `the folder is not owned by this user`. A path that is not absolute, holds a control character, or whose file or folder cannot be read gives `the file is missing or not reachable`. 1 with `cockpit-tui: accounts: kept: cannot print: <why>` on stderr when stdout takes no write |
| `pane <name>` | none | 0 with the id of the one pane whose own `@cockpit_role` is `<name>`, alone on a line. Each pane's own value is read with `show-options -p`, so a window or global `@cockpit_role` matches no pane, and the value is matched whole, so a newline in it never makes a line of its own match. 1 with nothing on stdout and `cockpit-tui: no pane is named <name>` or `cockpit-tui: tmux is not reachable` on stderr. 3 when several panes hold it, with `cockpit-tui: <n> panes are named <name>: <ids>` on stderr and nothing on stdout. 2 with `cockpit-tui: pane needs one name, with no newline or \x1f in it` for no name, an empty one, two, or one holding a newline or `\x1f` |
| `concede <line>` | the line | 0 after it prints what it did. It checks the pane (`TMUX` set and `TMUX_PANE` a pane id), then the line, then the state folder, and keeps the line's first 400 characters in `review/concede-<key>`, replaced whole through a temp file. 1 with `cockpit-tui concede: <why>; nothing recorded` on stderr |
| `git-flags [--filters <dir>]` | none | 0, with the fixed git safety flags one word per line, and without starting git. With `--filters <dir>`, the `-c` overrides that blank every filter driver `<dir>`'s config names. 1 with `cockpit-tui: refusing: filter driver name contains '='` on stderr. 2 with `usage: cockpit-tui git-flags [--filters <dir>]` for any other argument |
| `diffstat <root>` | none | 0, with `<add>\t<del>\t<new>\t<pm>`, the board's diff count against HEAD: an unborn HEAD counts the tree as new, and `+a -d` are tracked lines only, as on the board. 1 when `<root>` is not a repo, git fails to read HEAD or the diff fails. 2 with `usage: cockpit-tui diffstat <root>` for anything but one argument. 3 when its git runs past 20 s, with `cockpit-tui: diffstat: git timed out after 20 s` on stderr |

`HOOK_ABI` in `scripts/lib/tui.sh` holds the hook ABI the plugin expects. When the
plugin loads a binary that meets `TUI_MIN`, it asks `hook --abi` (`hook_abi_ok`).
On any other answer it shows `TUI_ABI_MSG`, "cockpit-tui is not on the plugin's
hook ABI N: run make tui", and `install.sh --check` fails its cockpit-tui row with
that message as the fix. Unpinned, tui-fetch keeps such a binary, so the fix is a
build from the tree.

`tui_refusal` (`scripts/lib/tui.sh`) gives the one line for a binary the plugin
refuses, the reason and then the fix. The fix is `TUI_FIX`, "run make tui, or
scripts/tui-fetch (prefix U does it only with @cockpit_tui_fetch on)", unless the
line says otherwise:

- older than `TUI_MIN`: `cockpit-tui[ <version>] is older than the plugin[, which needs
  <TUI_MIN>]`, the bracketed parts only when the caller gives a version. `hook_run`
  gives none
- silent on `--version` within `TUI_BOUND`: `cockpit-tui at <path> did not answer
  --version within <TUI_BOUND> s`
- not asked, with no bound to ask it with: `<BOUND_MISS>, so cockpit-tui at <path> was
  not asked --version`, with `BOUND_FIX` as the fix
- any other: `no cockpit-tui runs at <path>`

## Agent listing

`cockpit-tui --json` prints an array of objects, pretty-printed, one per agent pane and never
a non-agent pane. Each object has exactly these 16 keys, in this order:

```
id, where, state, title, doing, said, asked, msg, since, loc, diff, review,
session, path, dir, job
```

`where` is `sess:idx`, and nothing else: the window name is not carried. `title` is the pane's
label: the agent's name in the tab's own format, its session name else its folder's, else the window
name, then `(no title)`. `since` is seconds or `null`. `diff` is the board's stat cell (`+a -d`,
`?N new`, `clean`, `no repo`), or `unresolved` with an empty `loc`, or `git slow`, whose `loc` is
empty only while rev-parse has not answered, or `git timed out` ([The board as the review
queue](../board.md#the-board-as-the-review-queue) says when each shows). `--json` waits for git, so
its `diff` is never the board's blank. `state` is one of
`needs-input | running | done | error | ""`.

`cockpit-tui --rows` prints the same panes tab-separated, 8 fields, no header. Its `since` is
the age as the board prints it:

```
glyph \t id \t where \t title \t (msg if needs-input else doing) \t since \t loc \t diff
```

Both exit 1, with `cockpit-tui: tmux is not reachable` on stderr, when the `list-panes` call
fails, so a wrapper can tell the two quiet answers apart: `[]` with exit 0 is "no agents", exit
1 is "no tmux".

## The action file

The board and the panel write exactly one line, `\n`-terminated, to `$COCKPIT_ACTION` on exit.
Nothing else is ever written there. With `COCKPIT_ACTION` unset, the board prints the line on
stdout instead, and refuses an action that has an expected value (below):

```
jump %N · review %N · panel %N · layouts %N            (the board)
kill %N · resume %N · switch %N                         (the board's x, o and m)
paste %N · send %N                                      (the panel)
```

The verb is `[a-z]+`, the argument is a tmux pane id. The binary executes nothing.
`scripts/cockpit-board` also takes `deliver %N`, which the board never writes, and answers it with
`cockpit: replying from the board is not wired up yet`. Other verbs that write to
`COCKPIT_ACTION` (`accounts pick`, `sessions`, `layouts`, `layout restore`) give their own lines.

`paste` and `send` carry text, which goes to `$COCKPIT_ACTION.text`, mode 0600. Control
characters other than tab and newline are dropped from it, bidi controls and U+2028 and U+2029
too. With `COCKPIT_ACTION` unset the panel refuses them and exits 1 with
`cockpit-tui: <verb> needs COCKPIT_ACTION to carry its text; nothing was sent`. A send that
carried the pane's basket also writes `$COCKPIT_ACTION.basket`, created new with `O_NOFOLLOW`, mode
0600, and the wrapper clears the basket once the paste lands, and only while it still holds
what was sent.

An action whose board entry has an expected value also writes `$COCKPIT_ACTION.expect` before
the action line, under `.text`'s rules: created new with `O_NOFOLLOW`, mode 0600, never over a
file that is there. It is one `\n`-terminated line, every control character dropped (`\t` and
`\n` too), at most 1 KiB (`EXPECT_MAX`). A longer value is refused, not cut, and the board
exits 1 with nothing written, as is an empty one. For `kill` it is the target pane's id and
`#{window_id}` (`%12 @9`) when the confirm opened, not its name: agent windows tend to share
one (`claude`), and a pane moved into a namesake would pass a name check. The wrapper reads the
pane's `#{window_id}` again and refuses with a `✕` note when it differs. For `resume` it is the
session id the row showed. The wrapper resumes only a lowercase UUID (`8-4-4-4-12` hex) that the
pane's `@cockpit_session` still holds. A pane with no `@N` window id is not offered the kill:
`x` shows `✕ nothing done: <sess:idx> has no window id to check, kill not sent` and opens no
confirm. Only ASCII control characters are dropped (`is_ascii_control`), so the bytes match
what a shell `read` sees, and a C1 character such as U+009B stays. With `COCKPIT_ACTION` unset
such an action is refused, exit 1. `scripts/cockpit-board` removes `act.expect` before each run
of the board, so one trip's value never stands in for the next.

Beside `.text`, `$COCKPIT_ACTION.cmd` is one line: the pane's `#{pane_current_command}` when the
panel captured it. Both files are written before the action line, each created new with
`O_NOFOLLOW`. `scripts/cockpit-panel` reads the pane's current command again just before the
paste. When the two differ (a Claude Code that exited would take the answer as shell input), it
pastes nothing, logs it, and says `cockpit: the pane now runs <now>, not <then>; nothing sent`.
It also compares the pane's work folder, the one the board shows, with the one it read when the
panel opened, since the same command in another folder is another session or repo. On a change
it pastes nothing and says `cockpit: the pane's folder is now <now>, not <then>; nothing sent`.
A pane gone by then gets `cockpit: the pane %N is gone; nothing sent`.

**Steps stay open.** An action taken from the Steps view also leaves `$COCKPIT_ACTION.state`,
written before the action line, created new with `O_NOFOLLOW`, mode 0600. It holds what the
view needs to come back: a `cockpit-panel-state 1` head, the pane, the captured command, the
label, the step the action was for, the verb, then one
`step <done 0|1>\t<lang>\t<note>\t<cmd>` line per step (`\\`, `\n`, `\r`, `\t` escaped).
After running the action the wrapper moves it aside and runs the binary again in the same popup:

```
cockpit-tui panel %N --resume <state> --last ok|failed:<why>
```

(`--last hidden` is the other resume: [Hiding the panel](../panel.md#hiding-the-panel).)

`ok` marks that step `✓ inserted` or `✓ sent`, by the verb (earlier rounds' steps `✓ done`: the
state file keeps no verb per step), and selects the next one with a command. `failed:<why>`
shows why as an error note and marks nothing. The loop ends when the binary exits with no
action, or with one taken anywhere but Steps. The binary reads the file back strictly: no
symlink, a regular file of at most 64 KiB (checked before the open, which is non-blocking, and
again on the open file), version 1, at most 64 steps, every line in its place, and the pane must
be the one it was opened on, or it opens on Home with an error note. The command written back is
the captured one, so the wrapper's pane guard still compares against what the steps were written
for. The binary still executes nothing: every paste and Enter is the wrapper's.

The wrapper ends every action in one line, a `display-message` on the pane, or the
`COCKPIT_PANEL_NOTE` file with a failure starting with `✕` when the board opened the panel:
`cockpit: inserted N chars into <label>` for `paste`, `cockpit: sent to <label>` for `send`,
`cockpit: could not load the paste buffer; nothing sent to <label>` or
`cockpit: could not paste into <label>; nothing sent` when tmux refuses (tmux's error goes to
the log). Under `COCKPIT_READONLY` it sends nothing to the pane and writes nothing to tmux. It
only logs what it would have sent, and a panel opened from the board notes
`✕ cockpit: COCKPIT_READONLY is set; nothing sent`.

## Exit codes

`0` normal (an action was written, or none), `1` runtime failure (tmux unreachable, the board
or the panel with no terminal), `2` usage error (unknown verb, bad pane id, a bad
`COCKPIT_PANEL_MODE`), and for the screens that open on /dev/tty (`pick`, `files`, `branch`,
`sessions`, `layouts`, `accounts pick`) no terminal to draw on. The board's key never fails
silently: a missing or unusable binary and a non-zero exit each end in one message. `3` and `4`
mean what each verb says: `pane <name>`, `accounts pick` and `diffstat` in the table above,
`label` in [The info screen](../board.md#the-info-screen), `state` and `state sweep` in
[tui-code.md](../contributing/tui-code.md#the-state-verb), `sessions` and `layout restore` in
[layouts.md](../layouts.md), and `hook` in [states.md](states.md).
`layouts` exits 3 when its action cannot be written.

A verb that prints through `out` (every printing verb but those that write stdout themselves: pick,
files, branch, resume, `accounts dirs`, `accounts kept`, msg, layout and hook) ends with exit 0 and
no line when its reader has gone, as in `cockpit-tui --json | head -1`. Any other failed write ends
it with exit 1 and `cockpit-tui: cannot print: <error>` on stderr, never a panic. A line a verb
writes on stderr goes through `out::err_line()`, which drops a failed write: the line is lost and
the verb keeps its exit code, never a panic. A failed terminal restore goes through it too:
`backend::restore()` restores every screen, on stdout for the screens that `backend::init()` opens
and on /dev/tty for the ones `pick::open_screen()` opens, and writes
`cockpit-tui: cannot restore the terminal: <error>`. `ratatui::restore()` prints such a line with
std's eprintln macro, which panics on a failed write, so `tui/clippy.toml` refuses it and the
ratatui functions that reach it. The board's SIGHUP and SIGTERM handler does not call
`backend::restore()`, which is not async-signal-safe: it hands the terminal back with `push`'s
`restore_now()`, which ignores a failed `write` or `tcsetattr` and writes no line. A failed cursor
show at a screen's exit goes through `out::err_line()` too. ratatui-core's `Terminal` shows a hidden
cursor on its drop and prints a failure with that macro. cockpit-tui's backend writes
`cockpit-tui: cannot show the cursor: <error>` and returns `Ok`, so the drop's own print never runs.

## Files

**The store.** `LocalStore` keeps one file per key under
`$XDG_STATE_HOME/tmux-cockpit/store`, a folder of mode 0700. A file holds the line
`cockpit-store 1`, then `rev <n>`, then the value as one line of JSON. A put takes
`<key>~lock` with non-blocking retries for up to a second, checks the revision and
records the new one in the lock. It then writes `<key>~tmp` (`O_EXCL`,
`O_NOFOLLOW`, mode 0600), fsyncs it and renames it over the key. A read takes only
a regular file of at most 64 KiB, opened `O_NOFOLLOW|O_NONBLOCK`. Anything else
reads as no value.

**The log.** One line per event, `<unix_micros> <text>`, append-only, only when `COCKPIT_LOG` is
set. The text is escaped as `layout::restore::escaped` escapes it: each character
`pick::breaks_line` names is written as `escape_debug` writes it (`\n`, `\r`, `\u{2028}`), so an
event stays one line whatever a path or a reason holds. Past `LOG_CAP`, 1 MiB, the file moves to
its name with `.1` added, and one generation is kept.
