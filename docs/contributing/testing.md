# Testing

Tests guard the claims in AGENTS.md, "What must always hold", and the main
user flows. Run them with `tests/run.sh` and `make tui-test`.

## Private sockets and HOME

The suite puts every tmux socket in a folder of its own, `/tmp/cs.<6>`, unless
`TMUX_TMPDIR` names one (#1098). A socket there that cleanup does not know
fails the run, so a block registers each server in `SOCKS` or `SOCKP`. The
suite runs under its own `HOME` and drops the caller's XDG folders,
`COCKPIT_LOG`, editors, `GIT_` names, `BASH_ENV` and cockpit switches.
The tui runner gives each test binary its own `TMUX_TMPDIR` and an empty `HOME`,
and unsets `TMUX`, `TMUX_PANE`, `TMUX_COCKPIT_DIR`, `CLAUDE_CONFIG_DIR`,
the XDG config, state, cache and data folders, and every `COCKPIT_` name but
`COCKPIT_TEST_*`, `COCKPIT_REQUIRE_TMUX` and `COCKPIT_WRITE_DOCS`.

## The guard and its switch

`.cargo/config.toml` gives cargo a runner, `tui/tests/claude-guard/runner`,
on x86_64 and aarch64, gnu and musl. It puts a refusing `claude` and `gh`
first on each test binary's `PATH` and fails a binary that started either.
The fix is in the rig: `fake::rig_path` and `fake::rigs_gh` put its stub first.

`COCKPIT_TEST_CLAUDE_GUARD=0` lifts the guard for both and nothing else: `HOME`
stays empty. `make tui-test` sets it to 1 itself. On another target the row
`this_run_is_behind_the_guard_where_one_was_asked_for` fails and names the
lines to add. A runner of your own ends with
`exec <checkout>/tui/tests/claude-guard/runner "$@"`. `cargo run` gets no guard.
The runner knows cargo's tests by their folder and does not start a binary from
one it does not know (#3206). When a new cargo moves them, add the folder there.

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

docs/contributing/checks.md lists each part of every claim and main flow with
its one check. A test in that table stays, and any other test is deleted.

Three code rules have no check: only tui/src/panics.rs takes or sets the
panic hook, only tui/src/backend.rs names ratatui's `CrosstermBackend`, and
only backend.rs and push.rs leave raw mode or the alternate screen.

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
