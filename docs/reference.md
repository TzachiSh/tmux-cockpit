# Reference

The cockpit tmux options, the environment variables cockpit-tui reads, its verbs, what it
prints for scripts, its action file, its exit codes and its files.

## Options

Set these before the plugin's `run-shell` line, like every other cockpit option.

| option | default | does |
|--------|---------|------|
| `@cockpit_board_key` | `w` | rebinds the board. `off` leaves stock tmux alone |
| `@cockpit_board_window` | unset | `on` parks the board in a window instead of a popup, mirroring `@cockpit_review_window` |
| `@cockpit_board_return` | `on` | `off` makes `r` and `f` one-way: the board closes and stays closed. Read by `scripts/cockpit-board` after each action |
| `@cockpit_warn_5h`, `@cockpit_warn_7d` | `10`, `3` | the share left, in whole percent, at or under which a tile's 5-hour and weekly window take the error colour (docs/configuration.md, Allowance warnings). Each is read at the first reading the fetch parses. A value that is not a whole number from 0 to 100 is refused: that window has no line, and the log (`COCKPIT_LOG`) says why. A value already read, a refused one too, stays until the board restarts. A read that fails gives that window no line. It is tried again at the next reading, and the log says so once |
| `@cockpit_tui_fetch` | `off` | `on` runs `scripts/tui-fetch` in the background on every config load (start, `prefix R`, tpm's `prefix U`). Off, nothing is ever fetched from the config load path, and `scripts/tui-fetch` by hand is the way in |
| `@cockpit_tui_version` | unset | pins the release tag `scripts/tui-fetch` fetches, read as written: `cockpit-tui-v<ver>`. The lowest pin it takes is `TUI_TAG`, `cockpit-tui-v` and `TUI_MIN` from `scripts/lib/tui.sh`. A pin below `TUI_MIN` is refused: tui-fetch says so, names `TUI_TAG`, and fetches nothing |
| `@cockpit_trace` | `errors` | which hook calls leave a line in `trace/<session_id>.jsonl` under the state folder's `tmux-cockpit/`: `errors` a call whose plugin failed, panicked or planned a write beyond its grant, `on` every call, `off` none. A dispatched verb in a tmux pane, a sub verb or `session`, reads it with the plugin switches in one tmux call at each call, so a change needs no reload. Outside tmux it is `errors`. Any other value, or a tmux that does not answer the read, fails the call with exit 1, and no plugin runs (docs/configuration.md, Hook trace) |
| `@cockpit_plugin_<name>` | `on` | switches one hook plugin, `subagent-log`, `session`, `wake`, `pane-state`, `review-gate` or `writes`: `on` runs it, `off` does not run it, `observe` runs it and drops each write it plans, its pane writes, its wake and its state. The trace line names `off` and `observe`. Read with `@cockpit_trace` in its one tmux call. Outside tmux it is `on`. Any other value fails the call with exit 1, and no plugin runs (docs/configuration.md, Plugin switches) |
| `@cockpit_board_wake` | (state) | read-only: one `wait-for -S cockpit-board-<pid> ; ` per running board, the command that wakes it. Appended at start, removed on `q`. An entry a signal or a crash leaves is dropped by the next board's start |
| `@cockpit_panel_key` | `f` | binds the panel (`cockpit-tui panel %N` through `scripts/cockpit-panel`) to a prefix key. `off` leaves stock `find-window` on `f` |
| `@cockpit_panel_mode` | `auto` | `pc`, `tablet` or `auto`: how the panel is shown. `auto` is tablet under Termux (`TERMUX_VERSION` set, or `PREFIX` under `com.termux`), pc elsewhere. Read at load and handed to the popup as `COCKPIT_PANEL_MODE`. Any other word shows a message and binds `auto` |
| `@cockpit_panel_effort` | `medium` | the panel's `claude -p --effort`: `low`, `medium`, `high`, `xhigh` or `max`. Read by `scripts/cockpit-panel` at each open, so setting it needs no reload, and handed to the binary as `COCKPIT_PANEL_EFFORT`. It also picks how much a local Explain reads. Which levels a model takes depends on the model |
| `@cockpit_md_view` | `on` | `cockpit-tui view` shows markdown rendered, and code and other text files numbered, and highlighted when the language is known. With `off`, a clicked file and the file browser's `↵` go to the editor instead, for every file. Read by `scripts/tmux-open-path` at the click |
| `@cockpit_panel_bound` | (state) | the key the last load bound the panel to. Every cockpit key keeps one (`@cockpit_<name>_bound`, `<name>` as in its `@cockpit_<name>_key`), so a reload that turns a key off or moves it gives the old one back to stock |
| `@cockpit_board_client` | (state) | a pane option: the client that pressed the board or review key there in its popup form, so the board's jump moves that client and not the most recently active one. Read and cleared when the board starts. The window forms pass `-c` instead |
| `@cockpit_branch_client` | (state) | a pane option: the client that pressed `prefix b` there, so the branch popup's jump to another worktree moves that client and not the most recently active one. Read and cleared when `tmux-branch` starts |
| `@cockpit_layout_keep` | `50` | how many of the newest layout saves `cockpit-tui layout save` keeps. Of the older ones it keeps one an hour for 24 h and one a day for 7 days ([Layout saves](layouts.md#layout-saves)). Read at each save. A value that is not a whole number of 1 or more refuses the save, and the line says why |
| `@cockpit_layout_interval` | `15` | minutes between the default poller's timed layout saves ([Layout saves](layouts.md#layout-saves)), from 1 to 999999; `off` stops them, and the window and pane changes still save. Read at each poller tick. Any other value runs no timed save, and the doctor's `layout-save` row warns |
| `@cockpit_giveback` | (state) | `<name>:<key>` words joined by spaces, or one per line each after a newline when a key holds a space or a tab: old keys, still bound with cockpit's note, that a reload could not give back to stock (tmux's own binding could not be read), retried on the next load |

The popup is `-w 90%`, wider than the 70% the pickers use, because a 70% popup
on a 120-column terminal is an 84-column board, which is one tile column. The
height is whatever `@cockpit_popup_height` gives, like every other cockpit
popup.

`@cockpit_board_wake` is how the state hooks wake the board: after a
transition `agent-state` runs it with `run-shell -C`, in the tmux call it
already makes, and each board pulls its next tick forward. See "Push wakeups" in [tui.md](tui.md#push-wakeups).

Read-only, and owned by bash: `@cockpit_session`, `@panestate`,
`@panestate_msg`, `@cockpit_review`, `@cockpit_review_spool`, `@cockpit_title`,
`@cockpit_role` (a pane's own name, which `scripts/tmux-rename pane` writes),
`@panestate_rl` (the allowance `scripts/agent-context` writes),
`@cockpit_cfg` and `@cockpit_cfg_unseen` (the config dir the hooks saw, and their mark that they
could not record it: `1` when the env scrub hid it, `bad` when it holds a control character),
`@cockpit_resume_dir` (the folder the session started in, which a layout save keeps), `@thm_*`.

Read-only to the board, and written by other cockpit-tui verbs: `@cockpit_dir` and
`@cockpit_folder`. The session hook verb (`hook session`) sets both from the payload's folder,
and `workdir --set` from a folder set by hand, which `agent-state dir` gives it. The hook
verb `sub-end` unsets them at `SessionEnd` and puts a recorded folder back by the same write
(`data::set_workdir`), as [states-and-hooks.md](states-and-hooks.md#working-tree)
describes.

## Environment

| variable | does |
|----------|------|
| `COCKPIT_ACTION` | file the one action line is written to. Unset sends it to stdout, except `layout restore`'s, which then goes nowhere |
| `COCKPIT_TMUX` | overrides the tmux argv. The value is split on whitespace, so `tmux -L sock` works, but a tmux path holding a space can't be named here: reach it through a wrapper script or a symlink. Unset follows `$TMUX` to whatever socket the pane is on. `-u` follows the words: tmux prints a client's answer with each control character and non-ASCII byte as `_` unless TMUX is set or the locale names UTF-8, and the reads split on `\037`. Each call waits up to 2 s (`TMUX_WAIT`): past that the client is killed with its process group and the call fails as for a server that is gone, and `COCKPIT_LOG` gets `tmux <command> did not answer in 2 s, killed`, the command's first word and no more of its argv. A write tmux took before the kill still lands, though its caller sees it fail |
| `COCKPIT_TEST_TMUX_GUARD` | the test guard on tmux, on in any debug build and wherever this is set to anything but `0` (`.cargo/config.toml` sets it for whatever cargo starts, `cargo run` included). The basket then runs tmux only on a `-L`/`-S` server or a stub. Every other tmux call, through `data::tmux` (the agent list, the theme, the pane reads, `tmux_set`), push's `wait-for` and the board's tile previews, runs a plain `tmux` only with `TMUX` unset and `TMUX_TMPDIR` an existing folder, as cargo's runner starts a test binary, and reads anything else as tmux giving no value: a test binary started by hand reads nothing of the caller's server, in whatever test. `COCKPIT_TEST_TMUX_GUARD=0 cargo run` lifts it from inside tmux. The board's footer says so once per run, until a key. A release build run outside cargo, as the plugin runs it, has it off |
| `COCKPIT_LOG` | append target. `scripts/cockpit-board`, `scripts/cockpit-panel` and `scripts/tm`'s accounts picker set it by `tui_log` (`scripts/lib/xdg.sh`): to the one they were started with, else to `$XDG_STATE_HOME/tmux-cockpit/tui.log` (`~/.local/state` if not absolute), and `tui_log` makes its folder. With neither, each refuses to start the binary |
| `COCKPIT_PROC_DIR` | the proc root the pane-tree walk reads (default `/proc`), a test seam. A root without `self/task` or without `children` files sends the lookup to `ps` |
| `COCKPIT_READONLY` | any non-empty value: never write to a tmux server, the pid included. The panel wrapper then pastes and sends nothing and logs what it would have done |
| `COCKPIT_BRANCH_PANE` | set by `scripts/tmux-branch` for `branch`: the pane the popup came from, beside which goto opens its new window. Anything but `%<digits>` is none |
| `COCKPIT_BRANCH_CLIENT` | set by `scripts/tmux-branch` for `branch`: the client that pressed `prefix b`, the one goto's `switch-client -c` moves. Empty, or holding a control character, is none: a bare `switch-client` |
| `COCKPIT_TMUX_REVIEW` | set by `scripts/agent-state` for its hook verbs: the `tmux-review` beside the script's real file, which the review-gate plugin runs at a `Stop` for the ◆. Unset or empty, the plugin keeps the mark, and its reason reads `tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set` |
| `COCKPIT_GLYPHS` | `ascii` swaps the glyphs *and* the borders for the ambiguous-width fallback tier. The panel then prints nothing but ASCII, its key names included (`enter`, `tab`, `bksp`, `left`, `up/dn`). `nerd` draws the default, but for the subagent badge's nf-oct-workflow (U+F52E) in place of `✦`. The wrappers, `prefix i`'s `scripts/cockpit-info` among them, set it from `@cockpit_glyphs`: `scripts/lib/tui.sh`'s `tui_glyphs` reads the option, and `tui_glyphs_export` sets it |
| `COCKPIT_CLAUDE` | the panel's `claude` binary. Unset is `claude` on `PATH` |
| `COCKPIT_PANEL_TIMEOUT` | seconds before the panel kills its `claude -p` call. Default 120 |
| `COCKPIT_PANEL_MODEL` | forces the panel's model, over the rules and the model picked on screen |
| `COCKPIT_PANEL_MODE` | `auto`, `pc` or `tablet`, from `@cockpit_panel_mode`. Unset or empty is `auto`. Any other value: the panel exits 2 before it draws. The board's popup passes it too, so a panel opened from the board gets the same mode |
| `COCKPIT_PANEL_EFFORT` | the `--effort` of every panel call, from `@cockpit_panel_effort`, and a local Explain's profile and caps. `low` has none, `medium` 0.15 USD and 90 s, `high` and up 0.50 USD and 300 s. `request::Effort::from_env` is its one reader. One of `low`, `medium`, `high`, `xhigh`, `max`. Unset, empty or any other value is `medium`, so the text itself never reaches claude's argv. The call goes without `CLAUDE_CODE_EFFORT_LEVEL`, which claude ranks over `--effort` |
| `COCKPIT_PANEL_NOTE` | set by `scripts/cockpit-board` for `scripts/cockpit-panel`: the file the panel wrapper writes its last line to instead of a `display-message`, a failure starting with `✕`. Unset (`prefix f`), the message goes to the status line |
| `COCKPIT_PANEL_DROPPED` | set by `scripts/cockpit-panel` for the binary: the pane ids, space-separated, whose hidden panels it just dropped because the pane is gone. The binary counts them in an info note, since a gone pane has no label. Anything but `%N` words is ignored. A pane whose `label` gives no answer within its bound keeps its hide, and the wrapper writes that to its log, as does one whose `label` exits 3, the agent list unread |
| `COCKPIT_PANEL_KEY` | set by `scripts/cockpit-panel` for the binary: the prefix key bound with the note `cockpit: panel`, read as the hidden-panel message reads it. The `?` list's `^Z` row names it: `hide; prefix <key> on this pane brings it back`. Unset, or a value that is not 1 to 16 bytes of printable ASCII without a space, gives `hide; the panel key on this pane brings it back`. The wrapper drops one from its own environment |
| `COCKPIT_PANEL_CALL` | set to `1` in the panel's `claude -p` child, never read by the binary: a hook can skip the call by it |

Each wrapper execs the binary by its path, never as `env`'s command: env reads a
path that holds `=` as a setting. A launch whose verb can start a Claude
Code process starts it with none of one Claude session's variables: the board, the
panel, prefix i's info popup and tm's accounts picker
([tm and layout saves](layouts.md#tm-and-layout-saves) in layouts.md says which and why). tm's
sessions and saves pickers and its
accounts start and add start none and leave them as they find them.

Use `COCKPIT_READONLY=1` for screenshots and benchmarks.

## cockpit-tui verbs

`cockpit-tui -h` or `--help` prints the usage:

```
cockpit-tui board [--select %N] [--note <file>] | pick | files <dir> [--select <name>] [--hidden] [--ignored] [--filter <text>] | branch [-C <dir>] | info [--text|--json] %N | workdir [--source] %N | workdir --set <dir> %N | pane <name> | label %N | accounts [pick | start <name> %N | switch %N | auto %N [limit] | auto-all <name> | add %N | added <dir> [<dev>:<ino>] | dirs | token <name> | kept <file>] | sessions [--needs] [--current $N] | layouts [--resurrect continuum|resurrect] | panel %N [--resume <state> --last ok|failed:<why>|hidden | --ask <file> <a> <b>] | view [--line N] [--] <file> | basket add %N <file> | ask-rules check|accept | msg send --launcher <path> --session <id> <to> <summary-file> <body-file> | msg read --session <id> <msg_id> | msg who | layout save | layout list | layout plan <save>|latest | layout restore <save>|latest | resume running <id> | resume live | resume command <id> <folder> <pane> | subs reconcile | poke | poll [--once] | state recount %N | state sweep [SEQ] | trace [%N|<session-id>] [--json|--otlp] | concede <line> | --rows | --json | --version | -h
```

`info %N` is the info screen, `info --text %N` its rows as text, and `info --json %N` the work dir
as JSON ([The info screen](board.md#the-info-screen)). `workdir %N` prints the board's dir for one
pane, and `label %N` how a message names it. `trace` prints one session's hook trace: by session id,
by pane through its `@cockpit_session`, or with no argument for the pane it runs in, as text, with
`--json` as the lines themselves, or with `--otlp` ([Hook trace](configuration.md#hook-trace)).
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
| `accounts add %N` | none | 0 once tmux opens a window after `%N`'s, named `add account <N>`, in `HOME`, that runs `<claude> auth login` under the new `~/.claude-<N>` and then `<@cockpit_tui_cmd> accounts added '<dir>' '<dev>:<ino>'`, the folder's device and inode as it was made. `N` is the smallest from 2 to 999 that no entry holds, and the folder is made with mode 0700. 1 with the reason on stderr when `HOME` is not absolute, `%N is not there`, `@cockpit_tui_cmd` is unset or empty, no folder from 2 to 999 is free, tmux does not answer the read of `@cockpit_tui_cmd`, the folder cannot be made (`cannot make <dir>: <error>`), the claude path is refused, or tmux opens no window. Once the folder is made, any failure removes it, still empty |
| `accounts added <dir> [<dev>:<ino>]` | a line, to close | The login window's last step. It takes only a folder `accounts add` makes, `$HOME/.claude-<N>` with `N` from 2 to 999, a folder and not a link. Any other path is left as it is, with `<dir> is no folder accounts add makes, so it is left as it is`. It asks `<claude> auth status` with `CLAUDE_CONFIG_DIR` set to the folder and without `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY` and `ANTHROPIC_PROFILE`, and waits up to 30 s. Exit 0 is logged in. Exit 1 with JSON whose `authMethod` is `none` is not logged in, and only that field is read. Any other end is no answer, `no word on whether <dir> is logged in, as <why>, so it is left as it is and no step ran`, with output that is not JSON or another `authMethod` escaped onto one line and cut to 120 characters. Not logged in, it removes the folder only while the mark given still matches the folder's device and inode, else it says `the login is not finished: <dir> is not logged in, and it stays, ...`. Logged in, it prints `account <N> is logged in, its folder <dir>`, installs the hooks (`its hooks are installed`) and copies main's trust. The trust step first says `no claude in tmux runs on account <N> as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen`, then what the copy did. A step that fails says why on stderr after `cockpit-tui: accounts: `. Then it prints `Enter closes this window` and reads a line. 1 when a step failed |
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
queue](board.md#the-board-as-the-review-queue) says when each shows). `--json` waits for git, so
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

(`--last hidden` is the other resume: [Hiding the panel](panel.md#hiding-the-panel).)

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
`label` in [The info screen](board.md#the-info-screen), `state` and `state sweep` in
[tui.md](tui.md), `sessions` and `layout restore` in [layouts.md](layouts.md), and `hook` in
[states-and-hooks.md](states-and-hooks.md).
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
