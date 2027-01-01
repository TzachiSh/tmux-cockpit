# cockpit-tui command line

cockpit-tui's verbs, what it prints for scripts, its action file, its exit codes and its files,
and the agent-event line an agent's adapter sends to the core.

## cockpit-tui verbs

An install puts no `cockpit-tui` on PATH. To run a verb by hand, use a pane opened after cockpit
loaded, where `TMUX_COCKPIT_DIR` is the plugin's folder:
`"$TMUX_COCKPIT_DIR"/bin/cockpit-tui accounts`. The docs write `cockpit-tui <verb>` for short.

`cockpit-tui -h` or `--help` prints the usage:

```
cockpit-tui board [--select %N] [--said <file> | --failed <file>] | pick | choose <title> <kind> <fact> <question> <lost> <word for esc> <key> <answer> <note>... | border <name> [<place>] | files <dir> [--select <name>] [--hidden] [--ignored] [--filter <text>] | branch [-C <dir>] | info [--text|--json] %N | popup-size <screen> <target> <columns> <rows> [<sessions>] | workdir [--source] %N | workdir --set <dir> %N | review-name %N [<root>] | bar-branch %N | kill-menu pane %N|session $N <client> [<seen>] | kill-menu close %N <client> | pane <name> | name %N <name> | label %N | accounts [pick | start <name> %N | switch %N [--seen <account>:<claude>] [--yes[=conversation|=dropped|=text|=background]...] | auto %N [limit] | auto-all <name> | add %N | login <dir> [<dev>:<ino>] | dirs | token <name> | kept <file> | claude] | sessions [--needs] [--current $N] | layouts [--resurrect continuum|resurrect] | used %N | panel %N [--resume <state> --last ok|failed:<why>|hidden|refused:<why> | --ask <file> <a> <b>] | panel-claude %N [<seen>] | panel-typed %N | message-arrived %N <ms> | view [--line N] [--] <file> | basket add %N <file> | ask-rules check|accept | msg send --launcher <path> --session <id> <to> <summary-file> <body-file> | msg read --session <id> <msg_id> | msg list --launcher <path> --session <id> | msg who | msg to <name> | layout save | layout list | layout plan <save>|latest | layout restore <save>|latest | settings [check | export <file> | import <file>] | resume running <id> | resume command <id> <folder> <pane> [--yes=sandbox] | resume restart %N [--seen <pid>/<session-id>/<claude pid>:<start>] [--yes[=text|=background|=dropped]...] | panes <name>[,<name>...] | subs reconcile | poke | poll [--once] | state recount %N | state sweep [SEQ] | trace [%N|<session-id>] [--json|--otlp] | concede <line> | --rows | --json | --version | -h
```

