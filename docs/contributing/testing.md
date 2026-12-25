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
hold", and each main user flow, with its one check, where that check is, and
the repeats that go. A check in the table guards the list, main flows
included. A test in the table stays, and a flaky one is fixed. Any other test
is deleted, and a dropped repeat is named where a reader might look for it.
"none yet" means the part has no check today.

A check is a `tests/run.sh` block, named by its title, a cargo test in a
file under `tui/tests`, a unit test inside a source file (marked inline), or
a test of the `cockpit-events` mod that `claude plugin test` runs.

| Claim | Part | Check | Where | Repeats that go |
|---|---|---|---|---|
| 1 | Claude Code's prompt holds a bracketed paste unsent, and Claude Code acts on the Stop's additionalContext | none yet: stand-ins only, a real Claude Code proves it |  | - |
| 1 | An idle pane gets the review typed, not submitted | `tmux-review --deliver: the composed review lands typed-but-unsent` | tests/run.sh | - |
| 1 | Review text reaches only an agent pane (the early guards) | `tmux-review --deliver: guards refuse before anything is pasted` | tests/run.sh | `two_panes_with_the_name_are_an_error_never_the_first` (tui/tests/pane_role.rs), `a_lost_or_foreign_review_is_said_and_the_stop_flags_the_diamond` (tui/tests/hook.rs), `a_drains_copy_is_taken_and_any_other_shape_gets_the_foreign_call` (tui/src/hook/plugins/review_gate.rs, inline) |
| 1 | Review text reaches only its own pane: two deliveries at once do not cross | `tmux-review --deliver: concurrent deliveries do not cross-wire panes` | tests/run.sh | - |
| 1 | Review text reaches only its own pane: a pane that stopped being an agent, or reached needs-input, gets nothing at paste time | `tmux-review --deliver: the paste is gated atomically, so a pane that stopped being an agent never gets it` | tests/run.sh | - |
| 1 | Panel text reaches only its own pane | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | tests/run.sh | - |
| 1 | A busy pane gets nothing pasted, and its review is queued | `tmux-review: a delivery into a busy pane is queued — the store is archived, the pane's buffer holds the review, nothing is pasted` | tests/run.sh | `tmux-review --deliver: a busy pane gets the review queued for its next turn boundary` |
| 1 | A queued review is handed over once, at the next Stop | `review-gate plugin: a queued review is the Stop's whole additionalContext, once, and drains on a rewake too` | tests/run.sh | `a_queued_review_is_taken_and_released_then_done_and_running` (tui/tests/hook.rs), the inline rows of tui/src/hook/plugins/review_gate.rs |
| 1 | Each delivered batch stays in delivered.md until the next approve | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh | `tmux-review: a delivered review's comment store does not outlive the popup that made it` |
| 1 | A delivery cut on the older review's queue mark is handed over once | `a review delivery cut on the older review's queue mark delivers once, never handed over twice (#2774)` | tests/run.sh | - |
| 2 | Kill hits only the chosen pane, checked at the kill | `cockpit-board: kill %N re-checks the pane's window id, kills the pane only (#301); request %N is unknown (#288)` | tests/run.sh | the kill rows of tui/tests/board.rs (`two_windows_with_one_name_expect_different_ids`, `no_window_id_refuses_the_kill`, `y_writes_the_verb_and_the_expected_name`), `a_kill_expects_the_name_tmux_has_not_the_one_drawn` (tui/tests/sessions.rs) |
| 2 | The x key's confirm writes the pane and window id the kill re-checks | `cockpit-board: x asks first, y writes kill %N and its pane and window ids as .expect` | tests/run.sh | - |
| 2 | A session kill re-checks the id and the name at that moment | `tm sessions picker: tm re-checks the id and the name before it acts (#245)` | tests/run.sh | - |
| 2 | Restart hits only the chosen pane (no tests/run.sh block covers the R key) | `a_restart_leaves_a_pane_that_runs_another_claude_than_when_the_key_was_pressed` | tui/tests/resume.rs | the inline restart rows of tui/src/fleet.rs |
| 2 | A reused published pid is never signalled | `agent-view: agent_needs_input / agent_completed mark the pane, start one poller (#174)` | tests/run.sh | the inline `alive()` test in tui/src/poll.rs, `pid_sig: a signal goes only to the process whose start time was read (#1227)`, `agent-view: the poller slot is a compare-and-set, rechecked each tick (#174)` |
| 2 | A sweep never signals a stale poller pid | `poller: a pane on another CLAUDE_CONFIG_DIR is polled against that dir (#194)` | tests/run.sh | - |
| 2 | A restart after a yes to losing text skips the in-call gate, and a background command can start between the read and the restart | none yet: the limit is stated, not tested |  | - |
| 3 | A review never writes the agent's index | `tree_diff never writes the agent's index` | tests/run.sh | `tree_diff and approve write no shared index into a split-index repo (#2439)` |
| 3 | A review runs nothing the repo configures | `repo git config cannot run commands through a review` | tests/run.sh | `a failed filter-config read starts no git that could run a filter (#2538)`, `tree_diff: an inherited GIT_*_PATHSPECS changes nothing it counts or runs (#673)`, `a partial clone's lazy fetch cannot run the repo's planted remote config (#217)` |
| 3 | A filter driver named with = is refused | `git.sh refusal is shown by tmux-review (#330)` | tests/run.sh | `a_filter_driver_named_with_an_equals_sign_is_refused` (tui/tests/data.rs), `a_filter_driver_named_with_an_equals_sign_refuses_the_switch` (tui/tests/branch.rs) |
| 3 | A review leaves the files, the index and the branches alone, and approve adds no ref but its own | none yet |  | - |
| 3 | Approve writes only objects and its checkpoint ref, never the real index | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh | - |
| 3 | Approve runs no gitlink filter, and a raced link keeps the victim | `tmux-review: approve keeps out of every gitlink, in a private temp dir (#441)` | tests/run.sh | - |
| 3 | The board's own git reads run nothing the repo configures (also the git guard function `gitsafe::command`) | `planted_git_config_never_runs` | tui/tests/data.rs | - (it drives the board's reads, not a review) |
| 3 | revdiff 1.13.0 runs nothing the repo configures (fsmonitor, textconv, filters, the post-index-change hook) | none yet (#2891): revdiff runs them today |  | - |
| 4 | A name or path never runs as a tmux format (shell `fesc`) | `a name, path or error line never runs as a tmux format (#289)` | tests/run.sh | `the menu is not a way for a directory name to run tmux commands`, `a pane's name: tmux-rename pane writes @cockpit_role on that pane alone (#1408)`, `tmux-open-path: a clicked file name is never run as a tmux format (#289)`, `a message shows a name as written, and runs nothing in it (#1096)`, `a session name is data in the move menu`, `tmux-review: a pane id that is not %<digits> never reaches tmux`, `tmux-review --deliver: a session name cannot inject tmux format syntax into the notice`, `cockpit-tui info: values from outside cannot move a field or reach the terminal`, `tm sessions picker: a name is data, never a tmux format (#245)`, `act_switches_to_a_metacharacter_name_literally` (tui/tests/branch.rs, git argv with no shell text) |
| 4 | A name never runs through a shell in the status job | `a directory name can no longer run code through the status job` | tests/run.sh | - |
| 4 | A folder name never runs as tmux commands through the menu | `the menu is not a way for a directory name to run tmux commands` | tests/run.sh | - (display-menu expands an item, then parses it) |
| 4 | A clicked file name with a quote reaches the editor's command as data | `tmux-open-path: the editor command survives odd filenames` | tests/run.sh | - (tmux-open-path is a road of its own) |
| 4 | A plugin folder's name is data where a shell reads it | `the board binary starts from a plugin under a folder holding = and a quote (#1808)` | tests/run.sh | - |
| 4 | `semi_esc` and `branch::fesc` (tmux command text written in Rust) | `a_session_window_and_folder_that_end_in_a_semicolon_come_back` | tui/tests/layout.rs | the inline `semi_esc` row of tui/src/branch.rs, the `fesc` row of tui/tests/branch.rs, `with_no_pane_there_a_window_opens_beside_the_origin` (tui/tests/branch_goto.rs), `a_new_id_saves_in_the_shells_order` (tui/src/hook/session.rs, inline), the format-escape rows of tui/src/layout/restore.rs, the x row of tui/tests/basket_tmux.rs |
| 4 | `sh_quote` (shell text written in Rust) | `a_json_value_comes_back_as_typed_and_no_output_shows_it` | tui/tests/layout.rs | `sh_quote_reads_back_the_same_in_sh` (tui/src/msg.rs, inline), the shell-line rows of tui/src/fleet.rs and tui/src/resume.rs |
| 4 | `start_cmd`, the poller's start line | `the_start_quotes_the_path_and_the_dir_for_sh_and_doubles_each_hash` | tui/src/poll.rs (inline) | - |
| 4 | The draft gate's if-shell command text | `the_draft_gate_runs_the_restart_on_a_whole_0_alone` | tui/src/data.rs (inline) | - |
| 5 | Redaction on the envelope road (screen, repo, turn and ask-code sections) | `a_key_glued_to_a_word_by_a_direction_control_is_hidden_in_every_redacted_section` | tui/tests/panel_envelope_sanitize.rs | `a_private_key_block_goes_whole_even_when_cut_off` and `an_explain_hides_a_secret_on_the_screen` (tui/tests/panel_core.rs, the same road), the two tests of tui/tests/panel_redact_joined.rs (tricks inside the pattern), `a_key_glued_or_split_by_a_direction_control_is_hidden` (tui/tests/panel_envelope_redact.rs), `the_window_lines_work_folder_is_redacted_and_counted` and `agent_text_is_redacted_and_counted` (tui/tests/panel_envelope_work.rs, sections of the same road) |
| 5 | The redaction patterns: a token shape is the secret itself | `each_token_shape_is_hidden` | tui/tests/panel_core.rs | the pattern repeats in tui/tests/panel_envelope_redact.rs and tui/tests/panel_redact_gaps.rs |
| 5 | Redaction on the ask road (`load_in` in ask.rs, kept in the ^Z state) | `a_key_at_the_cut_is_hidden_whole` | tui/tests/panel_ask.rs | `a_key_glued_to_a_word_by_a_direction_control_is_hidden_in_an_asks_code` (tui/tests/panel_envelope_sanitize.rs), `a_private_key_body_is_hidden_line_by_line` (tui/tests/panel_ask.rs) |
| 5 | Redaction on the commit subject road (`clean` in changes.rs) | `a_secret_in_a_commit_subject_is_sent_hidden_and_counted` | tui/tests/panel_changes_wired.rs | `a_secret_shaped_commit_subject_comes_out_redacted` (tui/tests/panel_changes.rs) |
| 5 | Redaction on the wrapper env note written to disk | `layout save: a claude that a wrapper started is saved by the first agent in its pane's tree (#2169)` | tests/run.sh | `a_wrapper_names_the_env_it_set_and_never_a_value` (tui/src/data.rs, inline), `a_claude_line_shows_a_json_value_as_dots` (tui/src/layout/restore.rs, inline, no listed road) |
| 5 | Each secret shape (token shapes, PEM, secret names) on each road | none yet: each road uses one secret, and one test covers the token shapes |  | - |
| 5 | Files read in explore mode skip redaction | none yet: the limit is stated, not tested |  | - |
| 5 | A setup token is never printed | `accounts token keeps a piped setup-token and prints none of it (#1817)` | tests/run.sh | `on_a_terminal_the_token_is_read_with_echo_off_and_the_settings_put_back` (tui/tests/accounts_token.rs), the inline `token_in` rows of tui/src/fleet/accounts_token.rs, `no_prompt_or_tool_content_reaches_a_line` (tui/src/hook/trace.rs, inline, a log row) |
| 5 | The account mod hands on no token | `no token is in anything the mod hands on` | mods/cockpit-events/tests/account.test.ts | - |
| 5 | The billed token never goes to another host | `a model request to another host is refused with the host, masked, and nothing is sent` | mods/cockpit-events/tests/account.test.ts | - |
| 5 | The panel's model call cannot edit | `every_read_only_profile_denies_the_writers` | tui/tests/panel_request.rs | `read_only_turns_the_hooks_off_and_text_keeps_them` and `a_read_only_call_pins_the_permission_mode` (tui/tests/panel_request.rs), `launch_sends_an_exploring_write_through_the_read_only_argv` (tui/tests/panel_explore.rs), the read-only rows of tui/tests/panel_ask.rs |
| 5 | The read-only call loads no repo settings: hooks off, cwd outside the repo | `the_read_only_profile_reads_and_never_writes` | tui/tests/panel_request.rs | - |
| 5 | The panel's model call cannot run commands | `no_read_only_argv_offers_bash_and_every_one_denies_it` | tui/tests/panel_request.rs | - |
| 5 | The default text call has an empty tool list | `the_text_profile_is_todays_argv` | tui/tests/panel_request.rs | - |
| 5 | `--tools ""` and the deny list really stop an edit or a command | none yet: the argv checks above only, a real Claude Code proves it |  | - |
| 6 | A pane shows the account it bills | `accounts switch, cut on its bill file's name, holds what it says (#2774)` | tests/run.sh | `the_tile_names_the_account_its_hooks_saw` (tui/tests/data.rs), tui/tests/account_at_reads.rs, `a SessionStart cut at each clock call of its write drops the old bill and names its claude (#2774)`, `agent-state account-mod held, cut at each clock call of its write and its check, unsets the bill (#2774)` |
| 6 | A billed pane's request goes out on the billed token | `a model request goes out on the billed token` | mods/cockpit-events/tests/account.test.ts | - |
| 6 | A bill that cannot be set up sends nothing on the login | `a hook that fails before the send refuses the request, and nothing goes on the login` | mods/cockpit-events/tests/account.test.ts | - |
| 6 | A switch through the account mod loses no session | `accounts switch hands a pane with the account mod to the mod (#1817)` | tests/run.sh | `accounts_switch_restarts_the_pane_under_the_next_open_account` (tui/tests/hook.rs), tui/tests/accounts_pick.rs |
| 6 | R restart resumes the session in its own pane | `restart_resumes_the_session_in_its_own_pane_and_unsets_remain_on_exit` | tui/tests/resume.rs | - |
| 6 | No typed text is lost without asking (the m key rows are in `accounts switch hands a pane with the account mod to the mod (#1817)`) | `accounts switch restarts a pane's claude under the next open account (#1725)` | tests/run.sh | `a_hand_switch_asks_before_a_restart_that_could_lose_unsent_text` (tui/tests/hook.rs), `text_typed_after_the_question_leaves_the_pane_through_the_draft_gate` (tui/tests/resume.rs), the inline rows of tui/src/fleet.rs |
| 6 | The draft mark the switch reads is written | `register() starts the draft mark at the session start and hooks the edits` | mods/cockpit-events/tests/register.test.ts | the whole of mods/cockpit-events/tests/draft.test.ts |
| 6 | A switch without the account mod forgets the old session on the pane | none yet |  | - |
| 6 | R restart from the board key keeps the old session resumable and asks before typed text, seen from the outside | none yet: only the Rust tests in tui/tests/resume.rs |  | - |
| 6 | Which account Anthropic bills, and Claude Code's own guard against the account mod | none yet: outside cockpit |  | - |
| 7 | No state stays stuck when its claude is gone | `a sweep ends the state of a pane whose claude is gone (#2711)` | tests/run.sh | `a_pane_whose_claude_is_gone_loses_its_state_and_a_live_one_keeps_it` (tui/tests/poll_cut.rs), the inline rows of tui/src/panestate.rs, rows 2 to 6 of `state ranking: needs-input > error > running > done`, `the counts follow a moved window, a killed pane and a closed session (#222)` |
| 7 | A turn end never lands before its start | `a turn.start waits for its run, and the turn.complete line waits behind it` | mods/cockpit-events/tests/register.test.ts | - |
| 7 | Needs-you is never hidden: a Stop cannot demote a blocked pane | `needs-input outranks done` | tests/run.sh | `state ranking: needs-input > error > running > done` (error over needs-input, the same ranking rule) |
| 7 | Needs-you is never hidden: a fold never hides an urgent row | `a_fold_never_hides_an_urgent_row_and_never_opens_by_itself` | tui/tests/board.rs | `ten_agents_with_five_subagents_never_push_a_blocked_row_off` (tui/tests/board_subs.rs) |
| 7 | A Stop's state lands when its write is cut | `agent-state (#1450): a Stop's done write, cut on @panestate's own name, is sent again (#2719)` | tests/run.sh | - |
| 7 | An Esc on a permission prompt leaves needs-you until the next prompt | none yet: Claude Code fires no hook on that Esc |  | - |
| 8 | A hook fault returns, prints nothing, and never gives the blocking exit | `hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621)` | tests/run.sh | `no_outcome_exits_2` (tui/tests/hook.rs), the inline exit rows of tui/src/hook.rs |
| 8 | Notify's payload read ends by its deadline (stub, no server) | `notify's deadline covers the whole read, not each line` | tests/run.sh | `a_writer_that_never_ends_the_line_is_cut_at_the_wait` (tui/src/hook/input.rs, inline) |
| 8 | A Stop's payload read ends by its 10 s bound | `agent-state: a Stop with background subagents in flight is not done (#310)` | tests/run.sh | - (the sub-* verbs share the reader, and no other check that stays feeds a Stop) |
| 8 | A plugin panic is caught, and the others still write | `a_plugins_panic_is_traced_and_the_others_still_write` | tui/src/hook/dispatch.rs (inline) | - (the stubs in `hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621)` never reach the real catch) |
| 8 | The mod's turn hook does not wait for the push | `the hook does not wait for the push` | mods/cockpit-events/tests/register.test.ts | - |
| 8 | A whole hook run has a bound, a hook run ends while tmux is stopped, and the payload read of verbs other than notify and Stop is bounded | none yet: these go red today |  | - |
| 8 | How Claude Code treats a hook's exit code, output and timeout | none yet: outside cockpit |  | - |
| 9 | A layout save comes back whole | `tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5)` | tests/run.sh | `a_saved_layout_comes_back_into_a_fresh_server` (tui/tests/layout.rs) |
| 9 | A cut save writes nothing, and the good save stays | `a_save_whose_pane_listing_was_cut_at_each_read_writes_none_and_records_a_cut` | tui/tests/layout.rs | `a_save_whose_name_is_taken_is_refused_and_the_other_file_kept` (tui/src/layout.rs, inline), the rest of tui/tests/store.rs |
| 9 | A failed write (temp, sync, link) keeps the good save | none yet (#2889) |  | - |
| 10 | Uninstall removes only cockpit's entries | `install.sh --uninstall --hooks removes only cockpit's entries` | tests/run.sh | the repeat rows of `install.sh only ever touches its own links` |
| 10 | Install and uninstall touch only their own links | `install.sh only ever touches its own links` | tests/run.sh | - |
| 10 | Uninstall keeps the user's own statusLine | `install.sh --hooks sets cockpit's statusLine in a folder that has none, and keeps one there (#1813)` | tests/run.sh | - |
| 10 | A downloaded board binary is verified before use | `cockpit-tui: tui-fetch verifies before it installs, and never breaks a working binary` | tests/run.sh | `bootstrap.sh's tmux build and revdiff fetch rm -rf no dir mktemp did not make (#947)`, `bootstrap.sh --no-sudo builds tmux's libraries from source and calls no sudo (#189)` |
| 10 | The revdiff tarball is verified before use | `revdiff: the doctor grades it and bootstrap.sh fetches it, verified` | tests/run.sh | - |
| 10 | Bootstrap's three tmux build tarballs (tmux, libevent, ncurses) are verified before use | `bootstrap.sh's tmux build and revdiff fetch rm -rf no dir mktemp did not make (#947)` for tmux, `bootstrap.sh --no-sudo builds tmux's libraries from source and calls no sudo (#189)` for libevent and ncurses | tests/run.sh | - |
| 10 | The fetch sorts an rc below its release (`semver_ge`) | `cockpit-tui versions: an rc sorts below its release (semver_ge, #1747)` | tests/run.sh | - |
| 11 | Removing a worktree keeps a dirty tree, an unmerged branch and the main checkout | `worktree-create: EnterWorktree lands under ~/.cache/cockpit-wt/<name>, on a branch of that name` | tests/run.sh | - |
| 11 | A worktree with only an untracked file is kept, and ignored files such as .env go under a non-forced remove | none yet (#2888) |  | - |
| 11 | Claude Code removes the tree itself before the worktree hook | none yet: outside cockpit |  | - |
| 12 | The plugin bar walks no panes on redraw | `install.sh --check: one row per thing that can be wrong, exit on the worst` | tests/run.sh | - |
| 12 | A Rust tmux call gives up after its bound (the stand-in is killed) | `cockpit-tui --json: a tmux call that does not answer in 2 s ends the read (#2364)` | tests/run.sh | `a_tmux_silent_past_its_wait_is_killed_with_its_group` (tui/src/data.rs, inline) |
| 12 | The shell's bounded reads end by their bounds | `the bounded reads end by their bounds, and with no timeout on PATH run nothing and say so (#746, #2154)` | tests/run.sh | - |
| 12 | Shell tmux calls have a bound, and every key and menu returns while the server is stopped | none yet: these go red today |  | - |
| git | `gitsafe::command` scrubs the env: an inherited GIT_CONFIG_* runs nothing | `a_filter_from_config_parameters_inherited_never_runs` | tui/tests/gitsafe_env.rs | `an_fsmonitor_from_config_count_inherited_never_runs` (tui/tests/gitsafe_env.rs) |
| git | `gitsafe::git_write`: a write takes every safe flag | `a_write_takes_every_safe_flag_but_the_protocol_pins` | tui/src/data/gitsafe.rs (inline) | - |
| git | `gitsafe::tree_stat` never rewrites the index | `a_stat_dirty_file_never_makes_tree_stat_rewrite_the_index` | tui/tests/gitsafe_sub.rs | `a_stat_dirty_file_never_makes_git_rewrite_the_index` (tui/tests/panel_repo.rs), `a_split_index_repo_with_an_untracked_file_gets_no_shared_index_file` and the sparse rows (tui/tests/gitsafe_sub.rs) |
| git | `gitsafe::no_filters` and `filter_flags`: tree_stat runs no gitlink's own filter | `a_submodules_own_clean_filter_never_runs` | tui/tests/gitsafe_sub.rs | - |
| git | `gitsafe::nested_repo`: an added embedded repo's own filter never runs | `an_added_embedded_repos_own_clean_filter_never_runs` | tui/tests/gitsafe_sub.rs | - |
| git | `gitsafe::copy_index`: the index copy never writes through a link | `the_index_copy_never_writes_through_a_symlink` | tui/tests/gitsafe_sub.rs | `a_symlink_planted_at_a_predictable_name_is_never_written_through` (tui/tests/gitsafe_sub.rs) |
| git | `gitsafe::sweep_stale`: the sweep takes only what is old | `the_sweep_takes_only_what_is_old` | tui/tests/gitsafe_sub.rs | the other sweep rows of tui/tests/gitsafe_sub.rs |
| git | The panel repo block (capture.rs) runs no submodule filter | `a_submodules_own_clean_filter_never_runs` | tui/tests/panel_repo.rs | - |
| git | A switch runs no hook and no submodule filter | `the_switch_runs_no_hook` | tui/tests/branch.rs | `the_switch_blanks_the_repos_filter_driver` and `the_switch_runs_no_filter_driver_a_submodules_own_config_names` (tui/tests/branch.rs) |
| git | A config read that fails refuses the switch | `a_switch_whose_filter_config_read_fails_refuses_and_runs_no_filter` | tui/tests/branch_act_unread.rs | `a_repo_block_whose_config_read_fails_runs_no_filter` (tui/tests/panel_env.rs), `a_switch_whose_filter_config_read_hangs_refuses_and_starts_no_write` (tui/tests/branch_limit.rs) |
| git | An inherited GIT_DIR never switches another repo | `an_inherited_git_dir_or_its_kin_never_switches_another_repo` | tui/tests/branch_act_env.rs | `tree_diff: an inherited GIT_DIR or its kin never reviews another repo (#475)` |
| denied | The model call's deny list covers the credentials in home and in CLAUDE_CONFIG_DIR | `a_set_config_dir_denies_its_credentials_beside_homes` | tui/tests/panel_env.rs | `a_config_dir_no_rule_can_name_refuses_a_read_only_call` (tui/tests/panel_env.rs, the refusal branch), `a_ref_to_the_set_config_dirs_credentials_is_denied` (tui/tests/panel_env.rs, read_denied enforces nothing), `a_folder_that_only_looks_denied_is_not` (tui/tests/panel_read_denied.rs) |
| denied | Every read-only profile denies the secret paths | `every_read_only_profile_denies_the_secret_paths` | tui/tests/panel_request.rs | - |
| denied | `read_denied` refuses a file under a denied folder | `a_file_under_a_denied_folder_is_denied` | tui/tests/panel_read_denied.rs | - |
| denied | The explore root refuses home and above (`read_dir_ok`) | `read_dir_ok_refuses_a_link_to_home` | tui/tests/panel_request.rs | `home_and_the_folders_above_it_are_refused` (tui/tests/panel_explore.rs), tui/tests/panel_explore_home.rs, `no_claude_starts_on_a_secret_read_dir` (tui/tests/panel_explore_secret.rs, the same `read_dir_ok`) |
| denied | A link at the repo root reaches nothing outside it | `a_symlink_out_of_the_root_gets_no_answer` | tui/tests/panel_repo_root.rs | `a_dangling_link_out_of_the_root_gets_no_answer` (tui/tests/panel_repo_root.rs) |
| denied | core.worktree cannot widen the explore root | `a_core_worktree_into_a_parent_repo_cannot_widen_the_root` | tui/tests/panel_explore.rs | the three sibling core.worktree rows in tui/tests/panel_explore.rs |
| denied | An inherited GIT_DIR cannot move the explore root | `an_inherited_git_dir_cannot_move_the_root` | tui/tests/panel_explore_env.rs | `an_inherited_git_variable_never_moves_the_repo_block` (tui/tests/panel_env.rs) |
| guard | `store::own_leaf` and `own_dir` refuse a link, a file and an open folder | `own_dir_refuses_a_link_a_file_and_a_folder_others_can_enter` | tui/tests/store.rs | `a_put_refuses_a_store_folder_that_is_a_link` (tui/tests/store.rs), the inline flaw row of tui/src/store.rs, the open-to-others rows of tui/src/hook/apply.rs (#1921) |
| guard | `store::present_dir` and the remove and sweep in apply.rs never destroy a file that is not ours | `a_remove_takes_its_files_and_neither_it_nor_the_sweep_follows_a_link_to_the_folder` | tui/src/hook/apply.rs (inline) | `no_write_goes_through_a_link`, `a_replace_renames_over_a_link_and_leaves_no_temp` and `only_a_trace_file_past_1_mib_moves_to_dot_1` (tui/src/hook/apply.rs, inline) |
| guard | `store::create_file` never replaces a file or a dangling link | `create_file_links_a_new_0600_file_and_never_replaces_one` | tui/src/msg.rs (inline) | `create_file_names_the_path_it_failed_at` and `create_file_takes_back_a_new_file_whose_folder_it_cannot_sync` (tui/src/msg.rs, inline) |
| guard | `board::read_small` (the board, layout, restore and accounts readers) | `board_state_is_read_strictly` | tui/tests/board.rs | - |
| guard | A test run sits behind the guard | `this_run_is_behind_the_guard_where_one_was_asked_for` | tui/tests/claude_guard.rs | `a_plain_tmux_under_the_runner_reaches_no_server_of_the_callers` (tui/tests/claude_guard.rs), the three tests of tui/tests/readonly.rs |
| guard | The product refuses a plain tmux bound for the caller's server | `the_product_refuses_a_plain_tmux_bound_for_the_callers_server` | tui/tests/tmux_reach.rs | `push_and_the_tile_previews_send_the_callers_server_nothing` (tui/tests/tmux_reach.rs), `tmux_on_an_empty_argv_spawns_nothing`, `split_tmux_argv_blank_names_no_program` and `a_refused_call_is_unreachable_and_runs_nothing` (tui/src/data.rs, inline) |
| guard | The test fixtures' guard rows | none yet |  | - |
| lost work | Accounts login deletes only a folder its add made | `accounts_login_removes_only_a_folder_this_add_made` | tui/tests/hook.rs | `accounts_login_removes_the_folder_a_login_did_not_finish` (tui/tests/hook.rs) |
| calculation | A compare that tmux cuts never clears a changed basket (`basket_clear`) | `basket_clear (#736): a compare that tmux cuts never clears a changed basket` | tests/run.sh | - |
| calculation | A Rust calculation | none yet: none is kept as critical |  | - |
| mod | The send tool (a stored message, a notice by session id) and the wake limit of 3 | none yet: its tests go |  | - |
| names | The name rules: the transcript `find()` session id, `under()`, the hook's `plain_id`, the agents' `ok_session` | none yet |  | - |

| Flow | Check | Where | Repeats that go |
|---|---|---|---|
| states | `agent-state: recorded hook payloads walk the state by event table (#1566)` | tests/run.sh | `the_board_reads_what_the_sub_verbs_write` (tui/tests/hook.rs), `the_transcript_lifecycle_drives_state_when_the_hooks_are_silent` (tui/tests/data.rs), `turn.complete aborted emits exactly one turn.end outcome aborted` (mods/cockpit-events/tests/register.test.ts) |
| board | `cockpit-board: the return trip lands on the same pane, and a ✕ note stays` | tests/run.sh | `board_goldens` (tui/tests/board.rs) |
| review | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh | - |
| panel | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | tests/run.sh | `write_sends_the_draft_the_type_and_the_question_budget` and `a_result_inserts_sends_after_a_confirm_or_goes_back_to_compose` (tui/tests/panel_ui.rs) |
| sessions | `tm sessions picker: switch, create, kill, rename and --needs from a login shell (#245)` | tests/run.sh | `enter_switches_to_the_selected_session_by_id` (tui/tests/sessions.rs) |
| branches | `tmux-branch (#246): the popup's keys switch, track, create and refuse` | tests/run.sh | `act_switch_checks_out_the_local_branch_and_returns_gits_line` (tui/tests/branch.rs) |
| layouts | `tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5)` | tests/run.sh | - (the same check as claim 9's layout save) |
| accounts | `accounts switch hands a pane with the account mod to the mod (#1817)` | tests/run.sh | the repeats named for claim 6's switch through the account mod |
| install (merge, a foreign hook kept, a killed write, a dangling link, a race) | `install.sh --hooks merges additively` | tests/run.sh | - |

These sites have a link, FIFO or foreign-file guard of their own. They are
listed here and not tested, and the tests that went with them are deleted.

- The hook's trace writes in `tui/src/hook/apply.rs` and `data::roll`: an O_NOFOLLOW open, a new file then a rename, and a rename to .1.
- `read_capped` in `tui/src/data/agents.rs`: it checks the path's metadata, then opens it by path without O_NOFOLLOW.
- `fresh` and `read_small` in `tui/src/panel/action.rs`: copies of `board::read_small` and of the `fresh` in sessions.rs, which AGENTS.md check 4 forbids.
- `fresh` in `tui/src/sessions.rs`: a new file opened with O_NOFOLLOW.
- `write_state` in `tui/src/board.rs`: a new file opened with O_NOFOLLOW, then a rename over the old one. Its read side keeps `board_state_is_read_strictly`.
- `read_stored` in `tui/src/msg.rs`: an O_NOFOLLOW and O_NONBLOCK open.
- The rules file read in `tui/src/ask/rules.rs`: an O_NOFOLLOW and O_NONBLOCK open, then an owner and 0600 check.
- The lock and `read_entry` in `tui/src/store.rs`: copies inside the store that no caller outside it reaches.
- The wake FIFO in `tui/src/push.rs`: file-type checks and an O_NOFOLLOW and O_NONBLOCK open.
- `small_file` in `tui/src/data/activein.rs`: a .git that is a FIFO or a device is no repo.
- `tui/src/mdview.rs`: an is_file check, then an O_NONBLOCK open without O_NOFOLLOW.
- The subagent readers in `tui/src/data/subagents.rs`: an is_file check that follows links.
- `tui/src/hook/plugins/review_gate.rs`: an is_file check on the link itself, then a read by path.
- `tui/src/layout/restore.rs`: its own metadata check before `board::read_small`.
- `copy_index`, the sweep and the scratch write in `tui/src/data/gitsafe.rs`: a new 0600 file and a check of the link itself.
- `tui/src/panel/changes.rs` and `tui/src/panel/request.rs`: a new 0600 temp file after `own_leaf`.
- The token file in `tui/src/fleet/accounts_token.rs`: its own file-kind check.
- `made_number` and `made_mark` in `tui/src/data/accounts.rs`: a folder and dev:ino check before the folder is removed. The lost-work row above keeps its test.
- The trust read in `tui/src/data/accounts/trust.rs`: a mode read of the link itself.
- `under` in `tui/src/data/transcript.rs`: an is_file check that follows a link at the path.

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
