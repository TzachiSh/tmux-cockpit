# Claims, flows and their checks

This page holds the table of checks: each part of a claim in AGENTS.md,
"What must always hold", and each main user flow, with the test that guards
it. docs/contributing/testing.md says how the suite runs.

This table lists every part of each claim in AGENTS.md, "What must always
hold", and each main user flow, with its one check and where that check is.
A check in the table guards the list, main flows included. A test in the
table stays, and a flaky one is fixed. Any other test is deleted.
"none yet" means the part has no check today.

A check is a `tests/run.sh` block, named by its title, a cargo test in a
file under `tui/tests`, a unit test inside a source file (marked inline), or
a test of the `cockpit-events` mod that `claude plugin test` runs.

| Claim | Part | Check | Where |
|---|---|---|---|
| 1 | Claude Code's prompt holds a bracketed paste unsent, and Claude Code acts on the Stop's additionalContext | none yet: stand-ins only, a real Claude Code proves it |  |
| 1 | An idle pane gets the review typed, not submitted | `tmux-review --deliver: the composed review lands typed-but-unsent` | tests/run.sh |
| 1 | Review text reaches only an agent pane (the early guards) | `tmux-review --deliver: guards refuse before anything is pasted` | tests/run.sh |
| 1 | Review text reaches only its own pane: two deliveries at once do not cross | `tmux-review --deliver: concurrent deliveries do not cross-wire panes` | tests/run.sh |
| 1 | A review reaches only its own server's pane, though another server has a pane of that number, at the same time or after a restart | `tmux-review: two servers with a pane of one number keep their reviews apart (#3357)` | tests/run.sh |
| 1 | Words typed on the board and not sent reach only the agent the box names, and after tmux restarts only the pane that runs their conversation, which the board names until then | `cockpit-board: a message goes from the agent's screen to the agent it names, and is never lost` | tests/run.sh |
| 1 | Review text reaches only its own pane: a pane that stopped being an agent, or reached needs-input, gets nothing at paste time | `tmux-review --deliver: the paste is gated atomically, so a pane that stopped being an agent never gets it` | tests/run.sh |
| 1 | Panel text reaches only its own pane, and Put in pane submits nothing when Enter is pressed again or held | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | tests/run.sh |
| 1 | Send now submits no words that somebody else typed in Claude's box | `Send now sends nothing while words are typed in Claude's box, until a yes, and a suggestion there is no such words` | tests/run.sh, the cockpit-panel block |
| 1 | An answer from the board reaches its own ask, a finished plan too, one for an older ask is not sent, and an Enter on a question with no answer lit gives none | `a_board_answer_reaches_its_own_ask_and_a_stale_one_does_not` | tui/tests/ask.rs |
| 1 | A message from the board goes once and only to the agent it names, and its words are kept when that agent's pane closes | `a message goes once, to the agent the box names, also when the board closes right after the Enter, and its keys are text` | tests/run.sh |
| 1 | Words put in a pane run nothing, also with a line end after them | `#3215: words with a line end after them go into a shell that brackets no paste, and are not run` | tests/run.sh, the cockpit-panel block |
| 1 | A busy pane gets nothing pasted, and its review is queued | `tmux-review: a delivery into a busy pane still archives the comment store` | tests/run.sh |
| 1 | Another agent in front of a stopped claude gets its own review, and the claude's stays queued | `#2976: codex in front of a claude stopped mid-turn gets the review, and the claude's own stays queued` | tests/run.sh |
| 1 | A bare name means the sender's own project, `project/Name` another one, and an unclear name reaches nobody | `each of two projects has a pane of one name: a bare name reaches the sender's own project's, project/Name the other's, a name of one other project alone reaches it and says so, and an unclear one lists the choices` | tests/run.sh |
| 1 | A queued review is handed over once, at the next Stop | `review-gate plugin: a queued review is the Stop's whole additionalContext` | tests/run.sh |
| 1 | Each delivered batch stays in delivered.md until the next approve | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh |
| 1 | A review comment goes only by the human's own answer or a delivery, also when its lines have no changes any more or the terminal closes during the review, opened from the board too, and then no process stays | `tmux-review: a kept comment goes only by the human's own answer or a delivery (#3363)` | tests/run.sh |
| 1 | A delivery cut on the older review's queue mark is handed over once | `a review delivery cut on the older review's queue mark delivers once, never handed over twice (#2774)` | tests/run.sh |
| 1 | A delivery that tmux gives no clear answer to says it cannot tell, exits 1 and keeps the queued review | `#2774: a check whose o: answer keeps its end but loses the mark at each read says it cannot tell, exits 1 and keeps the queued review` | tests/run.sh, the #2774 delivery cut block |
| 1 | A review is delivered once, though tmux loses the delivery's first start | `#2954: a delivery whose first start tmux loses still comes, once` | tests/run.sh |
| 1 | A cut in the test that picks paste or queue never pastes into a pane that waits for an answer | `#2948: a cut in the test never pastes into a pane that waits for an answer, nor queues for an idle one` | tests/run.sh, the #2774 delivery cut block |
| 1 | Several lines for a pane in copy mode run nothing, a send there presses its one Enter, and with `synchronize-panes` on neither reaches the pane beside it | `#3229: two lines for a pane in copy mode come as one paste, with one Enter for Send now and none for Put in pane, and nothing reaches a synchronized pane` | tests/run.sh, the cockpit-panel block |
| 1 | A question of Claude gets the panel's text and no Enter, also when the text changes what is on the screen | `#3218: Send now while Claude asks something puts the text in with no Enter, and a buffer keeps it` | tests/run.sh, the cockpit-panel block |
| 1 | A menu in a pane that brackets no paste gets no text and no Enter | `#3198: Send now on a menu that opened since pastes nothing, and a yes twice then pastes with no Enter` | tests/run.sh, the cockpit-panel block |
| 1 | A menu that opens between the panel's paste and its Enter gets no Enter | `#3198: a menu that opens between the paste and the Enter gets no Enter, and a buffer keeps the text` | tests/run.sh, the cockpit-panel block |
| 1 | A panel send to a pane with a shell in front of its claude asks twice, and the first yes sends nothing | `#2875: a shell in front asks twice: the first yes sends nothing, the second sends` | tests/run.sh, the cockpit-panel block |
| 2 | Kill hits only the chosen pane, checked at the kill | `cockpit-board: kill %N re-checks the pane's window id and kills only that pane (#301)` | tests/run.sh |
| 2 | A question that ends while you type an answer, also after an Enter sent it, keeps the keys, so no letter opens the kill question or says yes to it | `a_question_that_ends_under_the_typing_keeps_the_keys_until_esc` | tui/tests/ask.rs |
| 2 | The x key's confirm writes the pane and window id the kill re-checks | `cockpit-board: x asks first, y writes kill %N and its pane and window ids as .expect` | tests/run.sh |
| 2 | A kill's question, the board's, the sessions popup's and the menu's, names or counts every agent it ends, and a yes to an old question asks again; the menu's kill goes to the pane it was asked about, and a click on a floating pane's `[x]` to that pane, at once for an idle shell; a tap on `[u]` leaves the same pane active | `cockpit-board: x asks first, y writes kill %N and its pane and window ids as .expect` | tests/run.sh |
| 2 | Where a popup is a pane of a window (tmux 3.9), a client that leaves ends only its own popup, checked at the kill | `the popup of a client that left ends, and no other pane` | tests/run.sh, the x asks first block. Skipped on tmux 3.8, where a popup ends with its client |
| 2 | A close of the pane in front ends the open panel, not the pane it is for | `#3062: a close of the pane in front ends the panel, not the pane it is for` | tests/run.sh, the block of a closed panel's draft |
| 2 | A session kill re-checks the id and the name at that moment | `tm sessions picker: tm re-checks the id and the name before it acts (#245)` | tests/run.sh |
| 2 | Only the yes of a session kill's question kills, no digit, letter or second `^X`; a changed answer asks again; and a window too small to show the question calls the kill off | `only_the_yes_of_a_kill_question_kills` | tui/src/sessions.rs |
| 2 | A session kill stops when tmux cuts the read of the session tm runs in | `#2840: a cut read of the session tm runs in kills nothing, and tm says so` | tests/run.sh, the tm re-checks block |
| 2 | Restart hits only the chosen pane, for a single pane's R (the R session block holds a session's R) | `a_restart_leaves_a_pane_that_runs_another_claude_than_when_the_key_was_pressed` | tui/tests/resume.rs |
| 2 | With two claudes in one shell, a restart leaves the pane when the hooks named the one behind, and while that one is there, and resumes the session of the one in front once it is alone | `with_two_claudes_in_one_shell_a_restart_waits_until_the_one_in_front_is_named_and_alone` | tui/tests/resume.rs |
| 2 | A reused published pid is never signalled | `agent-view: a stale poller pid that names another process is not trusted, and only a pid checked at the kill is signalled (#174, #1213)` | tests/run.sh |
| 2 | A sweep never signals a stale poller pid | `poller: a sweep takes back a dead dir slot no pane holds, and signals nothing (#194)` | tests/run.sh |
| 2 | A kill with no .expect, an empty one or a link refuses, and the pane lives | `kill %N with no .expect, an empty one or a link refuses, and the pane lives` | tests/run.sh, the kill %N block |
| 2 | R for a session restarts the idle claudes, each on its own session, and leaves the busy and the typed one | `R for a session restarts its idle claudes, and leaves a busy one and one with typed text (#2671)` | tests/run.sh |
| 2 | A restart after a yes to losing text skips the in-call gate, and a background command can start between the read and the restart | none yet: the limit is stated, not tested |  |
| 3 | A review never writes the agent's index | `tree_diff never writes the agent's index` | tests/run.sh |
| 3 | A review runs nothing the repo configures | `repo git config cannot run commands through a review` | tests/run.sh |
| 3 | A hook the repo's config names (git 2.54 on) does not run through a review | `repo git config cannot run commands through a review` (its #2895 rows skip on a git before 2.54) | tests/run.sh |
| 3 | A filter driver named with = is refused | `git.sh refusal is shown by tmux-review (#330)` | tests/run.sh |
| 3 | A switch refuses a repo whose filter driver or hook name holds = or is not UTF-8 | `a_filter_driver_named_with_an_equals_sign_or_not_utf8_refuses_the_switch` | tui/tests/branch.rs |
| 3 | A review leaves the files, the index and the branches alone, and approve adds no ref but its own | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh |
| 3 | Approve writes only objects and its checkpoint ref, never the real index | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh |
| 3 | Approve runs no gitlink filter, and a raced link keeps the victim | `tmux-review: approve keeps out of every gitlink, in a private temp dir (#441)` | tests/run.sh |
| 3 | The board's own git reads run nothing the repo configures, config hooks (git 2.54 on) included (also the git guard function `gitsafe::command`) | `planted_git_config_never_runs` | tui/tests/data.rs |
| 3 | revdiff 1.13.0 runs nothing the repo configures (fsmonitor, textconv, filters, the post-index-change hook) | `repo git config cannot run commands through a review` (its revdiff rows skip in CI, which installs no revdiff) | tests/run.sh |
| 3 | A partial clone's lazy fetch runs no planted remote config through git.sh | `a partial clone's lazy fetch cannot run the repo's planted remote config through git.sh's git (#217)` | tests/run.sh |
| 3 | A failed filter-config read in git.sh starts no git that could run a filter, and refuses | `git.sh on a failed filter-config read runs no filter and refuses (#2538)` | tests/run.sh |
| 3 | An inherited GIT_DIR never makes a review read another repo | `tree_diff: an inherited GIT_DIR never reviews another repo (#475)` | tests/run.sh |
| 3 | A filter driver whose name is not UTF-8 refuses the repo, and a review of it runs nothing | `#2887: a repo whose filter driver name is not UTF-8 is refused: exit 125` | tests/run.sh, the repo-config block (skips in CI, which installs no revdiff) |
| 3 | A diff never asks a submodule for its status | `git.sh: a diff never asks a submodule for its status, so one that hangs holds nothing (#2887)` | tests/run.sh |
| 4 | A name or path never runs as a tmux format (shell `fesc`) | `a name, path or error line never runs as a tmux format (#289)` | tests/run.sh |
| 4 | A folder name never runs through a shell in the status job (since tmux 3.8, `#{q:}` escapes newline and tab too) | `a directory name can no longer run code through the status job` | tests/run.sh |
| 4 | A folder name never runs as tmux commands through the menu | `the menu is not a way for a directory name to run tmux commands` | tests/run.sh |
| 4 | A setting's key that tmux would read as an option or a format is refused, and runs nowhere | `a key that tmux would read as a format is refused by an import, set, the load and the check, and runs nowhere` | tests/run.sh, the #3129 block |
| 4 | A clicked file name with a quote reaches the editor's command as data | `tmux-open-path: the editor command survives odd filenames` | tests/run.sh |
| 4 | A plugin folder's name is data where a shell reads it | `the board binary starts from a plugin under a folder holding = and a quote (#1808)` | tests/run.sh |
| 4 | `whole` in data.rs, `semi_esc` and `branch::fesc` (tmux command text written in Rust) | `a_session_window_and_folder_that_end_in_a_semicolon_come_back` | tui/tests/layout.rs |
| 4 | `sh_quote` (shell text written in Rust) | `a_json_value_comes_back_as_typed_and_no_output_shows_it` | tui/tests/layout.rs |
| 4 | `start_cmd`, the poller's start line | `the_start_quotes_the_path_and_the_dir_for_sh_and_doubles_each_hash` | tui/src/poll.rs (inline) |
| 4 | The draft gate's if-shell command text | `the_draft_gate_runs_the_restart_on_a_whole_0_alone` | tui/src/data.rs (inline) |
| 4 | A hostile session id is never run by the resume command | `the_command_resumes_a_session_id_and_nothing_else` | tui/src/resume.rs (inline) |
| 4 | The review popup title shows a # as written | `tmux-review --request: the popup title shows a # in the repo path as written, and runs nothing (#329)` | tests/run.sh, the #289 format block |
| 4 | A name in the delivery notice runs nothing | `tmux-review --deliver: the notice shows a hostile agent name as written, and nothing in it runs` | tests/run.sh, the concurrent deliveries block |
| 4 | A name typed into Rename window or Name this pane, and its message, runs nothing | `a name typed into Rename window or Name this pane shows as written, and neither it nor its message runs anything (#1096)` | tests/run.sh, the #289 format block |
| 4 | A name typed into tm's new or rename runs nothing | `a name typed into tm's new or rename is kept as it is and runs nothing` | tests/run.sh, the tm re-checks block |
| 4 | A session name in the move menu is data | `the move menu lists a session named #(touch ...) as written, and opening it runs nothing` | tests/run.sh, the menu block |
| 4 | A clicked file name runs nothing as a tmux format, on a real server | `tmux-open-path: a clicked file name is never run as a tmux format (#289)` | tests/run.sh |
| 4 | A .md file name holding #(...) runs nothing through the viewer's popup title or code's run-shell | `a clicked .md whose name holds #(...) runs nothing from the viewer's popup title or code's run-shell` | tests/run.sh, the clicked file name block |
| 4 | The repo path of the review's d delivery runs nothing through run-shell | `tmux-review: the rc 20 --deliver run-shell passes a # in the repo path through literally (#329)` | tests/run.sh |
| 4 | Text from a pane cannot pose as one of cockpit's own sections: a closing tag and a quote come out escaped | `a_key_glued_or_cut_by_a_direction_control_is_hidden_in_every_redacted_section` | tui/tests/panel_envelope_sanitize.rs |
| 5 | Redaction on the envelope road, both passes: a key glued to a word by a direction control, or with one inside it, in each redacted section | `a_key_glued_or_cut_by_a_direction_control_is_hidden_in_every_redacted_section` | tui/tests/panel_envelope_sanitize.rs |
| 5 | The redaction patterns: a token shape is the secret itself, and a password that only its place tells, in an address or behind a program's flag, goes without the name and the host, in a command broken into rows too | `each_token_shape_is_hidden` | tui/tests/panel_core.rs |
| 5 | The redaction patterns: a private key block (PEM has its own matcher) | `a_private_key_block_goes_whole_even_when_cut_off` | tui/tests/panel_core.rs |
| 5 | The redaction patterns: a named secret keeps its name and loses its value (password:, Bearer, API-KEY =, token=) | `a_named_secret_keeps_its_name` | tui/tests/panel_core.rs |
| 5 | The redaction patterns: a _-joined, camelCase or quoted secret name has its value hidden | `a_quoted_or_camelcase_secret_name_has_its_value_hidden` | tui/tests/panel_core.rs |
| 5 | Redaction on the ask road (`load_in` in ask.rs, kept in the panel's state) | `a_key_at_the_cut_is_hidden_whole` | tui/tests/panel_ask.rs |
| 5 | Redaction on the template road: the call for "Reuse it" gets no secret, only words the text holds become places, and its changes and the places picked by hand come back after the panel ends | `a_text_is_made_reusable_with_its_secrets_hidden` | tui/tests/panel_request.rs |
| 5 | Redaction on the board's and the info screen's road: what an agent does and runs in the background, said and was asked | `an_agents_words_hold_no_secret` | tui/src/data/words.rs (inline) |
| 5 | A hidden ask keeps no secret | `a_hidden_ask_keeps_no_secret` | tui/tests/panel_ask.rs |
| 5 | Redaction on the road of a repair's preview: a secret in the user's own hooks and status line, after a line break, in quotes, by its key and by the flag before it | `a_secret_in_a_shown_change_is_hidden` | tui/src/settings/claude.rs |
| 5 | Redaction on the commit subject road (`clean` in changes.rs) | `a_secret_in_a_commit_subject_is_sent_hidden_and_counted` | tui/tests/panel_changes_wired.rs |
| 5 | Redaction on the changes road: folder names come out redacted on one line | `folder_names_come_out_redacted_on_one_line` | tui/tests/panel_changes.rs |
| 5 | Redaction on the wrapper env note written to disk | `layout save: a claude that a wrapper started is saved by the first agent in its pane's tree (#2169)` | tests/run.sh |
| 5 | Each secret shape (token shapes, PEM, secret names) on each road | none yet: each shape is checked at the shared redaction function by the pattern rows above, and each road by sk-ant, ghp and password= only |  |
| 5 | The explore root refuses home and the folders above it (`read_dir_ok`) | `read_dir_ok_refuses_each_class` | tui/tests/panel_request.rs |
| 5 | The explore root refuses a link to home | `read_dir_ok_refuses_a_link_to_home` | tui/tests/panel_request.rs |
| 5 | The explore root refuses a folder with a secret name | `no_claude_starts_on_a_secret_read_dir` | tui/tests/panel_explore_secret.rs |
| 5 | Files read in explore mode skip redaction | none yet: the limit is stated, not tested |  |
| 5 | A setup token is never printed | `accounts token keeps a piped setup-token and prints none of it (#1817)` | tests/run.sh |
| 5 | The token is read with echo off and the terminal put back | `on_a_terminal_the_token_is_read_with_echo_off_and_the_settings_put_back` | tui/tests/accounts_token.rs |
| 5 | No prompt, tool or fault text reaches a trace line | `no_prompt_or_tool_content_reaches_a_line` | tui/src/hook/trace.rs (inline) |
| 5 | The account mod hands on no token | `no token is in anything the mod hands on` | mods/cockpit-events/tests/account.test.ts |
| 5 | The billed token never goes to another host | `a model request to another host is refused with the host, masked, and nothing is sent` | mods/cockpit-events/tests/account.test.ts |
| 5 | The panel's model call cannot edit | `every_read_only_profile_denies_the_writers` | tui/tests/panel_request.rs |
| 5 | The read-only call loads no repo settings: hooks off, cwd outside the repo | `the_read_only_profile_reads_and_never_writes` | tui/tests/panel_request.rs |
| 5 | The panel's model call cannot run commands | `no_read_only_argv_offers_bash_and_every_one_denies_it` | tui/tests/panel_request.rs |
| 5 | The default text call has an empty tool list | `the_text_profile_is_todays_argv` | tui/tests/panel_request.rs |
| 5 | Add account's window clears a kept setup-token from its screen, history and buffers | `Add account's window clears a kept setup-token from its screen, history and buffers (#1817)` | tests/run.sh |
| 5 | `--tools ""` and the deny list really stop an edit or a command | none yet: the argv checks above only, a real Claude Code proves it |  |
| 6 | A pane shows the account it bills | `accounts switch, cut on its bill file's name, holds what it says (#2774)` | tests/run.sh |
| 6 | The board names the account that pays, and never a wrong one | `the_list_names_each_agents_account` | tui/tests/data.rs |
| 6 | A billed pane's request goes out on the billed token | `a model request goes out on the billed token` | mods/cockpit-events/tests/account.test.ts |
| 6 | A bill that cannot be set up sends nothing on the login | `a hook that fails before the send refuses the request, and nothing goes on the login` | mods/cockpit-events/tests/account.test.ts |
| 6 | A switch through the account mod loses no session | `accounts switch hands a pane with the account mod to the mod (#1817)` | tests/run.sh |
| 6 | A claude back in front after another one in its shell gets its loaded mark again, so its switch loses no session | `a loaded mark that was lost is written again at a model request, by the claude the hooks named alone` | mods/cockpit-events/tests/account.test.ts |
| 6 | A new claude after a crash drops the old bill | `a_session_start_of_another_claude_drops_the_bill_and_writes_its_claude` | tui/src/hook/session.rs (inline) |
| 6 | Each session start writes the config folder with the session's id, a fork's too | `each_session_start_writes_the_config_folder` | tui/src/hook/plugins/pane_state.rs (inline) |
| 6 | A billed account's limits are not filed under the login | `#3254: a billed account's limits are not filed under the login, also once the bill is dropped and after a /clear` | tests/run.sh |
| 6 | R on a billed pane bills it to the same account again, and leaves one whose token file the mod would refuse | `a_restart_bills_the_pane_to_the_account_it_billed_before` | tui/tests/resume.rs |
| 6 | R restart resumes the session in its own pane | `restart_resumes_the_session_in_its_own_pane_and_unsets_remain_on_exit` | tui/tests/resume.rs |
| 6 | A late hook of the claude R ended changes nothing on the pane (#3070) | `a_late_end_of_the_claude_a_restart_ended_leaves_the_new_claudes_pane` | tui/tests/resume.rs |
| 6 | Nor does a late hook or account mark of the claude a switch ended (#3070) | `#3070: a late SessionEnd of the claude a switch ended leaves the new claude's pane` | tests/run.sh |
| 6 | No typed text is lost without asking (the m key rows are in `accounts switch hands a pane with the account mod to the mod (#1817)`) | `accounts switch restarts a pane's claude under the next open account (#1725)` | tests/run.sh |
| 6 | A yes to m's question restarts only the claude the question was about | `#2986: a yes to m's question leaves a claude that came after the question` | tests/run.sh |
| 6 | A killed claude's empty prompt box is not taken for that of the claude back in front | `#2983: a hand switch does not take the empty box of a killed claude for that of the one in front` | tests/run.sh |
| 6 | A claude that a launcher named claude started is switched through the mod | `#2984: a switch of a claude behind a launcher named claude goes through the mod` | tests/run.sh |
| 6 | Text typed after the question leaves the pane through the draft gate | `text_typed_after_the_question_leaves_the_pane_through_the_draft_gate` | tui/tests/resume.rs |
| 6 | A yes to what a resume drops is no yes to typed text | `a_yes_to_what_a_resume_drops_is_no_yes_to_typed_text` | tui/tests/resume.rs |
| 6 | The draft mark the switch reads is written | `register() starts the draft mark at the session start and hooks the edits` | mods/cockpit-events/tests/register.test.ts |
| 6 | Account-mod held marks the mod held and unsets the pane's bill | `agent-state account-mod held marks the mod held and unsets the pane's bill (#2331)` | tests/run.sh |
| 6 | R for a session restarts the idle claudes, each on its own session, and leaves the busy and the typed one | `R for a session restarts its idle claudes, and leaves a busy one and one with typed text (#2671)` | tests/run.sh |
| 6 | A switch without the account mod resumes the conversation under the new account's name, or asks, and auto mode leaves the pane | `the switch resumes the pane's session under 3, in its folder, with no login variable, and the pane names 3 (#1725, #2902)`, `#2902: a hand switch that would lose the conversation asks first`, `#2902: auto mode leaves a pane whose conversation a restart would lose, and logs why` | tests/run.sh |
| 6 | A single pane's R restart from the board keeps the old session resumable and asks before typed text, seen from the outside | none yet: the R session block holds a session's R, and a single pane's R has only the Rust tests in tui/tests/resume.rs |  |
| 6 | Which account Anthropic bills, and Claude Code's own guard against the account mod | none yet: outside cockpit |  |
| 6 | A second restore does not resume a conversation that already runs | `a_second_restore_finds_a_claude_its_hook_has_not_marked_by_its_resume_flag` | tui/tests/layout.rs |
| 6 | Auto mode switches an idle pane once, though tmux loses the first start | `#2952: an account's closing switch whose first start tmux loses still restarts the idle pane, once` | tests/run.sh |
| 6 | Auto mode leaves a closed account at a turn's end, once, though tmux loses the first start | `#2955: a turn's end whose first start of auto mode tmux loses still restarts the pane on a closed account, once` | tests/run.sh |
| 6 | Auto mode leaves a billed account at its plan limit, and keeps the session | `#3089: auto mode moves a pane off the account whose plan limit the mod saw, and keeps its claude` | tests/run.sh |
| 6 | A token of another account than the pane's is refused after its first answer | `a token of another account is refused after its first answer (#3088)` | mods/cockpit-events/tests/account.test.ts |
| 6 | A right token stays, and a new login in its account's folder asks again whose it is | `a token whose account is right is asked about once, and again after a new login (#3088)` | mods/cockpit-events/tests/account.test.ts |
| 6 | Whose token it is goes by the organization, and a value that cannot be compared refuses nothing and is logged | `#3088: a token of another account is refused by its organization` | tests/run.sh |
| 6 | A billed account's plan limit closes it, and a short throttle does not | `a plan limit closes the account until its retry-after` | mods/cockpit-events/tests/account.test.ts |
| 6 | The draft mark's `auto` and `retry` requests start auto mode only on a pane whose turn is over, and `retry` only on its own claude's spent mark | none yet |  |
| 6 | Auto mode restarts no claude whose turn ended in an error, as its background work may still run | `#2838: auto mode restarts no claude whose turn ended in an error, and marks the pane spent` | tests/run.sh |
| 6 | A folder with accents finds its session | none yet |  |
| 7 | No state stays stuck when its claude is gone, and a claude that waits behind a shell counts | `a sweep ends the state of a pane whose claude is gone (#2711)` | tests/run.sh |
| 7 | A turn end never lands before its start | `a turn.start waits for its run, and the turn.complete line waits behind it` | mods/cockpit-events/tests/register.test.ts |
| 7 | Waiting for you is never hidden: a Stop cannot demote a blocked pane | `needs-input outranks done` | tests/run.sh |
| 7 | Waiting for you is never hidden: the bar of each session of a group says that an agent waits elsewhere | `#3097: each session of a group says that an agent waits elsewhere` | tests/run.sh |
| 7 | Waiting for you is never hidden: a tab row that tmux cuts says that an agent past the cut waits | `#3101: where tmux cuts the tab row, its sign says` | tests/run.sh |
| 7 | Waiting for you is never hidden: an agent that moves into another window shows it there, and not in the window it left | `an agent that waits for you takes its sign along into another window` | tests/run.sh |
| 7 | Waiting for you is never hidden: an agent you go to is not covered by its open panel | `#3062: an open panel is in view only while it is the active pane` | tests/run.sh, the block of the board's and the menu's kill |
| 7 | Waiting for you is never hidden: who waits is on top when the board opens, then who failed and whose empty circle blinks, one that starts to wait never stays under the done line, and while the board is open no row moves and a digit stays with its agent, on the tiles and on the rows over the done line; one with all its agents done and hidden stays open and has none for a key | `who_waits_is_on_top_and_no_row_moves` | tui/tests/board.rs |
| 7 | Which of two agents waits is always plain: two of one name in one session and different projects never look the same in the list, however narrow it is and however alike their names and projects are | `two_agents_of_one_name_never_look_the_same` | tui/tests/board.rs |
| 7 | A claude stopped behind codex keeps its question, by name, and lends codex no state, text or session, and one in a sandbox keeps its own | `a_claude_behind_codex_lends_it_no_state_and_its_question_stays` | tui/tests/data.rs |
| 7 | The bar and the board tell by one rule whose state a pane holds | `the_format_and_the_board_agree_on_whose_state_a_pane_holds` | tui/tests/resume.rs |
| 7 | A Stop's state lands when its write is cut | `agent-state (#1450): a Stop's done write, cut on @panestate's own name, is sent again (#2719)` | tests/run.sh |
| 7 | A pane reads running only while its own turn runs, `behind` while something still runs after it, and done with only a watched page left. A subagent's late call changes nothing, one that ended is never taken for an idle teammate at work, a teammate whose turn failed no longer counts, and after Esc a shell that lives on still counts | `agent-state: recorded hook payloads walk the state by event table (#1566)` | tests/run.sh |
| 7 | With two asks open at once, a question and a subagent's permission in either order, the pane waits until the last one is over and shows the oldest: also when one was refused, another call of the same tool ended, its agent was killed, or Esc ended it before or after its batch. The notice about an ask changes neither its name nor the count. An ask whose agent no Stop lists stays | `agent-state: recorded hook payloads walk the state by event table (#1566)` | tests/run.sh |
| 7 | A task of any kind whose end the transcript holds does not count as running, after Esc and on the board, and a subagent that got more work since does | `the_tasks_that_ended_since_a_turn_began_are_read_back` | tui/src/data/transcript.rs |
| 7 | The circle in a drawn tab, in the border and on the board is half and then empty by how long ago the turn ended or newer work began, however old the rest of it is, and in a tab by the agent that is quiet longest | `a circle is half 3 hours after the turn and empty after 5, in the tab, the border and on the board` | tests/run.sh |
| 7 | The board's circle blinks until someone opens the pane, again at 5 hours | `a_circle_is_half_from_3_hours_and_empty_from_5` | cargo |
| 7 | A record of background work that is full keeps the newest, and an old task never comes back as new | `a_full_record_keeps_the_newest_tasks_and_an_old_one_never_comes_back_as_new` | tui/src/hook/subs.rs |
| 7 | A job in front of a claude that ended is not judged quiet by that claude's transcript | `a job in front of an ended claude is not quiet by the old transcript` | tests/run.sh |
| 7 | A turn with nothing new for 12 minutes reads quiet, also while Claude Code writes rows of its own to the transcript | `a_turn_stays_quiet_while_only_records_are_written` | tui/src/poll/tick.rs |
| 7 | A pane does not stay in `behind` after its background shells were stopped in /tasks | none yet |  |
| 7 | A prompt that no person typed is told from one that has no frame | `each_frame_of_a_prompt_names_who_began_the_turn` | tui/src/hook/event.rs (inline) |
| 8 | A hook fault returns, prints nothing, and never gives the blocking exit | `hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621)` | tests/run.sh |
| 8 | Notify's payload read ends by its deadline (stub, no server) | `notify's deadline covers the whole read, not each line` | tests/run.sh |
| 8 | A Stop's payload read ends by its 10 s bound | `agent-state: a Stop whose payload never ends is done at the read's 10 s bound (#310)` | tests/run.sh |
| 8 | A plugin panic is caught, and the others still write | `a_plugins_panic_is_traced_and_the_others_still_write` | tui/src/hook/dispatch.rs (inline) |
| 8 | The mod's turn hook does not wait for the push | `the hook does not wait for the push` | mods/cockpit-events/tests/register.test.ts |
| 8 | A hook's read of the state folder under the env scrub ends while tmux is stopped | `hook_run: each fault of #1619's table returns 1, prints nothing and shows one error (#1621)` (its #2901 row) | tests/run.sh |
| 8 | A hook run with the scrub off ends while tmux is stopped | none yet: it ends in 2 to 4 s when run by hand (#2901) |  |
| 8 | The payload read of verbs other than notify and Stop ends by its 2 s bound | none yet: each ends in 2 s when run by hand |  |
| 8 | A whole hook run has no bound of its own: a server that answers some calls and stalls on others can hold it for some seconds, and a session's end until its hook's 15 s timeout (#2901) | none yet: the limit is stated, not tested |  |
| 8 | How Claude Code treats a hook's exit code, output and timeout | none yet: outside cockpit |  |
| 9 | A layout save comes back whole | `a_saved_layout_comes_back_into_a_fresh_server` | tui/tests/layout.rs |
| 9 | A save never joins a claude to the session of another one in the same shell | `a_save_never_joins_a_claude_to_the_session_of_another` | tui/tests/layout.rs |
| 9 | A cut save writes nothing | `a_save_whose_pane_listing_was_cut_at_each_read_writes_none_and_records_a_cut` | tui/tests/layout.rs |
| 9 | A server read cut three times fails the save and removes nothing | `a_server_read_cut_three_times_fails_the_save_and_removes_nothing` | tui/src/layout.rs (inline) |
| 9 | Past the kept count the oldest saves go, but the last save before the server started stays | `past_the_kept_count_the_oldest_go_but_the_last_save_before_the_server_started_stays` | tui/src/layout.rs (inline) |
| 9 | A save whose name is taken is refused, and the other file is kept | `a_save_whose_name_is_taken_is_refused_and_the_other_file_kept` | tui/src/layout.rs (inline) |
| 9 | With the agent list unread, the layout save is refused | `with_the_agent_list_unread_the_save_is_refused` | tui/tests/layout.rs |
| 9 | The automatic layout save is started by its timer | `no record: a tick saves, by the timer trigger, and the record says so` | tests/run.sh, the poller timer block |
| 9 | A failed write (temp, sync, link) writes no new save, and the good save stays | `a_save_that_cannot_be_written_leaves_the_good_save_whole` | tui/tests/layout.rs |
| 10 | Uninstall removes only cockpit's entries | `install.sh --uninstall --hooks removes only cockpit's entries` | tests/run.sh |
| 10 | Install and uninstall touch only their own links | `install.sh only ever touches its own links` | tests/run.sh |
| 10 | Uninstall keeps the user's own statusLine | `install.sh --hooks sets cockpit's statusLine in a folder that has none, and keeps one there (#1813)` | tests/run.sh |
| 10 | A downloaded board binary is verified before use | `cockpit-tui: tui-fetch verifies before it installs, and never breaks a working binary` | tests/run.sh |
| 10 | The revdiff tarball is verified before use | `revdiff: bootstrap.sh installs it only when its checksum matches` | tests/run.sh |
| 10 | Bootstrap's tmux tarball is verified before use | `bootstrap.sh's tmux build refuses a tarball off its pin and configures nothing (#947)` | tests/run.sh |
| 10 | Bootstrap's libevent and ncurses tarballs are verified before use | `bootstrap.sh --no-sudo builds tmux's libraries from source and calls no sudo (#189)` | tests/run.sh |
| 10 | The fetch sorts an rc below its release (`semver_ge`) | `cockpit-tui versions: an rc sorts below its release (semver_ge, #1747)` | tests/run.sh |
| 10 | --wrap-statusline then --uninstall --hooks gives the user's own status line back | `#2115: --hooks --wrap-statusline runs the user's own statusLine after cockpit's, and --uninstall --hooks gives it back` | tests/run.sh, the statusLine block |
| 11 | Removing a worktree keeps a dirty tree, an unmerged branch and the main checkout | `worktree-create: EnterWorktree lands under ~/.cache/cockpit-wt/<name>, on a branch of that name` | tests/run.sh |
| 11 | A worktree with only an untracked file is kept, on real git | `a tree holding only an untracked file is kept, file and all, whatever git's settings say` | tests/run.sh, the worktree-create block |
| 11 | Worktree-create refuses another repo asking for a taken name, and says why | `another repo asking for a taken name is refused, and told why` | tests/run.sh, the worktree-create block |
| 11 | Ignored files such as .env go under a non-forced remove | none yet |  |
| 11 | Claude Code removes the tree itself before the worktree hook | none yet: outside cockpit |  |
| 12 | The plugin bar walks no panes on redraw | `cockpit never freezes the tmux server: the plugin's bar walks no panes on redraw` | tests/run.sh |
| 12 | A Rust tmux call gives up after its bound (the stand-in is killed) | `cockpit-tui --json: a tmux call that does not answer in 2 s ends the read (#2364)` | tests/run.sh |
| 12 | The shell's bounded reads end by their bounds | `workdir_ask and the poller's claude agents read end by their bounds (#746, #2255)` | tests/run.sh |
| 12 | A read that waits on a stopped tmux server goes on when the server does, and the server itself never waits on a cockpit script (#2905) | none yet |  |
| git | `gitsafe::command` scrubs the env: an inherited GIT_CONFIG_* runs nothing | `a_filter_from_config_parameters_inherited_never_runs` | tui/tests/gitsafe_env.rs |
| git | `gitsafe::git_write`: a write takes the write flag list | `a_write_takes_every_safe_flag_but_the_protocol_pins` | tui/src/data/gitsafe.rs (inline) |
| git | `gitsafe::tree_stat` never rewrites the index | `a_stat_dirty_file_never_makes_tree_stat_rewrite_the_index` | tui/tests/gitsafe_sub.rs |
| git | `gitsafe::no_filters` and `filter_flags`: tree_stat runs no gitlink's own filter | `a_submodules_own_clean_filter_never_runs` | tui/tests/gitsafe_sub.rs |
| git | `gitsafe::nested_repo`: an added embedded repo's own filter never runs | `an_added_embedded_repos_own_clean_filter_never_runs` | tui/tests/gitsafe_sub.rs |
| git | `gitsafe::copy_index`: the index copy never writes through a link | `the_index_copy_never_writes_through_a_symlink` | tui/tests/gitsafe_sub.rs |
| git | `gitsafe::sweep_stale`: the sweep takes only what is old | `the_sweep_takes_only_what_is_old` | tui/tests/gitsafe_sub.rs |
| git | The panel repo block (capture.rs) runs no submodule filter | `a_submodules_own_clean_filter_never_runs` | tui/tests/panel_repo.rs |
| git | A switch runs no hook | `the_switch_runs_no_hook` | tui/tests/branch.rs |
| git | A switch blanks the repo's filter driver and runs no hook its config names | `the_switch_blanks_the_repos_filter_driver` | tui/tests/branch.rs |
| git | A switch runs no filter driver that a submodule's own config names | `the_switch_runs_no_filter_driver_a_submodules_own_config_names` | tui/tests/branch.rs |
| git | A config read that fails refuses the switch | `a_switch_whose_filter_config_read_fails_refuses_and_runs_no_filter` | tui/tests/branch_act_unread.rs |
| git | An inherited GIT_DIR never switches another repo | `an_inherited_git_dir_or_its_kin_never_switches_another_repo` | tui/tests/branch_act_env.rs |
| git | git-env.sh strips the same variables as gitsafe | `git_env_sh_strips_the_same_variables_as_gitsafe` | tui/tests/gitsafe_env.rs |
| denied | The model call's deny list covers the credentials in home and in CLAUDE_CONFIG_DIR | `a_set_config_dir_denies_its_credentials_beside_homes` | tui/tests/panel_env.rs |
| denied | A set CLAUDE_CONFIG_DIR denies its global config beside home's | `a_set_config_dir_denies_its_global_config_beside_homes` | tui/tests/panel_env.rs |
| denied | A config dir no rule can name (relative, glob, not UTF-8) refuses a read-only call | `a_config_dir_no_rule_can_name_refuses_a_read_only_call` | tui/tests/panel_env.rs |
| denied | Every read-only profile denies the secret paths | `every_read_only_profile_denies_the_secret_paths` | tui/tests/panel_request.rs |
| denied | A transcript path outside the projects folder | `under_takes_the_hooks_path_cases` | tui/src/data/transcript.rs (inline) |
| denied | A session id that is a glob or a path | `file_refuses_a_session_id_that_is_a_glob_or_a_path` | tui/tests/transcript.rs |
| denied | The hook's plain agent id | `an_id_is_plain_and_81_bytes_at_most` | tui/src/hook/subs.rs (inline) |
| denied | The agents cache's session ids | `a_hostile_session_in_the_file_or_the_answer_is_dropped` | tui/tests/agents.rs |
| denied | `read_denied` refuses a file under a denied folder | `a_file_under_a_denied_folder_is_denied` | tui/tests/panel_read_denied.rs |
| denied | A written ref under a denied folder is noted, not read | `a_ref_under_a_denied_folder_is_noted_not_read` | tui/tests/panel_write_refs.rs |
| denied | A link at the repo root reaches nothing outside it | `a_symlink_out_of_the_root_gets_no_answer` | tui/tests/panel_repo_root.rs |
| denied | core.worktree cannot widen the explore root | `a_core_worktree_into_a_parent_repo_cannot_widen_the_root` | tui/tests/panel_explore.rs |
| denied | An inherited GIT_DIR cannot move the explore root | `an_inherited_git_dir_cannot_move_the_root` | tui/tests/panel_explore_env.rs |
| guard | `store::own_leaf` and `own_dir` refuse a link, a file and an open folder | `own_dir_refuses_a_link_a_file_and_a_folder_others_can_enter` | tui/tests/store.rs |
| guard | `store::present_dir` and the remove and sweep in apply.rs never destroy a file that is not ours | `a_remove_takes_its_files_and_neither_it_nor_the_sweep_follows_a_link_to_the_folder` | tui/src/hook/apply.rs (inline) |
| guard | `store::create_file` never replaces a file or a dangling link | `create_file_links_a_new_0600_file_and_never_replaces_one` | tui/src/msg.rs (inline) |
| guard | `board::read_small` (the board, layout, restore, accounts, panel and agents cache readers) | `board_state_is_read_strictly` | tui/tests/board.rs |
| guard | A test run sits behind the guard | `this_run_is_behind_the_guard_where_one_was_asked_for` | tui/tests/guard.rs |
| guard | The product refuses a plain tmux bound for the caller's server | `the_product_refuses_a_plain_tmux_bound_for_the_callers_server` | tui/tests/guard.rs |
| guard | `own_tmpdir` and `own_tmpfile` (shell), which every rm -rf of a temp dir or file goes through, take only a fresh one of the user's own | `own_tmpdir and own_tmpfile take mktemp's answer only when it is a fresh dir or file of the user's own (#947, #1322)` | tests/run.sh |
| guard | The test fixtures' guard rows | none yet |  |
| lost work | Accounts login deletes only a folder its add made | `accounts_login_removes_only_a_folder_this_add_made` | tui/tests/hook.rs |
| lost work | A text the panel could not send is kept | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | tests/run.sh |
| lost work | A kept draft's state is private per pane and never written over | `the_state_is_per_pane_private_and_never_overwritten` | tui/tests/panel_hide.rs |
| lost work | Compose comes back with its draft, type and the model picked, or the option's when none was, and its cursor after a refused send | `compose_comes_back_with_its_draft_cursor_type_and_model` | tui/tests/panel_hide.rs |
| lost work | `^U` clears the whole box, and `^Z` brings all of it back | `a_cleared_box_is_empty_and_comes_back` | tui/tests/panel_hide.rs |
| lost work | A review over 2048 bytes arrives whole in a 0600 file the pane names | `tmux-review --deliver: a review over 2048 bytes goes whole into a 0600 file, and the pane gets a pointer naming it` | tests/run.sh, the concurrent deliveries block |
| lost work | A draft is kept when the panel is killed from outside, also with `kill -9` while you type, and the next run brings it back. When its pane has closed since, it goes to a tmux buffer | `cockpit-panel: a closed panel keeps its draft and the next run on the pane brings it back (#278)` | tests/run.sh |
| lost work | A failed call leaves the draft unsent, and the words in the box are kept until a text made from them goes to the pane | `a_failed_call_leaves_the_draft_unsent` | tui/tests/panel_hide.rs |
| lost work | A draft typed and never sent is lost only after a question, on an answer and on a result that came back, and the next panel has it when another text goes to the pane | `a_draft_never_sent_is_lost_only_after_a_question` | tui/tests/panel_hide.rs |
| lost work | The panel history's count never removes the newest entries or the one just written | `a_prune_keeps_the_newest_and_its_own` | tui/src/panel/history.rs |
| lost work | A delete in the saved prompts asks with the no lit, and takes only the one it named | `a_delete_in_the_saved_prompts_asks_and_takes_only_what_it_named` | tui/src/panel/saved.rs |
| lost work | Each question that a second press answers goes on only at that very next key, never after the help, a paste, another key, the card or another view | `a_question_is_answered_only_by_the_next_key` | tui/src/panel/again.rs |
| lost work | A changed template comes back after the panel ends, an odd state of one is refused, and neither replaces a template | `a_changed_template_form_is_kept_when_the_panel_ends` | tui/tests/panel_hide.rs |
| lost work | A closed panel opens on the screen it was closed on, with all that was typed or paid for, and one that holds nothing keeps nothing. After "Put in pane" only words that were not sent, the last answer and a question that `Esc` left open are left, those left in a box with `Esc` too, and a button leads to them. New words are for the pane as it is, and a text of an answer, of a question that `Esc` left open, or of a template form that it left, for the pane that it was written for. After a step the panel that comes back holds what is kept for the next one, with that step marked. Words whose box is gone leave the panel once, for a tmux buffer | `a_panel_opens_again_on_the_screen_it_was_closed_on` | tui/tests/panel_hide.rs |
| lost work | A draft, an answer with its conversation and a changed template are kept whatever view is on top, each way a panel ends, a line in a box is back in it when its call has no answer and after `Esc`, and a question that `Esc` left opens again with its answers | `the_work_under_any_view_is_kept_each_way_out` | tui/tests/panel_hide.rs |
| lost work | A double tap drops no place of a template | `a_double_tap_drops_no_place_of_a_template` | tui/src/panel/template.rs |
| lost work | A saved template gets places under a second name, and the old file goes only while it is the one asked about | `a_saved_template_is_made_reusable_beside_the_old_one` | tui/tests/panel_request.rs |
| lost work | An edit or a delete of a saved template never touches a file that changed since it was read, nor the global or project one of the same name, and one with a secret in it is not opened to edit | `a_saved_template_is_edited_and_deleted_only_as_it_was_read` | tui/src/panel/template.rs |
| lost work | A template is filled in for another project, its answers as text, the history keeps the result once, they come back after the panel ends, and in Compose they are lost only after a question | `a_template_is_filled_in_for_another_project` | tui/tests/panel_hide.rs |
| lost work | A template for one project lists in all its worktrees and in no other project, a global one in each, and none is saved under a project that is not known | `a_template_is_for_every_project_or_for_one` | tui/tests/panel_hide.rs |
| calculation | A compare that tmux cuts never clears a changed basket (`basket_clear`) | `basket_clear (#736): a compare that tmux cuts never clears a changed basket` | tests/run.sh |
| calculation | What is used of the limits and when they reset, on the card | `the_allowance_shows_before_the_model_and_context_on_the_card` | tui/tests/data.rs |
| calculation | The budget cap read from claude's line | `a_text_budget_stop_is_typed` | tui/tests/panel_request.rs |
| calculation | A diff git cannot read is said, never shown as no changes, in the popup and to --request | `a diff that cannot be read is said, not shown as a clean tree (#944)` | tests/run.sh |
| calculation | `fmt_dur` (beyond the countdown above), `ctx_text` and `fold::context` | none yet |  |
| calculation | A template's text with its values cut out | `a_template_holds_the_text_with_its_values_cut_out` | tui/src/panel/reuse.rs |

| Flow | Check | Where |
|---|---|---|
| board | `cockpit-board: r reviews a tile's pane, the return trip lands on the same pane, and jump ends the loop` | tests/run.sh |
| board | `the_live_screen_leaves_the_list_and_gives_its_rows_back` | tui/tests/board.rs |
| board | `the_list_never_moves_by_itself` | tui/tests/board.rs |
| board shows what GitHub says | `a_branch_never_has_the_pull_request_of_a_fork_or_of_another_branch_with_its_name` | tui/src/data/github.rs |
| board shows what GitHub says | `one_call_is_made_in_two_minutes_and_an_unknown_number_costs_no_other_its_state` | tui/src/data/github.rs |
| board shows what GitHub says | `two boards make one call, both answer keys while gh hangs, and a branch that was never pushed is not named to GitHub` | tests/run.sh |
| board shows the branch's pull request | `a_branch_has_the_open_pull_request_that_the_newest_status_line_names` | tui/src/data/pull.rs |
| an Enter too many after an answer opens no pane | `four Enters after an answer to a question or a plan leave the pane closed, and one 2 seconds later opens it` | tests/run.sh |
| messages between claudes | `a message to a name is stored for the session of the one pane that has it, also when its Claude has ended, and a name with no pane or two is refused with nothing stored` | tests/run.sh |
| messages between claudes | `a message wakes the agent at its own address with one line that says who wrote it and that it is not the user, two wakes at once are one, and at its limit the sender hears it` | tests/run.sh |
| messages between claudes | `a message to an agent whose mod takes no wakes is stored and says what to do there, and once the mod is back it gives one line for it, once, and again when that line did not get in` | tests/run.sh |
| messages between claudes | `the_sweep_takes_a_message_a_week_after_it_was_read_or_a_month_after_it_was_sent` | tui/src/msg.rs |
| messages between claudes | `a body of 16384 bytes arrives whole, one byte more stores nothing, and messages sent right after each other are listed in that order` | tests/run.sh |
| messages between claudes | `message: a send hands the board its text on stdin and wakes the agent at its address` | mods/cockpit-events/tests/message.test.ts |
| messages between claudes | `three wakes pass and the fourth is taken, with the limit in its words` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: a wake that does not get there says that the message is stored` | mods/cockpit-events/tests/message.test.ts |
| messages between claudes | `message: the third wake in a row tells the board that the agent takes no more` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: two wakes for one message wake the agent once and count once` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: an agent that comes back gets one line for all that waited, and it counts as one wake` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: a line dropped after Esc counts as not told and comes with the next prompt` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: what waits goes along with the prompt of its person, told once, and with nothing there no program runs` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: only the answer of the turn that began with its own prompt takes a line` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: a prompt waits for the line one second at most, and the line then counts as not told` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: a command and a prompt sent during a turn take no line, and the end of the turn tells` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: the end of a turn tells of a notice alone, below the limit, and never in a session with no person` | mods/cockpit-events/tests/wakes.test.ts |
| messages between claudes | `message: an agent closed with unread messages tells each writer once, and a /clear, a restart and an end with none tell nobody` | tests/run.sh |
| messages between claudes | `message: a claude that is gone with no SessionEnd, or that cockpit's restart did not bring back, leaves the notice too, for the board` | tests/run.sh |
| a claude names its pane | `a claude names and describes its own pane in plain text, the next one gets a number, a typed name stays, a branch change is said once, and an end takes only the agent's` | tests/run.sh |
| a claude keeps its description current | `a prompt reminds a claude once of a description that is 30 minutes old or has no time, only in a mode that runs the command without asking, and a new one has up to 45 columns` | tests/run.sh |
| a claude names PR and issue numbers | `a claude's line on its description has the numbers it named and no other, no word on numbers in a project with no remote, and a word that is no number or a fifth one sets nothing` | tests/run.sh |
| a claude names PR and issue numbers | `the numbers a claude named stay through a compaction and a restart, and go at a /clear, for good, and with the claude` | tests/run.sh |
| a `/rename` names the pane | `a /rename in Claude Code names the pane as one typed in tmux does, no agent replaces it, the later of the two typed names wins, and a title that can't be a name or is taken leaves the pane's and says so once, and a session resumed in its pane gets its agent's name back` | tests/run.sh |
| a session has its pane's name | `Claude Code gets the pane's name as the session's title and follows a new one, through a /clear too, Claude Code's variant of it still counts as cockpit's, a title the user gave, one equal to the pane's name or an unread one stays, cockpit's own name waits for the generated title, and it is no title of the pane` | tests/run.sh |
| each claude has a name | `a claude that gave no name or description is asked for none and has both from cockpit after one turn, by its title or folder with no secret, until it gives its own, and a typed name stays` | tests/run.sh |
| each claude has a name, and cockpit's own is taken for nobody's | `cockpit's own name and description are in no start note and no layout save, the claude's and the user's are, and a start note's words on the name ask for no command` | tests/run.sh |
| a window shows its agent's name | `a window has its agent's name, one named by hand keeps its own, and so does the user's own format` | tests/run.sh |
| the Claude toolbar | `the_toolbar_keeps_the_context_at_any_width` | tui/src/hook/statusline.rs (inline) |
| jump | `prefix u goes to each waiting pane in turn, in a session group too (#3046)` | tests/run.sh |
| go by number | `prefix 0, a session's number, a window's number go there, no digit reaches a pane before the wait ends and each does after it, and a number stays its session's` | tests/run.sh, the same block |
| review | `tmux-review --loop: a approves — the ref is the tree, the dir is gone, the next review is the delta` | tests/run.sh |
| panel | `cockpit-panel: insert pastes without Enter, send adds it, and the text arrives clean` | tests/run.sh |
| panel | `#3062: two presses open one panel, floating over its pane, keys act on that pane, and none opens on a panel` | tests/run.sh, the block of a closed panel's draft |
| panel | `a drag over the panel's text copies it, also when let go on the bar, and the window stays` | tests/run.sh, the block of the board's and the menu's kill |
| panel | `Backspace deletes what a drag marked in the panel's box` | tests/run.sh, the same block |
| panel | `a click on a button of the panel presses it, with no touch mode` | tests/run.sh, the same block |
| panel | `a_picked_kind_holds_for_one_text_and_offers_a_prompt` | tui/tests/panel_hide.rs |
| panel | `a_command_line_opens_its_list_and_never_a_paid_write` | tui/tests/panel_hide.rs |
| panel | `a_command_of_claudes_goes_as_it_is_and_an_earlier_prompt_leads_back` | tui/tests/panel_hide.rs |
| panel | `a_key_is_judged_by_when_it_came` | tui/src/panel/input.rs |
| panel | `this_projects_entries_come_first_and_an_unreadable_one_is_listed` | tui/src/panel/saved.rs |
| panel | `a_prompt_of_another_project_is_listed_and_found_by_its_window` | tui/tests/panel_hide.rs |
| sessions | `tm sessions picker: switch, create, kill and rename from a login shell (#245)` | tests/run.sh |
| branches | `tmux-branch (#246): the popup's keys switch, track and create` | tests/run.sh |
| layouts | `tm: layout saves, the restore, the saves picker and the empty-server offer (#1691 tasks 4, 5)` | tests/run.sh |
| popups | `each_popup_fits_its_screen_and_the_users_size_is_its_most` | tui/src/fit.rs |
| the Claude toolbar | `the_list_has_each_skill_and_server_once_in_the_order_of_first_use` | tui/src/used_list.rs |
| the Claude toolbar | `a click on a link of the toolbar, or on a row of the menu that a tap opened, opens its list, and any other is the program's or the user's` | tests/run.sh |
| settings | `each_default_is_the_one_its_reader_uses` | tui/src/settings.rs |
| settings | `the_options_page_has_the_table` | tui/src/settings.rs |
| settings | `every_option_the_code_names_is_a_setting_or_cockpits_own` | tui/src/settings.rs |
| settings | `settings check names each wrong value, two keys on one letter and a misspelt name (#3119)` | tests/run.sh |
| settings | `tmux's mouse, status bar and window names are named when off, the last two only while cockpit has them` | tests/run.sh |
| settings | `a saved setting wins over tmux.conf after a reload and a restart, set and reset change one, a broken file changes nothing, and an import gives back what was exported (#3129, #3166)` | tests/run.sh |
| settings | `the menu's Settings row opens every setting, typing finds one, Enter changes and resets it, and Check all fixes one at a time (#3130, #3133, #3137)` | tests/run.sh |
| settings | `More exports the changed settings and imports them again after a reset of all` | tests/run.sh, the settings screen's block |
| settings | `a yes puts it back, keeps a copy, and leaves every entry of the user's own` | tests/run.sh |
| accounts | `accounts switch hands a pane with the account mod to the mod (#1817)` | tests/run.sh |
| accounts | `the accounts window shows an account's limits by itself, and one it finds used up is still left by auto mode` | tests/run.sh, the accounts switch restarts block |
| accounts | `a status line is a reading only when it shows a new answer, also after a /clear and a restart` | tests/run.sh, the accounts switch restarts block |
| accounts | `the accounts window names the agents of each account, a billed one where its use goes` | tests/run.sh, the accounts switch restarts block |
| accounts | `an account is renamed with all that names it, never while a claude runs on it, and one that was cut off is put back` | tests/run.sh, the accounts switch restarts block |
| install (merge, a foreign hook kept, a killed write, a dangling link, a race, one part alone) | `install.sh --hooks merges additively` | tests/run.sh |
| board (an answer not seen) | `a_turn_counts_as_its_askers_and_an_unseen_answer_is_marked` | tui/src/hook/plugins/unseen.rs (inline) |
| board (an answer not seen) | `the_person_looks_where_they_pressed_a_key_lately` | tui/src/hook/plugins/unseen.rs (inline) |