`info %N` is the info screen, `info --text %N` its facts as text for a script, in words that stay (`base` for `changes`, `session` for `chat id`), and `info --json %N` the work dir
as JSON ([The info screen](../board.md#the-info-screen)). `workdir %N` prints the folder of any
pane, and exits 4 for a pane that is gone and 3 when tmux fails the read, and `label %N` how a
message names it. `label --row %N` is the name that an agent's row has on the board, for the board's own notes. `bar-branch %N` writes the pane's branch label into `@cockpit_branch`, which
the status bar reads ([Status bar](../status-bar.md)): the hooks run it, exit 0 whatever came of
it, and 2 with its usage for a missing or malformed id. `kill-menu` asks in a popup on `<client>`
whether to kill a pane or a session, naming the agents in it, and kills it at the yes when what it said is
still true. A client too low for the popup is asked on its status line, whose `y` calls `kill-menu` again
with what was said as `<seen>` ([The menu](../pickers-and-menus.md#prefix--a-the-menu)).
`kill-menu close` is a click on a border's `[x]`: it kills a floating pane with an idle shell, or
whose program has ended, at once, and asks about any other.
It exits 0 whatever came of it, and 2 for a bad argument. `trace` prints one session's hook trace: by session id,
by pane through its `@cockpit_session`, or with no argument for the pane it runs in, as text, with
`--json` as the lines themselves, or with `--otlp` ([Hook trace](options.md#hook-trace)).
There is no `fleet` or `ask` verb: an unknown word, or none, exits 2 with
`cockpit-tui: unknown screen <word>` and the usage, and the board reaches those through the action
file and the shell scripts. An argument that is not UTF-8 is refused before any verb runs, with exit
2 and no usage, in one line that names its place (1 for the first after `cockpit-tui`) and shows its
bad bytes escaped: `cockpit-tui: argument 1 is not UTF-8: "\xFF"`.

The usage line leaves out `hook`, `git-flags`, `diffstat` and `nested-repos`, which only
the plugin's scripts call.

| verb | arguments | exit |
|------|-----------|------|
| `board` | `--select %N`, and `--said <file>` for an outcome or `--failed <file>` for a failure, one of the two (#2613), each at most once | 2 with the error and the usage line for any other argument |
| `view` | `[--line N] [--] <file>` | 0, with `edit <line>` on stdout after `e` and nothing after a close. 2 for a bad argument or no terminal. A file it cannot show is a note on screen, not an exit |
| `hook --abi` | none | 0, after it prints the hook ABI number. 1, with nothing on stderr, when stdout takes no write |
| `accounts` | none | 0, with a `cockpit-tui: accounts: skipped <path>: <why>` line on stderr for each `.claude` or `.claude-…` entry that is no account, in the entries' path order. The reasons are `bad name, a name is letters, digits, - and _`, `clashes with main, the name of ~/.claude`, `not a folder`, `cannot be resolved, <error>`, `same folder as <name>` and, for a folder Add account did not make that shows no use and that `@cockpit_pool` does not name (#2714), `never used, no login in its .claude.json and no projects folder: log in once with CLAUDE_CONFIG_DIR='<folder>' claude, or name <name> in @cockpit_pool`, the folder quoted for a shell, with `, <path>: <error>` before the colon for a `.claude.json` it cannot read and `, and @cockpit_pool cannot be read, <error>` for a pool tmux does not give. stdout holds the accounts alone, each name and folder padded to the longest. The picker and the board show no skipped entry. 1 with `cockpit-tui: accounts: <why>` on stderr: `no account: no ~/.claude folder, and no ~/.claude-<name> folder`, a HOME that is not absolute or cannot be read (`HOME <dir> cannot be read, <error>`), or no state folder. With no account, the skipped lines come before the reason. 2 for a bad argument |
| `accounts dirs` | none | 0, with `<name>\t<folder>` a line per account in `accounts`' order, the folder resolved and printed as its bytes, and nothing with no account. 1 with nothing on stdout when HOME cannot be read or a folder holds a newline, and 1 with `cannot print: <why>` when stdout takes no write. It asks claude nothing, reads no state folder and reads no `@cockpit_pool`, so a folder only the pool lets in is not in it (#2714) |
| `accounts token <name>` | the token on stdin | 0, with `cockpit-tui: accounts: <name>'s token is in <path>` on stdout. On a terminal it prompts `Paste <name>'s setup-token, then press Enter: ` on stderr. 1 for a refusal, its reason on stderr after `cockpit-tui: accounts: `. Before stdin is read it refuses no config folder, a HOME it cannot read, `"<name>" is not an account` (with ` (a folder only @cockpit_pool names is left out, as the pool cannot be read: <error>)` after it when a folder needed the pool and tmux did not give it, #2714) and an account folder that is not UTF-8. Every refusal after that reads `nothing was written: <why>`, where an input's `<why>` is `the input is empty`, `the input is an API key, not a setup-token` for one that starts `sk-ant-api`, `the input is a claude.ai browser session key, not a setup-token` for one that starts `sk-ant-sid`, `the input is not one setup-token` for any other, `the input is longer than a setup-token can be`, or `the input ended before Enter` for a terminal that closed after part of a line and before Enter, and no refusal holds a byte of the input. A setup-token starts `sk-ant-oat01-` or `sk-ant-oat02-`. 2 for a bad argument |
| `accounts pick` | none | 0 after it writes `start <name>` (`1` to `9`, Enter, or a click on the selected row) or `add` (`a`) to `COCKPIT_ACTION`'s file, else to stdout. 1 on cancel. 2 for no account, a HOME it cannot read, no state folder, a refused `accounts/` folder or no terminal, said once on stderr. 3 when the action cannot be written |
| `accounts start <name> %N` | none | 0 once tmux opens the account's window. When it copied no trust, the reason is on stderr, such as `cockpit-tui: accounts: claude runs on account <name> in <panes>, so no trust was copied` with the pane ids a space apart, and the window opens all the same. A copy that went through or found nothing to copy prints nothing. 1 with `cockpit-tui: accounts: <why>` on stderr when the accounts cannot be read, `"<name>" is not an account` (with the pool's note as `accounts token` gives it, #2714), `%N is not there`, a window field from tmux that is no window id (`tmux named no window for %N: "<field>"`), `COCKPIT_CLAUDE` holds `=` or starts with `-`, the folder the window would open in is gone or can't be entered (`no window opened for <name>: <dir> is gone`, or `... can't be entered`), the account's `settings.json` or the managed settings in `/etc/claude-code/` set `apiKeyHelper`, whose key would outrank the account's sign-in (`no window opened for <name>: <file> sets apiKeyHelper, whose key outranks the account's sign-in`, or `... cannot tell whether <file> sets apiKeyHelper: <why>` for one that cannot be read or is no JSON, #2606), the state folder's `tmux-cockpit/anthropic-none`, the empty folder the window's claude reads Anthropic profiles from, cannot be made, is not a private folder or holds anything (`no window opened for <name>: <why>`, #2612), the pane's folder cannot be known (`no window opened for <name>: tmux did not answer the read of the agent list, @cockpit_agents_glob` for a pane with no `@panestate` that the agent test takes for no agent's while tmux does not answer the agent list, or `... tmux did not answer the read of the pane` when tmux does not answer the board's read of `%N` or gives a row short of its fields, #2467), or tmux opens no window, or with `tmux did not answer new-window in 2 s; it may still do it` when tmux does not answer the window in 2 s, as the window may still open (#2695). It checks that folder before it copies any trust. 2 for arguments that match none of the `accounts` forms |
| `accounts switch %N [--seen <account>:<claude>] [--yes[=conversation|=dropped|=text|=background]...]` | none | With `--seen`, the account the board's `m` showed for the pane and the claude it ran, as `<pid>/<session-id>/<claude pid>:<start>`, the pane's process, its session and the claude's process with its start time, a pane that runs another claude by then is left alone with `%N runs another claude than when it was read: nothing changed`, or one whose claude changed its session with `%N is in another session than when it was read, as after /clear or /resume, so its account was not switched: nothing changed, try again` (#2986), and one on another account is left alone with `%N is on <now>, not <account> as when you pressed it: nothing changed` (exit 1), checked in the switch's last look before any write: a switch tmux answered late may have moved it already (#2695). The board's `m` passes it, through `cockpit-board`. `--yes=background` is the person's yes to a restart that may cut off a background command (#2671), `--yes=text` to one that may lose unsent or queued text (#2673), `--yes=conversation` to one that starts a new session without the pane's conversation, `--yes=dropped` to a resume that leaves out something that changes the session (#2902), and `--yes` to all four. They may come together, each once (#2671). Each covers only what it names, and the board's `m` passes the one its question asked. Another `--yes=` value is a usage error (exit 2). 0 after it billed the pane, dropped its bill or restarted it. Its last stderr line says which: `cockpit-tui: accounts: %N is billed to <b> through the account mod`, `... %N is billed to its login account <b> again` or `... %N restarts under <b>, not through the account mod: <why>`, with `; it resumed session <id>` when it did, each followed by `; passed over <a>, not logged in: start a claude under it from the accounts picker and run /login` when a restart's login check passed over accounts that claude says are not logged in (#2696). A line before it says why a restart copied no trust. 1 for a refusal, with the reason on stderr, then a last line that says what to do (#3379), and nothing restarted, such as `%N is not there`, `tmux named no window for %N: "<field>"` for a window field from tmux that is no window id, `%N is gone or runs no claude`, `%N: another program is in front of its claude: close it or bring the claude back with fg, or send it a prompt if it is a claude`, `%N: <command> runs its claude, and cockpit cannot start it again that way: close the claude and start it again by hand`, `%N is running a turn: switch it once it is done`, `%N waits for an answer in its turn: switch it once it is done`, `%N has no state from its hooks yet, so a turn may be running: switch it once it is done` (auto mode alone, #2671), `%N has background subagents still running: switch it once they are done`, `%N ended its turn, but something it started still runs: switch it once that is done` (auto mode alone), `%N shows a background job's session, not a claude of its own, so there is nothing to switch` (for a claude whose hooks set no state or `error`), for a restart without a yes to the background of a claude in `behind`, or whose hooks set no state, a fresh one included, or `error` (#2671): `%N was not restarted: it has no state from its hooks, as before its first prompt or after Esc, so a background command may still be running, and claude would lose track of it: pass --yes=background to restart it anyway` (or `... it ended its turn in an error, so ...`), for a restart without a yes to text of a claude whose account mod's draft mark does not read `0` for it (#2673): `%N was not restarted: it holds unsent or queued text, and a restart loses any such text: pass --yes=text to restart it anyway` (or `... its claude has no draft mark from the account mod, so nobody can tell whether it holds unsent or queued text, ...`, or a mark of another claude, or one that is neither), for a restart that cannot resume the conversation (#2902): `%N was not restarted: a restart would lose its conversation, as <why>: pass --yes=conversation to restart it anyway`, for a resume that leaves out what changes the session `... a resume starts it without <what>: pass --yes=dropped ...`, all reasons in one line that names a flag for each and for each yes given, as the new flags alone would drop those, `%N was not restarted under <b>: it holds unsent or queued text: pass --yes=text to restart it anyway` (`... pass --yes ...` after `--yes=background`) when the mark turned so by the restart's own tmux call, `... its turn started when tmux was to restart it: switch it once it is done` for a turn that started then (the gate holds a hand restart to `done` or `error`, or after `--yes=background` to the `@panestate` the switch read), or, after `--yes=background`, `%N was not restarted under <b>: its @panestate reads "<value>", which the draft gate cannot test` for a value that is neither unset nor a state the hooks write. With `--yes=text` or `--yes` nothing is tested in the restart's own call, so a turn that starts right then is cut off. Other refusals are `the board names no account for %N, so the switch cannot tell which one it leaves` (with the pool's note, #2714), `@cockpit_pool names "<n>" twice`, `@cockpit_pool names "<n>", no account (see the accounts picker)` (with the pool's note as `accounts token` gives it, #2714), `%N runs on account <a>, which @cockpit_pool leaves out, so it stays there`, `no other account in @cockpit_pool is open: <b> closed <time>` (or `<b> not logged in`, the line then ending with `; to log in, start a claude under it from the accounts picker and run /login`, #2696), `account <b>: <why>, so the switch cannot tell whether it is open`, `tmux gave no @cockpit_pool: <why>` or `%N was not restarted under <b>: <dir> is gone` (or `... can't be entered`), or, for a restart, `%N was not restarted under <b>: its shell also holds <agent>, stopped or in the background, which a restart would end too: bring it to the front with fg and close it, then try again` (#2975), or `%N was not restarted under <b>: its claude runs in a sandbox, or in one cockpit cannot rule out, and the restart would start it outside: close it and start it again by hand` (#3043), which no yes moves, `%N was not restarted under <b>: <file> sets apiKeyHelper, whose key outranks the account's sign-in` (or `... cannot tell whether <file> sets apiKeyHelper: <why>`), when `<b>`'s `settings.json` or the managed settings set it (#2606), or `%N was not restarted under <b>: <why>` when the state folder's `tmux-cockpit/anthropic-none` cannot be made, is not a private folder or holds anything (#2612), or `%N was not restarted under <b>: no word on whether <b> is logged in, as <why>` when `claude auth status` gives no answer within 10 s, or one it cannot read (#2696). Read once more right before it writes, a pane whose claude started working, was restarted or moved to another account since the switch first read it refuses with why, ending `nothing changed`, such as `%N started working (running) after the switch read it, so its account was not switched: nothing changed` (#2696), or `(no state from its hooks)` or `(error)` for a claude it first read as done (#2671). So does a pane whose claude no hook named, or whose named one ended or is not in front, `%N: <why>; its account was not switched: nothing changed`, where why says what to do ([accounts.md](../accounts.md#a-claude-that-m-r-and-a-save-leave), #3009). A pane that reads as on another account then carries the pool's note too, as one on an account only the pool lets in reads as on no account when the pool cannot be read (#2714). On stdout, before each login check, it prints `cockpit: checking the login of <b> (up to 10 s)`. A subagent file it cannot read, or an `@cockpit_subs` that is not a count, refuses before the turn state with `%N was not restarted, as the switch cannot tell whether its background subagents still run: <reason>`, the reason `cannot read <path>: <error>` or `cannot read @cockpit_subs of %N: "<value>" is not a count`. A `@cockpit_bill_said` of `refused <b>` with no reason refuses with `%N's @cockpit_bill_said reads "refused <b>", a refusal that names no reason`. A `loaded <pid>:<start>` mark refuses with `%N's account was not switched: <why>` when no hook named the pane's claude, or the named one ended or is not in front, and why says what to do (#3009). It also exits 1 when tmux does not answer the read of the pane's process, `@cockpit_bill_mod` and `@cockpit_bill_said`, or refuses the bill or the respawn. After the bill or its drop it reads the bill back (#2774): 1 with `%N is not billed to <b>: tmux holds bill "<bill>", file "<file>", said "<said>"; switch again` when tmux holds something else, `...; its bill already names <b>, so a switch now would move on from it: switch on to another account and back to <b>, which writes the whole bill again` when the bill already names `<b>`, and `%N is gone, so whether it is billed to <b> could not be read` for a pane gone by then. A `said` of `on <b>` counts as the bill landed, as the mod may write it in between. A switch back to the login account needs only the bill gone, whatever its file and `said` still hold, as the mod bills nothing on an empty bill. 4 when the restarted pane's claude did not resume its session or did not show in 30 s (#2902), with `restarted under <b>, but <why>`, 4 when tmux does not answer the bill, its drop or the respawn in 2 s, with `tmux did not answer <word> in 2 s; it may still do it`, as tmux may still make that write, and 4 when the bill it wrote cannot be read back, with `%N may be billed to <b> or not: its bill could not be read back: <why>`, as the write may have landed |
| `accounts auto %N [limit]`, `accounts auto-all <name>` | none | 0 with nothing done when `@cockpit_switch` is unset or `key`. With `auto`, 0 after each move or refusal, with nothing on stdout. Each goes to the log, and a move is also shown on the pane's client. A restart runs only while the pane's `@cockpit_draft`, the account mod's draft mark, reads `0` for the claude in `@cockpit_claude_pid` and `@panestate` reads `done`, in the restart's own tmux call, and else is a refusal that says why, logged as each refusal is (#2673). So a pane whose turn ended in an error moves only through the account mod (#2838). A kept reading it cannot read is logged, and the exit is 0. 1 with `@cockpit_switch is "<value>": key or auto` on stderr and in the log for any other value, `off` included. The same exit comes with `tmux gave no @cockpit_switch: <why>` when tmux does not answer the read of the option, and when the accounts cannot be read or there is no state folder. `auto-all` acts only on the closing edge the status line kept for `<name>` in `accounts/<name>.due`: it removes that file first, and with none it moves nothing and exits 0 (#2952). It takes each pane the board names `<name>` for, in tmux's order: a refusal is logged and the next pane goes on, and an error ends the run. An error keeps the edge again, for a later reading to try, and exits 5 the first time for one edge and 1 after that. An error is that the board cannot name the account's panes, as for an unread agent list or a pane listing tmux cut at each of three reads (`tmux cut the pane listing three times`), logged as `accounts auto-all <name>: <reason>`. A name that is no listed account exits 1 |
| `accounts add %N [<name>]` | none | 0 once tmux opens a window after `%N`'s, named `add account <name>`, in `HOME`, that runs `<@cockpit_tui_cmd> accounts login '<dir>' '<dev>:<ino>'` on the new `~/.claude-<name>`, the folder's device and inode as it was made. With no name it is the smallest number from 2 to 999 that no entry holds. The folder is made with mode 0700, and in it an empty `.cockpit-made` with mode 0600. 1 with the reason on stderr for a name it refuses: `main is ~/.claude, type another name`, `only letters, digits, - and _`, `at most 12 letters`, or `~/.claude-<name> exists already`. A folder that holds only `.cockpit-made`, and that no login window has, is taken again. 1 too when `HOME` is not absolute, `%N is not there`, a window field from tmux that is no window id (`tmux named no window for %N: "<field>"`), `@cockpit_tui_cmd` is unset or empty, no number from 2 to 999 is free, tmux does not answer the read of `@cockpit_tui_cmd`, the folder cannot be made (`cannot make <dir>: <error>`), the claude path is refused, or tmux refuses the window (`tmux opened no window to log in: <tmux's words>`). Once the folder is made, any of these removes it, still empty. When tmux does not answer the new-window in 2 s, the window may still open and log in under the folder, so the folder stays and the exit is 1 with `tmux did not answer new-window in 2 s; it may still do it. <dir> is kept for its login. If no Add account window opens, it is empty and safe to remove` (#2695) |
| `accounts login <dir> [<dev>:<ino>]` | a line, to close | The login window's command. It runs `<claude> auth login` through `/bin/sh` with `CLAUDE_CONFIG_DIR` set to the folder and without the variables below, in its own terminal, and waits for it to end. It catches SIGINT, so Ctrl-C ends the login and not this command. Before the login it opens `/dev/null`; when it cannot, it says so on stderr, and a closed window can then cut the steps short at their next line. A SIGHUP, the window closed at any point, during the login or during the steps, points this command's stdin, stdout and stderr at that `/dev/null`, so no later line fails on the closed terminal and the steps run to their end. During the login it also ends the login with SIGKILL. However the login ends, it then runs these steps. A Ctrl-C while it waits for `auth status` stops that wait, kills it with its process group, and removes the folder on the same terms as a login that did not finish: `stopped by Ctrl-C, so no account was added and <dir> is removed`. It takes only a folder `accounts add` makes, `$HOME/.claude-<name>` with its `.cockpit-made`, a folder and not a link. When another `accounts login` runs on that folder, it runs no login and says `another Add account window logs in to <dir>, so this one does nothing`. Any other path is left as it is, with `<dir> is no folder accounts add makes, so it is left as it is`. It asks `<claude> auth status` with `CLAUDE_CONFIG_DIR` set to the folder and without `ANTHROPIC_API_KEY`, `ANTHROPIC_AUTH_TOKEN`, `CLAUDE_CODE_OAUTH_TOKEN`, `CLAUDE_CODE_OAUTH_REFRESH_TOKEN`, `CLAUDE_CODE_USE_BEDROCK`, `CLAUDE_CODE_USE_VERTEX`, `CLAUDE_CODE_USE_FOUNDRY`, `CLAUDE_CODE_USE_MANTLE`, `CLAUDE_CODE_USE_ANTHROPIC_AWS`, `CLAUDE_CODE_USE_ANTHROPIC_GOOGLE_CLOUD`, `ANTHROPIC_PROFILE`, `ANTHROPIC_FEDERATION_RULE_ID` and `ANTHROPIC_ORGANIZATION_ID`, with `ANTHROPIC_CONFIG_DIR` set to `anthropic-none` in the state folder's `tmux-cockpit/`, made 0700 when missing and empty, so no Anthropic profile answers for the folder (#2541), and waits up to 30 s, after it prints `checking the login with claude auth status (up to 30 s; Ctrl-C cancels)`. Exit 0 is logged in. Exit 1 with JSON whose `authMethod` is `none` is not logged in, and only that field is read. A state folder that is missing, or an `anthropic-none` that cannot be made, is not a private folder or holds anything, is no answer too, with that reason, and no `auth status` runs. So is a `settings.json` in the folder, or a managed settings file (`managed-settings.json` or a `*.json` in `managed-settings.d/` under `/etc/claude-code`), that sets `apiKeyHelper`, or that cannot be read or is no JSON, the reason naming the file (#2606). With no `auth status` to run, it prints no `checking the login` line. Any other end is no answer, `no word on whether <dir> is logged in, as <why>, so it is left as it is and no step ran`, with output that is not JSON or another `authMethod` escaped onto one line and cut to 120 characters. Not logged in, it removes the folder only while the mark given still matches the folder's device and inode, else it says `the login is not finished: <dir> is not logged in, and it stays, ...`. Logged in, it prints `account <name> is logged in as <email>, its folder <dir>`, the email being `oauthAccount.emailAddress` in the folder's `.claude.json`, or `account <name> is logged in with no account email (an API key or token login), its folder <dir>` when there is no such file or it names no email. A file that cannot be read, or that is not a JSON object, gives `account <name> is logged in, but its config could not be read: <why>, its folder <dir>` and is a failed step. For each other account, in `accounts dirs`' list, whose global config names the same email and the same `oauthAccount.organizationUuid`, both given, it then prints `account <M> has the same login (<email>, same organization); both folders stay. If you didn't mean to add it twice, remove <dir>.` It removes nothing for that. Another account whose global config cannot be read gives `cannot tell whether account <M> has the same login: <why>`, and a list it cannot read gives `cannot tell whether another account has the same login: <why>`; each is a failed step. Then it installs the hooks (`its hooks are installed`) and copies main's trust. The trust step first says `no claude in tmux runs on account <name> as the board sees it; one started outside tmux, or in a pane whose cockpit hooks have not run on it, is not seen`, then what the copy did. A step that fails says why on stderr after `cockpit-tui: accounts: `. Logged in, it then asks `Keep a setup-token for account <name>, for a switch through the account mod? Type y and Enter to start, or only Enter to skip: ` and reads a line, which shows as it is typed. `y` and `yes` start it, and an empty line, `n` and `no` skip it, in any case of the letters. Any other answer is asked once more (`That wasn't y, so here is the question once more.`), and a second one skips it (`That wasn't y either, so this step is skipped.`). After a wrong answer, a Ctrl-C or a read that fails it drops what is left of a paste and clears the screen and the history as after `setup-token`, with `This window was cleared, in case a token was pasted here.` A skip, or any answer ended by Enter just before a SIGHUP, prints `no setup-token kept; run cockpit-tui accounts token <name> later to keep one`. On `y` it says `claude setup-token opens a sign-in link: open it in a private window, signed in as <email>` (or `as account <name>'s login` with no email) and runs `<claude> setup-token` under the folder as it runs the login. When that exits 0 it takes the paste as `accounts token <name>` does, into the same token file; a paste that is not one setup-token says `<why>, so nothing was written; paste it again`, `<why>` being the input's reason as the `accounts token` row gives it, and is asked once more, and an empty paste, a second refusal or another end keeps nothing. Any other end of `setup-token` says `claude setup-token ended with exit <code>` (or `signal <n>`) `, so no setup-token was asked for`. Once `setup-token` ran, it clears the screen and then its pane's tmux history in one tmux call (`send-keys -R` then `clear-history`, on `$TMUX_PANE` taken as a pane id only), and after a kept token it deletes each tmux paste buffer whose text is exactly the token, saying `removed <n> tmux buffers that held the token`. It then prints `account <name>'s setup-token is kept in <file>` or the line for nothing kept. A clear that cannot run says `the setup-token's screen could not be cleared: <why>; close this window to drop it`, one tmux does not answer in 2 s `tmux did not answer send-keys in 2 s; it may still do it; close this window to drop it`, and a `TMUX_PANE` that is no pane id says `<value> is no pane id, so the setup-token's screen was not cleared; close this window to drop it`, each ASCII control character of the value a space. A buffer that cannot be read or deleted says `the tmux buffers could not be checked for the token: <why>`, and a delete tmux does not answer in 2 s says `a tmux buffer that holds the token: tmux did not answer delete-buffer in 2 s; it may still do it`, and the other buffers are still checked: only a buffer that cannot be read or deleted leaves the rest unchecked. A buffer listing tmux cuts, its format time limit emptying a row, is read again, up to three times, and after a third cut the buffers named in the last listing are still checked and it says `the tmux buffers could not be checked for the token: tmux cut the buffer listing three times` (#2785). Ctrl-C at the offer, or during the steps before it, says `the setup-token offer was stopped by Ctrl-C` and runs no `setup-token`, and an offer whose read fails says `the setup-token offer could not be read: <why>` before the line for nothing kept. No line holds a byte of the paste, and none of this is a failed step. After a SIGHUP no setup-token runs, and a paste read as the window closed writes nothing. Then it prints `Enter closes this window` and reads a line, with SIGINT at its default, so Ctrl-C closes the window too. After a SIGHUP its stdin is that `/dev/null`, so the read gets end of file at once and the command ends. 1 when a step failed |
| `accounts claude` | `[%N]` | One line, and it reads no account: agent-state's `account-mod %N loaded` and `draft 0\|1` run it for the account mod (#2646, #2673). 0 with the claude process `CLAUDE_PID` names, `<pid>:<start>`, its start time field 22 of `/proc/<pid>/stat` (`COCKPIT_PROC_DIR` moves `/proc`), on stdout. 1 on stderr with `CLAUDE_PID is not set, or names no claude that /proc shows above this process`, for none, an empty one, or one of a sandbox that no parent has (#3037), or `CLAUDE_PID "<pid>" names no process whose start time can be read`. With `%N`, as `loaded` runs it, 5 on stderr with why when that claude is not the one in front in the pane, as `another program is in front in its pane`, and 1 with `cockpit cannot tell what is in front in its pane: <why>`, or `tmux did not name the pane's process: <why>`, when tmux or the pane's process cannot be read (#2969) |
| `accounts kept <file> [<name>]` | none | One line on stdout, and it reads no account without a name. 0 with the file's sig, `file\|<mode>\|<owner>\|<size>\|<inode>\|<mtime>.<ns>`, links not followed, then with a name a space and 16 hex digits that change with the login in its folder, or `-` for no login or one that cannot be read (#3088). 1 with the refusal, checked in this order: `it is a symbolic link`, `not a regular file`, `the file is empty`, `file mode <m>, not 600`, `the file is not owned by this user`, `its folder is a symbolic link or not a folder`, `folder mode <m>, not 700`, `the folder is not owned by this user`. A path that is not absolute, holds a control character, or whose file or folder cannot be read gives `the file is missing or not reachable`. 1 with `cockpit-tui: accounts: kept: cannot print: <why>` on stderr when stdout takes no write |
| `accounts closed <name> <seconds>\|unknown <org>\|-` | none | Closes the account, while its folder keeps the login it has now, for that many seconds, or for an hour with `unknown`, 0 or more than 8 days, in `accounts/<name>.closed` under the state folder ([states.md](states.md), #3089). 0 with nothing on stdout, 1 with why on stderr for a name that is no account, a folder whose login names no organization or another one than `<org>` (as `accounts whose` compares them), or a file it cannot write. agent-state's `account-mod %N closed` runs it |
| `accounts whose <name> <org>\|-` | none | Whether an answer on `<name>`'s token that named organization `<org>`, or none, was its own account's (#3088): the organization of the login in its folder, compared without regard to case when both are UUIDs. 0 with nothing on stdout for the same one or for two that cannot be compared, 6 with why on stdout for another one, 1 with why on stderr for a name that is no account or a login that cannot be read. One line in the log says which. agent-state's `account-mod %N token` runs it |
| `resume restart %N [--seen <pid>/<session-id>/<claude pid>:<start>] [--yes[=text|=background|=dropped]...]` | none | Restarts the pane's claude in the same pane and resumes its session there with `--resume`, in the session's start folder (`@cockpit_resume_dir`), under the account its hooks recorded, with the flags a layout save keeps (#2671). 0 once the pane's new claude shows, its SessionStart having written `@cockpit_claude_pid`, with `cockpit: %N restarted and resumed session <id>` on stderr, the id's first 8 characters, then `, without <what>` for what the resume leaves out. A pane the account mod bills is billed to the same account again once the new claude has loaded the mod, for which it waits up to 10 s, and the line says `restarted, billed to <b> again and resumed` ([accounts.md](../accounts.md#r-on-a-billed-pane), #2868). A plain `--yes` says yes to all; `--yes=text`, `--yes=background` and `--yes=dropped` each say yes to one thing and may come together, each once. `--seen` comes first, with the claude that ran in the board's row when R was pressed, its pane's process id, its session id, and the claude's own process id and start time, empty where no hook named one (#2671, #2986): the last read before the write then leaves a pane that runs another claude, `%N runs another claude than when it was read: nothing changed`, or one whose claude changed its session, `%N is in another session than when it was read, as after /clear or /resume, so it was not restarted: nothing changed, try again`. 1 for a refusal, with the reason on stderr, then a last line that says what to do (#3379), and nothing restarted: a pane that is gone or runs no claude (as one whose claude ended), a job's session, no session id, subagents that cannot be read, a claude that no hook named, or whose named one ended or is not in front, with what to do ([accounts.md](../accounts.md#a-claude-that-m-r-and-a-save-leave), #3009), a claude in a sandbox (`%N was not restarted: its claude runs in a sandbox, or in one cockpit cannot rule out, and the restart would start it outside: close it and start it again by hand`, #3037), another agent stopped or in the background of the pane's shell, which the restart would end too (`%N was not restarted: its shell also holds <agent>, stopped or in the background, which a restart would end too: bring it to the front with fg and close it, then try again`, #2975), which no yes moves, a turn that runs (`%N is running a turn: restart it once it is done`, and the other words `accounts switch` gives, with restart for switch), a pane whose row a layout save cannot read, a bill of the account mod that it could not make again (`%N was not restarted: the account mod bills it to <b>, and a restart could not bill it so again: <why>`, #2868), its session in another pane too, the account (`account unknown`, `account gone: <dir>`, an `apiKeyHelper`), a start folder that is not recorded or is gone, no transcript `claude --resume` would find under the account (`no transcript of <id> for <folder>`, or `more than one project folder holds a transcript of <id>, and cockpit cannot tell which one claude --resume takes`), flags that cannot be passed again, then, after all that no yes moves, what the restart may lose that the yes does not cover, all in one refusal: unsent or queued text as the account mod's draft mark tells it and a background command of a claude with no state from its hooks or with `error`, in the words `accounts switch` gives (#2673), and what the resume would go without that changes its session, a flag a layout save leaves out, `bypassPermissions`, or a variable the claude got that its pane's shell or wrapper was not started with and that decides its login, its provider or where its prompts go (the variables `accounts start` runs claude without, and `ANTHROPIC_BASE_URL`), named by its name and never its value (`a resume starts it without <what>`). The refusal ends `pass <flags> to restart it anyway`, the flags naming each word the yes gave and each it needs, as `--yes=dropped --yes=text`, never a plain `--yes`, which would say yes to what the refusal did not name. Last, read once more right before the write, a pane that changed since, as `accounts switch` reads it, its account and its claude too. Any other variable it goes without, as `PATH`, asks no yes and is named in the `, without` line. Its respawn's tmux call also sets `@cockpit_restarted` to the new process's `#{pane_pid}`, which the new claude's start note reads ([states.md](states.md), #2671). 3 when the resume failed, the old claude being ended by then: claude exited (`%N did not resume <id>: claude exited with status <n>. ...`, or `was killed by signal <n>`), and the pane stays open with claude's words, under `remain-on-exit failed`, which the restart sets in its own tmux call and unsets once the new claude shows, or claude exited 0, which closes the pane (`%N closed before its new claude showed, so session <id> did not resume in it: ...`). The restart's line prints one empty line before claude starts, so the `Pane is dead` line tmux draws pushes only that line off a dead pane's screen, and a good restart shows it above claude. The same call unsets the old claude's account mod marks, as the bill and the draft mark, so none names the old claude. Without a yes to unsent or queued text the call runs behind the draft gate `accounts switch` uses, and a mark that changed since says why it left the pane, with `restart it once it is done` for a turn that started, or the flags to pass, named as above. 4 when tmux did not answer the restart in 2 s, no new claude showed in 30 s, or the new claude showed and tmux did not unset `remain-on-exit` or did not answer the unset in 2 s, so whether it did is not known, with a line that says what the pane shows in each case. 4 too when it resumed and is not billed as before, or that is not known, with why (#2868) |
| `name %N <name>` | none | 0 once the pane's own `@cockpit_role` is `<name>`, or is unset for an empty one, with nothing on stdout. 1 with the line for the client on stdout: `not renamed. Use up to 32 letters, digits, - _ or /, and start with a letter or digit`, `not renamed, <its spelling there> is another pane's name. Choose another`, compared without regard to case, spaces, `-` and `_`, among the panes of one project ([states.md](states.md#names-and-projects)), or `not renamed to <name>: <why>. Try again`, or for an empty one `the name stays: <why>. Try again`. 2 with `cockpit-tui: name needs one pane id like %3, then the name, or --own, a name and a description` for anything else |
| `name --own <Name> <description>` | `TMUX_PANE`, `CLAUDE_PID` | The command `scripts/cockpit-msg name <Name> "<description>"`, with which a Claude names its own pane and says what it does now (#3064). 0 with the name the pane got on stdout: `<Name>`, or with a number when another pane of its project holds it, as `Builder2` for `Builder`, `Builder2` for `Builder1`. The letters are cut, never the number, to hold 16. A second line holds the description as it is stored, by the rule in [states.md](states.md#a-pane-an-agent-named). On a pane the user named, that name with a description sets the description alone. 1 with `cockpit-tui: name: <why>` on stderr and nothing set: not 1 to 16 letters and digits from a capital letter, no pane, a pane of cockpit's own, a claude the hooks did not name for the pane, a `claude -p`, one that another agent started, a name the user set, a description with no word in it or over 45 columns, a lock held 2 s, or a tmux that did not answer. 2 with `cockpit-tui: name --own needs a name and a description: <Name> "<what you do now>"` when one is left out (#3112). See [states.md](states.md#a-pane-an-agent-named) |
| `pane <name>` | `TMUX_PANE` | 0 with the id of the one pane that `<name>`, or `<project>/<name>`, means to the pane it runs in, alone on a line, by the rule a message goes by ([states.md](states.md#names-and-projects), #3110). With no `TMUX_PANE` no project is its own. Each pane's own value is read with `show-options -p`, so a window or global `@cockpit_role` matches no pane. A newline in a value never makes a line of its own match. 1 with nothing on stdout and `cockpit-tui: no pane is named <name>` on stderr, or `cockpit-tui: ` and why tmux gave no list or no names, as `tmux cut the pane listing three times` or `tmux cut the read of the panes' names three times`. A pane whose window is in more than one session is one pane (#3046). 3 when it fits several, with `cockpit-tui: <n> panes are named <name>: <ids>` on stderr and nothing on stdout. 2 with `cockpit-tui: pane needs one name, with no newline or \x1f in it` for no name, an empty one, two, or one holding a newline or `\x1f` |
| `settings` | none | 0 with every tmux option that is a setting of cockpit, by group (#3119): its name, its value now, its option, what it does, the allowed values, when a change counts, and whether a settings screen may change it. A `*` and the default mark a value that differs. A value from the settings file is `from the screen`, with the one of tmux.conf when that is another, and any other is `from tmux.conf`, one typed at tmux's prompt too. A value that looks like a secret prints as `[hidden]`: a key or token of a known shape, a value named as a password or token, and the name and password in an address. A secret with none of these marks prints as it is. Below them, only shown: the environment variables that change cockpit, as tmux passes them on to a job of the session, with a secret hidden in the same way; the state folder and the settings folder of cockpit, each with the variable that decides it (#3184); the config files in the folders that this environment names, by their existence alone, as one can hold a token; and the fixed limits a user can feel, such as what a panel call may cost. It reads the options and the environment from tmux, and writes nothing. 1 with `cockpit-tui: tmux gave no settings: <why>`, `cockpit-tui: tmux gave no environment: <why>` or a line on a cut read when tmux did not give them. 2 for an argument |
| `settings screen` | `COCKPIT_PANEL_MODE`, `COCKPIT_GLYPHS` | The same rows in a tree of groups to search, in the popup of the menu's `Settings…` (#3130). What is wrong and what is changed are groups of their own on top, open from the start. The others are closed at first, and one of them is open at a time. A row shows the value, with a `*` on a changed one and a `!` on one that `settings check` names. A closed group says how many of its settings are changed, or how many are to fix. Five rows below the list, or a part beside it in a popup of 152 columns, say what the chosen one does, its value and where that comes from, what it allows and its default. `→` opens the whole text, with the option's name and when a change counts. The buttons change the chosen setting or reset it (#3133). A second click on its row opens the change, or the whole text when it is only shown, and sets no value. A new value is typed or picked in the place of that text, with the list still in sight. `More` has the ones for all settings: `Reset all`, after a list and a question with `No, go back` lit, and `Export` and `Import`, which do what `settings export` and `settings import` do (#3166) with a box for the file, a whole path or one from `~/`. The import asks with `No, go back` lit. For a command in the file it asks first, and `Import nothing` there ends the import. Each saves as `settings set` and `settings reset` do, and changes nothing when the setting was changed since the screen showed it, which the commands do not look for. A command is shown whole before it is saved. `Check all` reads every value again, says how many are wrong and opens the group of them. A button there puts one right: the default, or the value of a misspelt name given to the setting it means (#3137). The group Claude Code has the hooks, the status line and the mod of the main config folder and of each account's, as `install.sh --check --entries` judges them (#3168). A button there shows what `install.sh --hooks --only=` would change, with a secret in the lines around it hidden, and asks with `No, go back` lit. The yes makes the change when the file is still the one shown. 0 when it is closed, 1 with the reason on stderr when tmux did not give the values or for a panel mode that is no mode, and with no terminal |
| `settings check` | none | 0 with one line for each wrong value, two keys on one letter, misspelt `@cockpit_` option (#3119) and `@cockpit_glyphs`, which `@cockpit_icons` replaced (#3146), and for tmux's own `mouse` when it is off, `status` when it is off and `@cockpit_statusbar` is not, and `automatic-rename` when it is off and cockpit names the windows (#3167): `warn` or `fail`, the option, what is wrong and what to do, split by tabs. No line when all is right. `fail` is for a value that stops every hook. Each value is judged by the rule of the code that reads it, and a key by tmux. `install.sh --check` prints the lines as its `settings` rows. 1 with the reason on stderr when tmux did not give the options |
| `settings load` | the hint, if any | The load runs it before it reads an option, when the settings file or a mark of an earlier load is there (#3129). It sets each value of the file, and gives an option that left the file its value from before. `@cockpit_saved` holds, for each, the value it set and the one before. 0 with one line that names what was left out, or why nothing in the file counts, else with no line. 1 with the reason on stderr when tmux did not give or take the options. [Saved settings](options.md#saved-settings) |
| `settings set [--shown] <option> <value>` | one line, to show as it is | Saves the value in the settings file and gives it to tmux (#3129). When the option needs a load of the plugin, it runs one. 0 with the setting, its value and when it counts, and a word more when the disk did not confirm the write. 1 with `nothing changed: <why>` on stderr for a value the check refuses, a key that another setting has, a download setting, a name that is no setting, a file that does not count, a folder that others can write, or another cockpit command that held it for 2 seconds; or with `saved, and it counts from the next reload on: <why>` when tmux did not take it. 3 for a command, as `@cockpit_editor`, without `--shown`, the caller's word that the user saw the whole of it. 2 for other arguments |
| `settings reset [<option>...]` | with no option a list, else one line | With no option it changes nothing and prints a line for each saved value, by tabs: the option, the saved value, the value it goes back to, and `tmux.conf` or `default`. With options it takes those out of the file, all or none, and none when a key that comes back is another setting's by now. Then it runs a load of the plugin. So a reset of all is a reset of the options that the list named. 0, 1 and 2 as for `set` |
| `settings export <file>` | a line for each setting | Writes each setting whose value is not its default, wherever the value comes from, and each saved one to a new file of mode 600 (#3166). 0 with a line for each, its value and where that comes from, a line `left out: <option> <why>` for each that is not in the file, and the count of both. Left out are the download settings, a value that looks like a secret and one the load would refuse. 1 with `nothing written: <why>` on stderr when the file is there already, a link too, when it cannot be made, or when there is nothing to export. 2 for other arguments. [Export and import](options.md#export-and-import) |
| `settings import <file>` | the list, and the questions | Lists each value of the file that is not the one now, with the old and the new one, and what it leaves out and why, then asks (#3166). A command, as `@cockpit_editor`, is shown whole and has a question of its own. Only `y` or `yes` is a yes. Then it saves them all in one write, as `settings set` does, and checks each value, and that the old one is still there, once more. 0 with a line for each change. 1 with `nothing changed: <why>` on stderr after a no, with no terminal to ask on, for a file it cannot read, with nothing to import, and for each reason of `set`. 2 for other arguments |
| `choose <title> <kind> <fact> <question> <lost> <word for esc> <key> <answer> <note> [<key> <answer> <note>]...` | none | the question on /dev/tty with a row for each answer, and 0 with the chosen row's key on stdout (#3238). `<kind>` says how a `<fact>` that is too long is cut: `name` at its end, where a window's number or a program in brackets stays, and `place`, for a folder or a branch, in the middle. The first row is the safe answer: it is lit at the start, and `Esc` and `q` choose it. `<lost>` is what a yes loses, shown under the question in the warning colour, and may be empty. A new line in `<question>` starts its dim part. `<word for esc>` stands beside `esc` on the key line. Two answers with the keys `n` and `y` have the board's key line. 2 with a line on stderr for wrong arguments or no terminal |
| `border <name> [<place>]` | none | 0 after the border of cockpit's popup around it says the name in bold, cut at its end, and the place, a folder or a branch, dim, cut in the middle, or outside such a popup, where it does nothing (#3238). 1 with no terminal, 2 with no name or more than a name and a place |
| `popup-size <screen> <target> <columns> <rows> [<sessions>]` | none | 0 with the columns and the rows of the screen's popup, its border counted, on a client of that size, the rows that are free there, and cockpit-tui's version (#3238). The status bar of `<target>`'s session is left out, and `<sessions>` is the rows the sessions screen lists. For `accounts` it reads the accounts' names and emails, as the popup is as wide as they need. `@cockpit_popup_width`, `@cockpit_popup_height` and the board's agents are read in one tmux call. 1 with the reason on stderr for an option that is no size, a screen it does not know, a client under 3 cells or a tmux that gives no answer, 2 with the usage line for a missing or an extra argument |
| `panes <name>[,<name>...]` | none | 0, with one line per pane in tmux's order, one too for a pane whose window is in more than one session (#3046), cockpit's own panes left out, and the fields asked joined by `\x1f` in the order asked, and nothing with no pane. The names are `id`, `state` (`@cockpit_pstate`, what the bar shows), `review` (`@cockpit_review`), `session` (`@cockpit_session`), `runs`, `made` (`@cockpit_made`, the mark the board's resume sets on the pane it makes, #2746), `bill_mod` (`@cockpit_bill_mod`), `bill` (`@cockpit_bill`), `bill_file` (`@cockpit_bill_file`) and `bill_said` (`@cockpit_bill_said`), each at most once. `runs` is `1` when the pane runs the claude session `session` names, and `0` otherwise: its command is `claude` or version-shaped, and it has a `@panestate` or is an agent by `@cockpit_agents_glob` (#1719). A claude tmux names by its wrapper is `0`. `state` holds a waiting claude's behind a shell too (#3036), and with `@cockpit_pstate` not set it exits 1 and says so. `review` is the pane's own only when it runs an agent, its command in `@cockpit_agents_glob` or version-shaped, and empty otherwise. `session`, `made` and the four bill names are every pane's: agent-state's `account-mod held` reads its write back with the bill names (#2774). An option's newline, tab and `\x1f` print as spaces. It reads the one pane listing, so a listing tmux's format time limit cut is read again (#2718). 1 with `cockpit-tui: panes: <why>` on stderr and nothing on stdout: `tmux cut the pane listing three times`, tmux's own words for a failed call, and, with `state`, `review` or `runs` asked, `tmux did not answer the read of the agent list, @cockpit_agents_glob` or `the agent list, @cockpit_agents_glob, is empty: cockpit.tmux sets it, so load the plugin in the tmux config`, as those fields would then name no agent. `id`, `session`, `made` and the bill names read no agent list. 1 with `cockpit-tui: panes: cannot print: <why>` when stdout takes no write. 2 with `usage: cockpit-tui panes <name>[,<name>...], each once, from id state review session runs made bill_mod bill bill_file bill_said` for no names, an unknown name or one asked twice |
| `review-name %N [<root>]` | none | 0, with what names the pane across tmux servers, its server's socket path and its number, as `review/concede-<key>` has it, or with a root the folder of the pane's review of that repo (#3357). 1 with `cockpit-tui: review-name: <why>` on stderr, 2 with the usage line |
| `concede <line>` | the line | 0 after it prints what it did. It checks the pane (`TMUX` set and `TMUX_PANE` a pane id), then the line, then the state folder, and keeps the line's first 400 characters in `review/concede-<key>`, replaced whole through a temp file. 1 with `cockpit-tui concede: <why>; nothing recorded` on stderr |
| `git-flags [--filters <dir>]` | none | 0, with the fixed git safety flags one word per line, and without starting git. With `--filters <dir>`, the `-c` overrides that blank every filter driver and switch off every hook `<dir>`'s config names (#2895). 1 with `cockpit-tui: refusing: this repo's git filter has an unsafe name. See git config -l` on stderr for a name that holds `=` (#331) or is not valid UTF-8 (#2887), the same for `git hook` (#2895), and 1 with `cockpit-tui: refusing: git can't read this repo's settings. Run git config -l to see why` when git config ends any other way than 0, and 1 with `cockpit-tui: refusing: git timed out after 2 s` when it does not answer in 2 s (#2367), its process group killed. 2 with `usage: cockpit-tui git-flags [--filters <dir>]` for any other argument |
| `diffstat <root>` | none | 0, with `<add>\t<del>\t<new>\t<pm>`, the board's diff count against HEAD: an unborn HEAD counts the tree as new, and `+a -d` are tracked lines only, as on the board. 1 when `<root>` is not a repo, git config cannot read its config, a filter driver or hook name is refused, git fails to read HEAD or the diff fails, and when the wait for its git fails, with `cockpit-tui: diffstat: git could not be waited for: <why>` on stderr. 2 with `usage: cockpit-tui diffstat <root>` for anything but one argument. 3 when its git runs past 20 s, with `cockpit-tui: diffstat: git timed out after 20 s` on stderr |
| `nested-repos <dir>` | none | 0, with one `:(top,exclude,literal)<path>` record per untracked nested repo in `<dir>`'s repo, each ended by a NUL, the path from the root: the excludes `tmux-review`'s add takes, so a nested repo stays out of `prefix r`'s diff as it stays out of the board's count (#2585). Nothing for a repo with none. 1 when git fails, with `cockpit-tui: nested-repos: <why>` on stderr when the wait for git failed, 3 with `cockpit-tui: nested-repos: git timed out after 20 s` when its git runs past 20 s, and 2 with `usage: cockpit-tui nested-repos <dir>` for any other argument |

`HOOK_ABI` in `scripts/lib/tui.sh` holds the hook ABI the plugin expects. When the
plugin loads a binary that meets `TUI_MIN`, it asks `hook --abi` (`hook_abi_ok`),
within `TUI_BOUND`. On any other answer it shows `tui_build`'s line, "cockpit-tui is too old. Run
make tui in <the plugin's folder>", and `install.sh --check` fails its cockpit-tui row with
`TUI_ABI_MSG`, "cockpit-tui is not on the plugin's hook ABI N: run make tui". Unpinned, tui-fetch keeps such a binary, so the fix is a
build from the tree. A binary that gives no answer within the bound gets `cockpit-tui didn't answer.
Try again, or run make tui in <the plugin's folder>` instead at the load (#2666). A hook verb may print one line of Claude Code's hook
JSON on stdout, which `hook_run` hands on for `sub-reconcile` and `session` (#2672).

`tui_refusal` (`scripts/lib/tui.sh`) gives the one line for a binary the plugin refuses, the reason
and then the command to run. The folder is written so that the line can be pasted: the home folder
as `~`, and a path with a space in quotes after it (`~/'my plugins/tmux-cockpit'`). `install.sh
--check` has longer words of its own:

- older than `TUI_MIN`: `cockpit-tui is too old. Run <folder>/scripts/tui-fetch`
- silent on `--version` within `TUI_BOUND`: `cockpit-tui didn't answer. Try again, or run make tui
  in <folder>`
- not asked, with no bound to ask it with: `the command timeout is missing. Install the package
  coreutils`
- any other: `cockpit-tui is missing. Run <folder>/scripts/tui-fetch`

### `cockpit-tui branch`

The branch popup behind `prefix b` and the branch click on the pane border, built on the
shared picker (`pick.rs`). `scripts/tmux-branch` runs `cockpit-tui branch -C <dir>`.
The popup runs switch, track, create and the goto to another worktree itself, and
exits 0 with nothing printed. The script hands goto the pane the popup came
from and the client that pressed the key in `COCKPIT_BRANCH_PANE` and
`COCKPIT_BRANCH_CLIENT`.

| key | does |
|---|---|
| type | filters the list (case-insensitive substring) |
| `Enter` | `git switch <branch>`, `git switch --track <remote>/<branch>` on a remote-only row, or a goto to the worktree that holds the branch |
| `alt-Enter` | `git switch -c <name>` from the filter text, after `git check-ref-format --branch` accepts it |
| `esc` `^C` | cancels, prints nothing, exit 1 |

Rows are local branches by most recent commit, then remote-only branches. `(here)`
stands beside the current branch. `⑂` marks a branch checked out in another worktree: git refuses
to switch to it, so `Enter` selects the pane working in that tree, or opens a window there
beside the pane the popup came from, and never `cd`s a pane. With no list of the panes, as tmux
cut it at each of three reads or failed the call, `Enter` writes nothing and shows
`cockpit: cannot list the panes: <why>, press the key again`. A pane's tree is the
deepest worktree holding its work dir: `@cockpit_dir` when it is a directory, else,
for an agent's pane, its transcript's cwd as `workdir` reads it, else its cwd. An
agent's pane comes before a shell, by the board's own test: `@panestate`, the agent glob,
a version-shaped command, or an agent in its process tree. Each tree is read from
/proc. Where that read fails, one `ps` serves the rest of the list. So a wrapper with no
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
shows `⑂`, and `Enter` says it is gone and suggests `git worktree prune`. A forged line
naming a missing path names no such entry, so it is no worktree. When the main
checkout's `.git` is a file (`git init --separate-git-dir`, or a submodule), git lists
the git dir as the main checkout's path, on any version. That dir is no tree, so its
branch gets no `⑂`, and `Enter` reaches `git switch`, which refuses it. The preview is
`git log --graph --oneline -30` of the selection, read on a worker thread and cached
per branch. It shows `loading…` until it arrives, and below 60 columns it is hidden.

Every git read uses the `gitsafe` flags. A branch name is untrusted text: control and
bidi characters are dropped from what is drawn, and the action line carries the exact
ref. Before it runs, the line is checked as untrusted text (`branch::parse`): a verb
from `switch track create`, one line, a name `git check-ref-format --branch` accepts,
and for `switch`/`track` a ref that exists under `refs/heads` or `refs/remotes`. The
switch runs through `gitsafe::git_write`: the `gitsafe` flags but the protocol pins (a
switch may lazy-fetch a partial clone's blobs), every filter driver the repo names
blanked and every hook its config names switched off (git 2.54 on runs those, #2895), a repo
whose driver or hook name holds `=` or is not valid UTF-8 refused,
no submodule checked out (`-c submodule.recurse=false`, since a submodule's own
config names drivers no blanking reads), the inherited `GIT_DIR` and its kin
unset, and no prompt on the popup's terminal. Git's own refusal (a dirty tree) is the
`✕` note, its first line, with the whole message in the preview until the next key,
and the picker stays. goto checks its path the same way before it acts: a path that
`git worktree list` names, else `not a worktree of this repository`, and still a directory,
else `is gone`. A tree that can't be entered gets no new window, and the note is
`<path> can't be entered`. A pane already in it is still selected. A new window tmux
refuses is noted `cockpit: could not open a window in <path>`, and one tmux does not answer
in 2 s `cockpit: tmux did not answer new-window in 2 s; it may still do it`. A line the
binary prints on stdout is from one older than the plugin: the script acts on none, and
refuses it with the stale-binary message.

A branch name cannot contain a space, so the filter text `my branch` is refused with a
note on `alt-Enter`.

Each read waits 2 s for its git, and the preview's `git log` 20 s (#2367). A git past that
is killed with its process group. A read before the list shows makes the popup exit 2 with
`cockpit-tui: branch: git timed out after 2 s` on stderr. Later, the `✕` note names it, or
the preview reads `git timed out after 20 s`. The switch's config read waits 2 s too,
and past that the switch is refused with
`cockpit: the branch stays: git timed out after 2 s`. The switch itself has no limit: a kill
in the middle of a write can leave `index.lock` or a half-written index.

Every script that sources `scripts/lib/git.sh` runs git through it, `tmux-branch` (the
script before the picker) and the worktree hooks among them. It waits 10 s for each git and
its filter-config read, 60 s for the reads of the whole tree (`add`, `diff`, `diff-index`,
`diff-tree`, `ls-files`, `write-tree`, `cat-file`, `update-index` and `blame`), and 300 s for the
hooks' `worktree add` and `worktree remove` (#2572). A git past that is killed. Most start no
other process and are killed alone, so a signal to the script's group still reaches them at
once. `worktree add`, `worktree remove`, `add`, `diff` and `diff-index` start other gits
(`add` and `diff-index` a `git status` in each dirty submodule, and `diff` keeps that mode
though it now passes `--ignore-submodules=dirty`), and are killed
with the gits they start, so a signal to the script's group no longer reaches them: they end
at their own end or their bound. `tmux-branch` then fails with
`cockpit: git rev-parse timed out after 10 s in <dir>`, or names the filter-driver read, and
a hook prints the same words on stderr, for example
`git worktree add timed out after 300 s`. `worktree-create` then fails, except for its last
read, after the tree is made, which it only reports, and `worktree-remove` still exits 0, as
it always does. With no `timeout` on PATH no git runs, and the line says
`no timeout on PATH`.

### `cockpit-tui files`

The file browser behind the cockpit table's `o`, the menu's Browse folder row and a tap on the
pane-border path, built on the shared picker (`pick.rs`) and `files.rs`.
`scripts/tmux-open-path --folder` opens it in a popup on the pane's folder and
acts on the one line it prints. The binary never mutates.

| key | does |
|---|---|
| type | filters the folder (case-insensitive substring) |
| `Enter` | on a folder, goes into it and clears the filter. On a file, prints `view <path>` (the viewer) |
| `alt-e` | on a file, prints `open <path>` (the editor). On a folder, nothing |
| `←`, `⌫` on an empty filter | goes up, landing on the folder it left, and stops at `/` |
| `.` on an empty filter | shows or hides dotfiles. Elsewhere it is a letter of the filter |
| `alt-i` | shows or hides what `.gitignore`, `.ignore` and git's global excludes hide (the `ignore` crate, one level). Shown entries are dim, and `.git` is never listed |
| `alt-c` | prints `copy <path>` for the row, a folder included |
| `alt-a` | on a file, prints `add <path>`: the pane's prompt basket ([The prompt basket](../panel.md#the-prompt-basket)). On a folder, a `✕` note and nothing |
| `esc` `^C` | closes, prints nothing, exit 1 |

Folders come first, then names without regard to case. A symlink to a folder is a
folder, a broken one a file. A folder over 20000 entries lists the first 20000 and
says so in the header. The path printed is the folder as `realpath` sees it joined to
the row's own bytes, so a name that is not UTF-8 still prints exactly. A name with a
newline cannot ride one line: `Enter`, `alt-c` and `alt-a` give a `✕` note and print nothing.
Exit 2 is a bad argument, a folder that cannot be read or no terminal.

On a touch client the script opens a file in a terminal editor window instead of
VS Code. See [pickers-and-menus.md](../pickers-and-menus.md#the-path-picker).

`cockpit-tui files <dir> --select <name>` starts on the entry `name` of the
folder: the dotfiles on when it is a dotfile, the ignored entries on when the
ignore files hide it, the first row when the folder does not hold it. The name is
one entry, never a path: an empty name, a `/` or a control character is exit 2.
The script passes it when the viewer it opened closes with nothing printed, and
runs that viewer with `COCKPIT_VIEW_BACK=1`, which makes its `esc` hint and help
say `back` instead of `close`.

A program that `popup_open` starts in a popup gets the client's name as `COCKPIT_POPUP_CLIENT`. Each screen then
writes the name of its open view into the popup's border, the name bold and a fact dim, as `Settings` or `Board  2 waiting for you`, and draws no
first row with it (#3238).
The board also gets `COCKPIT_BOARD_ROWS`, as `<popup>/<window>`: the popup's rows and the free rows of the window when it opened, without the status bar. A window under 30
rows is a low one, where the live screen leaves the list three rows (#3281).
`COCKPIT_BOARD_FROM` is the pane it was opened from, which gets the `←`.

The browser keeps its state across a view and back. `--hidden` turns the
dotfiles on, `--ignored` the ignored entries, and `--filter <text>` types the
filter in, and the selection stays on `--select`'s entry when the filter shows it.
Each flag comes at most once, in any order after the folder. The filter is one
line of up to 200 characters with no control, bidi, line separator or paragraph
separator character, else exit 2 naming `--filter`. With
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

## Agent listing

`cockpit-tui --json` prints an array of objects, pretty-printed, one per agent pane and never
a non-agent pane. Each object has exactly these 16 keys, in this order:

```
id, where, state, title, doing, said, asked, msg, since, loc, diff, review,
session, path, dir, job
```

`where` is `sess:idx`, and nothing else: the window name is not carried. `title` is the pane's
label: the agent's name in the tab's own format, its session name else its folder's, else the window
name, then `(no title)`. `doing` is the kind and the text of its last step, as the board says it. `since` is seconds or `null`. `diff` is the board's stat cell (`+a -d`,
`?N new`, `clean`, `no repo`), or `unresolved` with an empty `loc`, or `git slow`, whose `loc` is
empty only while rev-parse has not answered, or `git timed out` or `git wait failed` ([The board as the review
queue](../board.md#the-board-as-the-review-queue) says when each shows). `--json` waits for git, so
its `diff` is never the board's blank. `state` is one of
`needs-input | running | behind | done | error | ""`.

`cockpit-tui --rows` prints the same panes tab-separated, 8 fields, no header. Its `since` is
the age as the board prints it:

```
glyph \t id \t where \t title \t (msg if needs-input else doing) \t since \t loc \t diff
```

Both exit 1, with `cockpit-tui: tmux is not reachable` on stderr, when the `list-panes` call
fails, so a wrapper can tell the two quiet answers apart: `[]` with exit 0 is "no agents", exit
1 is "no tmux". They exit 1 too, with `cockpit-tui: tmux cut the pane listing three times`,
when tmux's format time limit cut the pane listing at each of three reads (#2718).

## The action file

The board and the panel write exactly one line, `\n`-terminated, to `$COCKPIT_ACTION` on exit.
Nothing else is ever written there. With `COCKPIT_ACTION` unset, the board prints the line on
stdout instead, and refuses an action that has an expected value (below):

```
jump %N · review %N · panel %N · layouts %N            (the board)
kill %N · resume %N · switch %N                         (the board's x, o and m)
paste %N [stay] · send %N [stay]                        (the panel)
```

The verb is `[a-z]+`, the argument is a tmux pane id. With `stay` the panel opens again after the action,
at `$COCKPIT_ACTION.back`. The binary executes nothing.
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
`\n` too), at most 2 KiB (`EXPECT_MAX`). A longer value is refused, not cut, and the board
exits 1 with nothing written, as is an empty one. For `kill` it is the target pane's id and
`#{window_id}` (`%12 @9`) when the confirm opened, not its name: agent windows tend to share
one (`claude`), and a pane moved into a namesake would pass a name check. The wrapper reads the
pane's `#{window_id}` again and refuses with a `✕` note when it differs. For `restart` it is
the claude each target pane ran when the key was pressed, `<pid>/<session-id>/<claude pid>:<start>`,
space apart in the action line's order, one for each pane (#2671). For `resume` it is the session id the row
showed. The wrapper resumes only a lowercase UUID (`8-4-4-4-12` hex) that the
pane's `@cockpit_session` still holds. Only ASCII control characters are dropped (`is_ascii_control`), so the bytes match
what a shell `read` sees, and a C1 character such as U+009B stays. With `COCKPIT_ACTION` unset
such an action is refused, exit 1. An action sent by a yes on the board's confirm also writes
`$COCKPIT_ACTION.yes` when its question says what a yes covers: one line, any of `dropped`, `text`
and `background` (#2673), and for `switch` `conversation` too (#2902), under the same rules, before the
action line, and the board exits 1 with nothing sent when it cannot (#2671). The wrapper passes it
to `accounts switch`, each word as `--yes=<word>`, and refuses a `.yes` that
holds anything else, a word twice, or is a link, with `✕ cockpit: account not changed. Run make tui in
<cockpit's folder>`. For `restart` it holds each target pane's words, `;` between panes
(`text;;dropped text`), each word passed as `--yes=<word>`, and the wrapper refuses another word,
a word twice, a count of groups other than the panes', no word at all or a link with `✕ cockpit:
not restarted. Run make tui in <cockpit's folder>`. A kill's confirm writes
no `.yes`. The board also writes `$COCKPIT_ACTION.next`, one line with the pane id of the agent the board
comes back on after the action, under the same rules (#3281): the one it was on, or after a kill the
next one on screen. `scripts/cockpit-board` removes `act.expect`, `act.yes` and `act.next` before each run
of the board, so one trip's value never stands in for the next.

Beside `.text`, `$COCKPIT_ACTION.cmd` is one line: the pane's `#{pane_current_command}` when the
panel captured it. Both files are written before the action line, each created new with
`O_NOFOLLOW`. `scripts/cockpit-panel` reads the pane's current command again just before the
paste. When the two differ (a Claude Code that exited would take the answer as shell input), it
pastes nothing and logs it. Its note's reason is `the pane now runs <now>, not <then>`.
It also compares the pane's work folder, the one the board shows, with the one it read when the
panel opened, since the same command in another folder is another session or repo. On a change
it pastes nothing, and the reason is `the pane's folder is now <now>, not <then>`. A pane
gone by then gives `the pane %N is gone`, as does a pane whose command tmux reads as nothing
while it lists the panes without it. When tmux does not answer, the reason is
`tmux did not say what the pane %N runs`.

A text of an answer, or of a filled template that was left, goes with the pane that it was for (#3238). `.cmd` is then that pane's command, and
`$COCKPIT_ACTION.from` has the claude's line, empty when there was none, and after it the folder.
`scripts/cockpit-panel` compares with these in place of what it read at the open.

A pane that runs a claude its hooks named takes another test (#2875). When the panel opens,
`cockpit-tui panel-claude %N` reads the pane once (its process, `@cockpit_claude_pid` and
`@cockpit_session`) and prints that claude's name and its `<pid>/<session-id>`, but only while
`/proc` shows the pane's claude is the one named, in front of its terminal, and it holds a session
id. A panel opened over a shell or an editor in front of a stopped claude is for that program, and
takes the old checks. The panel keeps that
line, in a closed panel's kept file too, as it keeps the folder, unless that panel holds only answers or a form that `Esc` left. At the send,
`cockpit-tui panel-claude %N <line>` exits 0 for the same claude in the same session while that
claude is in front of its terminal (its process group is the terminal's foreground group, asked
up to four times within half a second, as a hook may take the terminal for an instant), and
the panel pastes whatever the pane's folder is by then: a working claude moves its folder with
each `cd`. Otherwise it pastes nothing, and the reason is one of
`its Claude started a new session since this was written, as /clear does`,
`it no longer runs the Claude its hooks named when this was written`,
`its Claude's process cannot be read or has no terminal of its own, so cockpit cannot tell what is in front of it`, or
`another program is in front of its Claude, as a shell after ^Z or a program that Claude opened`. So a `/clear` in that
claude refuses the send. The test runs within 3 s, and one past that pastes nothing and says so.
At the open, a read tmux did not answer, or a board without `panel-claude` (told with its fix, as
for `workdir`), keeps the panel from opening. A pane with no such claude, and a panel hidden
before #2875, keep the checks of the command and the folder. Before Send now to a claude,
`cockpit-tui panel-typed %N` exits 1 when its box holds text that is not Claude's own dim suggestion, and the send
is refused. After a message from the board, `cockpit-tui message-arrived %N <ms>` reads that message on stdin and looks for it in
the transcript of the pane's claude, among the rows since that time. It exits 0 when it is a turn there, 1 when it waits
for the end of one, 4 when neither came in 10 s, and 2 on a usage error. Each send writes one line to the
log: the pane, the verb, the characters, `same claude` or `old checks`, and `ok` or why, never
the text, with control characters written as escapes.


**Steps stay open.** An action taken from the Steps view has a third word, `<verb> <pane-id> stay`. After
it the wrapper runs the binary again in the same popup, on the view that every action leaves in
`$COCKPIT_ACTION.back`:

```
cockpit-tui panel %N --resume <back> --last ok:<verb>|pasted:<why>|failed:<why>
```

The file is a state file as a closed panel keeps it, with its rules
([What a closed panel keeps](../panel.md#what-a-closed-panel-keeps)). `ok` marks that step `✓ inserted` or
`✓ sent`, by the verb (earlier rounds' steps `✓ done`: the file keeps no verb per step), and selects the
next one with a command. `pasted:<why>` marks it too, as its text is in the pane, and the note says why
nothing pressed Enter. `failed:<why>` shows why as an error note and marks nothing. The loop ends when the
binary exits with no action, or with one taken anywhere but Steps. A file the binary refuses opens the
box with an error note. The command in it is the captured one, so the wrapper's pane guard still compares
against what the steps were written for. The binary still executes nothing: every paste and Enter is the
wrapper's.

What the next panel would open on, the steps with this one marked, is beside the action too, until the binary
holds the steps again. So a panel that is killed between the two loses no step, and does not offer the one
that went a second time.

The wrapper ends every action in one line, a `display-message` on the client that pressed the
key:
`cockpit: inserted N chars into <label>` for `paste`, `cockpit: sent to <label>` for `send`, and for a
send not done `cockpit: not sent: <reason>. Your text is kept: pick it with prefix =`, with the reasons above, or
`could not load the paste buffer for <label>` or `could not paste into <label>` when tmux refuses
(tmux's error goes to the log). Under `COCKPIT_READONLY` it sends nothing to the pane and writes nothing to tmux. It
only logs what it would have sent.

A text not sent is kept (#2875). Before its checks the wrapper moves each action's text aside
in its private folder, and a send that goes through removes it and every copy of the same text.
On its way out, whether a plain exit, ^C, a hangup, a TERM or a binary that does not come back,
it loads each text left into a tmux buffer of its own name, such as
`cockpit-unsent-3-1798300000-4242-1` for %3 (the time, the wrapper's pid, the text's number). The
note leads with the reason and says where the text is, in tmux's own list of buffers: `cockpit: not
sent: <reason>. Your text is kept: pick it with prefix =`, or `Your texts are kept: pick them with
prefix =`. A popup closed while a check still runs gives the reason
`the panel closed before the send was done`, and a binary that exited with a status adds `. The
panel crashed: <log>`. The log names each buffer too. A buffer with a name of
its own is never dropped by `buffer-limit` (tmux(1), BUFFERS), so it lasts until the server ends.
A hangup as the text is pasted gives the reason
`the panel closed as the text was pasted, so it may have arrived`. Once the text is in the
pane the note leads with that, so nobody pastes it twice: `cockpit: the text is in the pane, Enter not
pressed: Claude is on a menu there or tmux did not answer. Your text is kept: pick it with prefix
=`. While Claude asks
something it is `cockpit: the text is in the pane, Enter not pressed: Claude asks something there.
Your text is kept: pick it with prefix =`, for an insert too. A hangup before
the Enter gives `Enter not pressed, as the panel closed`, and one as it is pressed `Enter may be
pressed`. A draft kept beside the text gives its own reason only when it is alone. Each tmux call on the way
out has a bound of 2 s and a KILL 1 s later. After a load tmux did not answer, the wrapper asks
tmux for no more loads, and the note goes to the log only. A text tmux does not take goes to the
hidden panels' folder as
`<server pid>-<pane>-<time>-<pid>-<n>.unsent` (0600), which the one-day sweep clears, and the
note names that file instead. A text the wrapper cannot move aside is not sent, and is
kept the same way. A binary that cannot write its action keeps its text as a draft, as below,
unless the same folder refuses that too, and then says the text is lost.

A refused send opens a box over the view it came from (#2875). With every action the binary
writes `$COCKPIT_ACTION.back`, that view in the hidden panel's format, created fresh, 0600, never
through a symlink. On a refusal the wrapper runs every check, then runs the binary again with
`--resume` on that view and `--last refused:` followed by the verb, a tab, the program in
front of the pane now, a tab and the text's line count, a tab and `menu` when Claude is on one and the paste would have no brackets,
then the box's lines, which say what is in front now and give each reason. Beside that view is
`<view>.text`, the kept text as it would be pasted, which the panel shows. When the panel can't read it, the
screen says so and offers no send. A pane that is gone gets no box, as the binary cannot open on
it, and its text goes to a buffer as above. Esc and "Go back", the lit button, go back to the view. "Send it
anyway" writes `anyway %N`, and the wrapper runs the checks again on the
kept text and its kept basket. When the pane reads as the box said, the text is sent, and
otherwise a new box replaces the old. For a claude its hooks named that is the same claude,
session and program in front, and for any other pane the same command and folder. On a menu, with
a shell in front, a front tmux did not name, or a text of several lines for a program that may
run each one, a yes asks once more. The checks, the paste and the Enter are in
`scripts/lib/send.sh`. The paste and the Enter each run in one tmux command
with the test for a menu (`off_menu` in `scripts/lib/pane.sh`, #3198). On a menu the paste runs while
`bracket_paste_flag` is 1, and then no Enter follows, whatever a later test says (#3218). A send refused on a
menu comes back as the verb `paste`, so its yes presses no Enter. A send anyway from the
steps comes back to the steps. Copy writes `copy %N`, and the wrapper loads the text into a buffer
of its own name now and names it in the box, on its first line. A send anyway of a copied text
that is refused with no box says so as the panel closes. ^C closes the panel, and the way out
keeps the text. When the last send went through and an earlier text was not sent, the way out
says `cockpit: sent. An earlier text wasn't: pick it with prefix =`, so the sent one is not sent twice.

Typed text is kept when the panel leaves with no action (#2900), on Esc in the box, ^C, a HUP
or TERM, or a terminal that hangs up, and with it the screen the panel was on (#3010). The binary writes it
once, each file created fresh at 0600, as `$COCKPIT_ACTION.draft`,
the text, and beside it `$COCKPIT_ACTION.words`, one line of what is kept and a line `pane` when that is more than answers or a form that `Esc` left, and `$COCKPIT_ACTION.keep`, the hidden
panel's body on that screen, unless an ask opened beside a hidden panel, the body tops the hidden panel's cap or it
can't be read back. The body is stamped at the write. A hangup writes the text the loop last
held in memory, so no key press writes anything. A write that fails removes what it made, and
the binary exits 1, so the wrapper says the panel failed. The wrapper makes the pane's kept
file from `.keep` and `.draft` ([panel.md](../panel.md#what-a-closed-panel-keeps)), and says the words with the way back,
`cockpit: words kept · prefix f on api:0`, and the next panel key brings it
back. When that file can't be written, `.draft` goes to a tmux buffer as an unsent text does.

## Exit codes

`0` normal (an action was written, or none), `1` runtime failure (tmux unreachable, the board
or the panel with no terminal), `2` usage error (unknown verb, bad pane id, a bad
`COCKPIT_PANEL_MODE`), and for the screens that open on /dev/tty (`pick`, `choose`, `files`, `branch`,
`sessions`, `layouts`, `accounts pick`) no terminal to draw on. The board's key never fails
silently: a missing or unusable binary and a non-zero exit each end in one message. `3` and `4`
mean what each verb says: `pane <name>`, `accounts pick` and `diffstat` in the table above,
`label` in [The info screen](../board.md#the-info-screen), `workdir` in
[board.md](../board.md), `state` and `state sweep` in
[tui-code.md](../contributing/tui-code.md#the-state-verb), `sessions` and `layout restore` in
[layouts.md](../layouts.md), and `hook` in [states.md](states.md).
`layouts` exits 3 when its action cannot be written.

A verb that prints through `out` (every printing verb but those that write stdout themselves: pick,
files, branch, resume, panes, `accounts dirs`, `accounts kept`, msg, layout and hook) ends with exit 0 and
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
show at a screen's exit goes through `out::err_line()`, as a failed `backend::restore()` does.
ratatui-core's `Terminal` shows a hidden cursor on its drop and prints a failure with that macro.
cockpit-tui's backend writes `cockpit-tui: cannot show the cursor: <error>` and returns `Ok`, so the
drop's own print never runs.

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

A list read that drops rows whose tmux ids break their rule (a pane's `%` and digits, a window's
`@` and digits, a session's `$` and digits) logs one line for the read, and only when it
dropped one: `<read>: skipped 1 row whose ids are not tmux ids`, or `<n> rows` for more. The
reads are the board's fetch (`fleet list-panes`, a pane and a window id), the panes a claude runs
on for an account (`accounts list-panes`, a pane and a window id), the panes' work dirs
(`workdir list-panes`, a pane id) and the sessions view (`sessions list-panes`, a session id).

## The agent-event line, v2

An agent's adapter hands these lines to `scripts/cockpit-event` on stdin, and [What the core does
with each kind](states.md#what-the-core-does-with-each-kind) says what each kind does. The
schema is `contracts/agent-event.schema.json`.

One JSON object per line, with these fields and no other:

| field | required | shape |
|-------|----------|-------|
| `schema_version` | yes | the integer `2` |
| `agent` | yes | `^[a-z][a-z0-9-]{1,23}$`, the adapter's fixed name: 2 to 24 characters, a trailing `-` allowed |
| `kind` | yes | `turn.start`, `turn.end`, `tool.start`, `tool.end`, `input.needed`, `input.ended` or `session.end` |
| `pane` | yes | the tmux pane id, `^%[0-9]{1,10}$` |
| `session` | yes | the agent's session id, 16 to 64 lowercase hex |
| `at` | yes | UTC, `2026-11-18T09:31:05Z`, an optional fraction |
| `outcome` | on `turn.end` only | `answer`, `aborted`, `refusal` or `error` |
| `failed` | optional, on `tool.end` only | `true` or `false` |

- `outcome` is required on `turn.end` and refused on every other kind.
- `failed` is refused on every kind but `tool.end`. It is information only: no
  state reads it, and a `tool.end` is `running` whether `failed` is
  true, false or absent. It is kept for a reader that logs or shows events.
- Any other key is refused (`additionalProperties: false`), so a line cannot
  carry an answer, a prompt, a tool's input or a path. `agent` is the one field
  that holds a word, at most 24 characters: the adapter's fixed name, a constant
  in that adapter's code, never derived from a session, project, path or user
  input.
- Ids are opaque lowercase hex. An adapter strips separators: a UUID such as
  Claude's session id becomes its 32 hex digits.
- Kinds are `noun.verb`, lower case, one dot.
- A change to any field bumps `schema_version`, by the rule in
  `contracts/README.md`.

Subagent kinds are left out: a subagent's start can be missing while its
end arrives, and the subagent log already comes from the settings hooks. A
`session.start` is left out too: it fires once per load, never after `/clear`.

`scripts/cockpit-event` checks each line against the schema's rules in bash (the closed
key set, `schema_version`, every pattern and enum, `outcome` on `turn.end` alone and `failed`
on `tool.end` alone). A line that fails writes nothing. A line holds at most 4095 bytes before
its newline: one of 4096 bytes or more fills the read and is refused whole, and what follows the
cut up to the newline is dropped, never read as a line of its own. A string with a backslash
escape is refused, since no value the schema allows needs one.
