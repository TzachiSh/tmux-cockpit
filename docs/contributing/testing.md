# Testing

Tests guard the claims in AGENTS.md, "What must always hold", and the main
user flows. Run them with `tests/run.sh` and `make tui-test`.

## Private sockets and HOME

The suite puts every tmux socket in a folder of its own, `/tmp/cs.<6>`, unless
`TMUX_TMPDIR` names one (#1098). A socket there that cleanup does not know
fails the run, so a block registers each server in `SOCKS` or `SOCKP`. The
suite runs under its own `HOME` and drops the caller's XDG folders,
`COCKPIT_LOG`, editors, `GIT_` names, `BASH_ENV` and cockpit switches.
The tui runner gives each test binary its own `TMUX_TMPDIR` and unsets
`TMUX`, `TMUX_PANE`, `TMUX_COCKPIT_DIR` and the log and cache variables.

## The guard and its switch

`.cargo/config.toml` gives cargo a runner, `tui/tests/claude-guard/runner`,
on x86_64 and aarch64, gnu and musl. It puts a refusing `claude` and `gh`
first on each test binary's `PATH` and fails a binary that started either.
The fix is in the rig: `fake::rig_path` and `fake::rigs_gh` put its stub first.

`COCKPIT_TEST_CLAUDE_GUARD=0` lifts the guard for both. `make tui-test` sets
it to 1 itself. On another target the row
`this_run_is_behind_the_guard_where_one_was_asked_for` fails and names the
lines to add. A runner of your own ends with
`exec <checkout>/tui/tests/claude-guard/runner "$@"`. `cargo run` gets no guard.

Under `COCKPIT_TEST_TMUX_GUARD`, which `.cargo/config.toml` sets, the product
runs a plain `tmux` only with `TMUX` unset and `TMUX_TMPDIR` an existing
folder (#1089). Helpers check through `fake::checked_tmux`, and the row
`the_product_refuses_a_plain_tmux_bound_for_the_callers_server` holds it.

## The poller switch, COCKPIT_NO_AUTOSTART

With `COCKPIT_NO_AUTOSTART` set and not empty, no sweep or notification
starts `cockpit-tui poll` (#1111). The suite exports it. Start a probe
server with it set, `@cockpit_bg_poll off` and a stub `claude` on `PATH`.

## The tui/test-env rule

A tui test writes the environment only through `tui/test-env`, as
`fake::set_var(&held, ..)` and `fake::remove_var(&held, ..)`. clippy refuses
a raw write anywhere else. Nothing lints the crate, so it is the one root of
trust: a change to it adds no `pub` item that writes the environment or
hands out an `EnvHeld` without the lock.

## Claims, flows and their checks

This table lists every part of each claim in AGENTS.md, "What must always
hold", and each main user flow, with its one check. A check in the table
guards the list, main flows included. A test in the table stays, and a flaky
one is fixed. Any other test is deleted. "none yet" means the part has no
check today.

The kinds: a `tests/run.sh` block on real tmux, real git or a stub tmux, a
cargo test on a private tmux server, a cargo unit test, or a test of the
`cockpit-events` mod that `claude plugin test` runs.

| Claim | Part | Check | Kind |
|---|---|---|---|
| 1 | Review text reaches only an agent pane | `tmux-review --deliver: guards refuse before anything is pasted` | run.sh real tmux |
| 1 | Panel text reaches only its own pane | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | run.sh real tmux |
| 1 | An idle pane gets the review typed but not submitted | `tmux-review --deliver: the composed review lands typed-but-unsent` | run.sh real tmux |
| 1 | A busy pane gets nothing pasted, and its review is queued | `tmux-review: a delivery into a busy pane is queued — the store is archived, the pane's buffer holds the review, nothing is pasted` | run.sh real tmux |
| 1 | A queued review is handed over once, at the next Stop | `review-gate plugin: a queued review is the Stop's whole additionalContext, once, and drains on a rewake too` | run.sh real tmux |
| 1 | A delivery cut at any clock call lands once or says it cannot tell | `a review delivery cut at each clock call delivers once or says it cannot tell, never pasted with the review lost (#2774)` | run.sh real tmux |
| 1 | Each delivered batch stays in delivered.md until the next approve | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | run.sh real tmux |
| 2 | Kill re-checks the pane at the kill | `cockpit-board: kill %N re-checks the pane's window id, kills the pane only (#301); request %N is unknown (#288)` | run.sh real tmux |
| 2 | A session kill re-checks the id and the name | `tm sessions picker: tm re-checks the id and the name before it acts (#245)` | run.sh real tmux |
| 2 | A poller start never signals a reused pid | `agent-view: agent_needs_input / agent_completed mark the pane, start one poller (#174)` | run.sh real tmux |
| 2 | A sweep never signals a stale poller pid | `poller: a pane on another CLAUDE_CONFIG_DIR is polled against that dir (#194)` | run.sh real tmux |
| 2 | Restart hits only the pane chosen, checked at that moment | `a_restart_leaves_a_pane_that_runs_another_claude_than_when_the_key_was_pressed` (tui/tests/resume.rs) | cargo private tmux, stand-in claude |
| 3 | A review never writes the agent's index | `tree_diff never writes the agent's index` | run.sh real git |
| 3 | A review never changes files or branches | `planted_git_config_never_runs` (tui/tests/data.rs), and for the index `tree_diff never writes the agent's index` | cargo, and run.sh real git |
| 3 | A review runs nothing the repo configures | `repo git config cannot run commands through a review` | run.sh real git |
| 3 | A filter name that holds = runs nothing either | `git.sh refusal is shown by tmux-review (#330)` | run.sh real tmux |
| 3 | revdiff runs nothing the repo configures | none yet: revdiff runs it today |  |
| 3 | Approve writes only objects and its own ref, and runs no filter | `tmux-review: approve keeps out of every gitlink, in a private temp dir (#441)` | run.sh real tmux |
| 4 | A name, path or title is never a tmux format | `a name, path or error line never runs as a tmux format (#289)` | run.sh real tmux |
| 4 | A folder name never runs through the status job | `a directory name can no longer run code through the status job` | run.sh real tmux |
| 4 | A plugin folder's name is data where a shell reads it | `the board binary starts from a plugin under a folder holding = and a quote (#1808)` | run.sh real tmux |
| 5 | Screen secrets are redacted before a model call | `a_fix_hides_a_secret_on_the_screen` | cargo unit |
| 5 | A token is never printed | `accounts token keeps a piped setup-token and prints none of it (#1817)` | run.sh real tmux |
| 5 | No token is in anything the account mod hands on | `no token is in anything the mod hands on` | mod test |
| 5 | The billed token never goes to another host | `a model request to another host is refused with the host, masked, and nothing is sent` | mod test |
| 5 | A wrapper's variable values never reach a layout save | `layout save: a claude that a wrapper started is saved by the first agent in its pane's tree (#2169)` | run.sh real tmux |
| 5 | The panel's model call can't edit files or run commands | `every_read_only_profile_denies_the_writers`, `no_read_only_argv_offers_bash_and_every_one_denies_it` and `the_text_profile_is_todays_argv` (tui/tests/panel_request.rs) | cargo unit, real Claude proves it |
| 6 | A pane shows the account it bills, also when a switch is cut | `accounts switch, cut at each clock call of its bill write and read back, holds what it says (#2774)` | run.sh real tmux |
| 6 | A billed pane's model request goes out on the billed token | `a model request goes out on the billed token` | mod test |
| 6 | A bill that cannot be set up sends nothing on the login | `a hook that fails before the send refuses the request, and nothing goes on the login` | mod test |
| 6 | A switch keeps the pane, its id and its folder, and loses no typed text without asking | `accounts switch restarts a pane's claude under the next open account (#1725)` | run.sh real tmux |
| 6 | The real hooks mark typed text for the switch to read | `register() starts the draft mark at the session start and hooks the edits` | mod test |
| 6 | A switch without the account mod keeps the old session resumable | none yet |  |
| 7 | A gone claude's state ends | `a sweep ends the state of a pane whose claude is gone (#2711)` | run.sh real tmux |
| 7 | An error never hides "needs you" | `state ranking: needs-input > error > running > done` | run.sh real tmux |
| 7 | A Stop's state lands when a write is cut | `agent-state (#1450): a Stop's done, counts and folder, a Notification's writes, the resends and account-auto` | run.sh real tmux |
| 7 | A turn's end line never lands before its start line | `a turn.start waits for its run, and the turn.complete line waits behind it` | mod test |
| 8 | A hook fault returns, prints nothing and shows one error | `hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621)` | run.sh stub tmux |
| 8 | A hook's read of its input is bounded | `notify's deadline covers the whole read, not each line` | run.sh real tmux |
| 8 | The mod's turn hook does not wait for cockpit | `the hook does not wait for the push` | mod test |
| 8 | A whole hook run ends while tmux is stopped | none yet |  |
| 9 | A saved layout comes back whole | `a_saved_layout_comes_back_into_a_fresh_server` | cargo private tmux |
| 9 | A save whose pane listing was cut writes nothing | `a_save_whose_pane_listing_was_cut_at_each_read_writes_none_and_records_a_cut` | cargo private tmux |
| 9 | A failed write never replaces a good save | none yet (#2889) |  |
| 10 | Uninstall removes only cockpit's entries | `install.sh --uninstall --hooks removes only cockpit's entries` | run.sh |
| 10 | Install and uninstall touch only their own links | `install.sh only ever touches its own links` | run.sh |
| 10 | Uninstall keeps the user's own statusLine | `install.sh --hooks sets cockpit's statusLine in a folder that has none, and keeps one there (#1813)` | run.sh real tmux |
| 10 | A downloaded binary is verified before use | `cockpit-tui: tui-fetch verifies before it installs, and never breaks a working binary` | run.sh real tmux |
| 10 | The fetch sorts an rc below its release | `cockpit-tui versions: an rc sorts below its release (semver_ge, #1747)` | run.sh real tmux |
| 10 | The revdiff tarball is verified before use | `revdiff: the doctor grades it and bootstrap.sh fetches it, verified` | run.sh real tmux |
| 11 | Removing a worktree keeps a dirty tree, an unmerged branch and the main checkout | `worktree-create: EnterWorktree lands under ~/.cache/cockpit-wt/<name>, on a branch of that name` | run.sh real tmux |
| 11 | A worktree with only an untracked file is kept | none yet |  |
| 12 | The plugin's bar walks no panes on redraw | `install.sh --check: one row per thing that can be wrong, exit on the worst` | run.sh real tmux |
| 12 | A cockpit tmux call gives up after its bound | `cockpit-tui --json: a tmux call that does not answer in 2 s ends the read (#2364)` | run.sh stub tmux |
| 12 | The bounded reads end by their bounds | `the bounded reads end by their bounds, and with no timeout on PATH run nothing and say so (#746, #2154)` | run.sh real tmux |
| 12 | A shell key or menu returns while tmux is stopped | none yet |  |
| owner | A cut compare never clears a changed basket | `basket_clear (#736): a compare that tmux cuts never clears a changed basket` | run.sh real tmux |

| Flow | What it does | Check | Kind |
|---|---|---|---|
| states | A recorded hook walks the state | `agent-state: recorded hook payloads walk the state by event table (#1566)` | run.sh real tmux |
| states | A turn end in Claude Code becomes one turn.end line | `turn.complete aborted emits exactly one turn.end outcome aborted` | mod test |
| board | The return trip lands on the same pane | `cockpit-board: the return trip lands on the same pane, and a ✕ note stays` | run.sh real tmux |
| review | Review, deliver, approve, then the next review is the delta | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | run.sh real tmux |
| panel | Insert and send reach the pane clean | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | run.sh real tmux |
| sessions | Switch, create, kill and rename | `tm sessions picker: switch, create, kill, rename and --needs from a login shell (#245)` | run.sh real tmux |
| branches | Switch, track and create | `tmux-branch (#246): the popup's keys switch, track, create and refuse` | run.sh real tmux |
| layouts | Save, restore and the saves picker | `tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5)` | run.sh real tmux |
| accounts | A switch through the account mod | `accounts switch hands a pane with the account mod to the mod (#1817)` | run.sh real tmux |
| install | Install merges into the user's settings | `install.sh --hooks merges additively` | run.sh |

## What only a real Claude Code can prove

A stand-in `claude` shows the rest. Claims 2, 3, 4, 9, 10 and 12 need no real one.

- 1: its prompt holds a bracketed paste unsent, and it acts on the Stop hook's additionalContext.
- 5: `--tools ""` and the deny list really stop an edit or a command.
- 6: which account Anthropic bills, and how its guard treats the account mod.
- 7: which hooks it fires on an Esc.
- 8: how it reacts to a hook's exit code, output and timeout.
- 11: it removes the tree itself before it calls the worktree hook.

## Show a change from the outside

Show the change once, as a person uses it, on real tmux and real git. Start
a private server with `-L` and `-f /dev/null`, load the plugin, send keys
and read the screen with `capture-pane` (the `live-tmux-probe` skill). Only
claude, gh, the model and the network get a stand-in. Put the commands and
what they showed in the PR body. Add a test only for a claim or a main flow
with no check, after looking for one to extend.

## CI

The suite's HOME is its own, so the workflows name `CARGO_HOME` and `RUSTUP_HOME`.
`mod-tests` runs `claude plugin test` on the version
`.github/claude-code/package.json` pins and, not required, on the newest.
