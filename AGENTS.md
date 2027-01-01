# Agent rules for tmux-cockpit

## Never experiment on the live tmux server

The owner works in a running tmux server while you work. Never write to it: no
bindings, hooks, options, key-logging shims or `source-file`. A rebound
`MouseDown1Status` takes the owner's real clicks, and a logging shim floods
their session.

- Run every experiment on a private `-L` server started with `-f /dev/null`
  and `-c` set to a temp folder, and kill it after. The
  `live-tmux-probe` skill (`.claude/skills/live-tmux-probe/SKILL.md`) has the
  recipe and its traps. Read it before your first probe.
- A tool shell inherits `TMUX`, `TMUX_PANE` and `TMUX_COCKPIT_DIR` from the
  owner's pane, and keeps no state between calls. Start every tool-shell
  command line with `unset TMUX TMUX_PANE TMUX_COCKPIT_DIR` and export
  `TMUX_TMPDIR` set to an existing empty folder of your own. Every line, since
  you cannot tell in advance which one reaches tmux.
- Never `eval`, `source` or `sed`-extract any part of `cockpit.tmux` or
  `scripts/` in a tool shell. Check plugin lines by loading a whole copy on a
  private server.
- New tests go in `tests/run.sh` on a private socket registered in `SOCKS`
  (an `-L` name) or `SOCKP` (a socket path under the block's own
  `TMUX_TMPDIR`).
- Reading live state is fine when read-only: `list-keys`, `show-options`,
  `capture-pane`, `display -p`, sent with `-S /tmp/tmux-<uid>/default`.
  `-S` reaches the live server for a write too, so use it for reads only.
- If a write reached the live server anyway, undo only that command at once
  and tell the owner what you sent and how you undid it. The skill says how
  to undo each kind.

## Touch only your own worktree and branch

Several Claude sessions work on this repo at once. The owner of a branch is
the first name on the opening line of its PR body. Names after it (a
coordinator, the orchestrator) are not owners. A work folder belongs to the
session named in its claim, the file `<folder>.held` beside it.

- Branch work goes in one of the fixed worktrees `work-1` to `work-4` in
  `~/.cache/cockpit-wt/`. `.claude/work-folder take <session> <branch>` gives
  you a free one, and `.claude/work-folder give <session> <folder>` hands it
  back once the work is pushed. Never switch into a folder you did not take.
  When none is free, the task waits. Only the owner allows another worktree.
- `check` beside them is for the orchestrator's checks of `master`. The main
  checkout stays on `master`.
- After a take, run `make tui-bin`: the folder keeps its libraries, not its
  board. Each folder builds in its own `tui/target`, never in a shared one.
- Never `reset`, `merge`, `rebase`, commit or push in another owner's
  worktree, or push to another owner's branch. If the branch needs master
  merged in or a fix made, ask its owner: a message to that session, or a PR
  comment if it does not answer.
- Reading is always allowed: fetch a PR's head and read it through git. To
  build or run it, take a folder on a new branch name. In it, run
  `git switch --detach`, `git branch -d <that name>` and then
  `git switch --detach <PR head>`.
- If the owner is gone (no answer to the message or the PR comment), you may
  take the branch over. Say so in a PR comment first, put your name first in
  the PR body, and go on in their folder: write your name in place of theirs
  in its `.held` file. If their folder is not one of `work-1` to `work-4`, or
  is gone, take a free folder on that branch, but only if no worktree has the
  branch open. If an old folder outside `work-1` to `work-4` still has it
  open, ask the repo's owner.
- Every worktree shares one `.git`. Never run `git stash`,
  `git worktree prune`, or a fetch without `--no-write-fetch-head`. Fetch PR
  heads into your own refs or no ref. Never remove a worktree, or
  touch another session's claim except to take over from a gone owner as above.
- The main checkout's `.omc/notepad.md` and `.omc/project-memory.json` are
  shared. Start each entry you write with your session name, and after a
  `/clear` or a compaction treat an entry without it as someone else's.

## Never signal a pid the hook has not verified

A pid published in a tmux option outlives its process, and the kernel hands
the number to another one. Before you signal such a pid or treat it as alive,
check that it is still that process. The rule holds for any option added
later. `alive` in `tui/src/poll.rs` does this for the poller: call it rather
than writing a copy.
`.claude/rules/signal-pids.md` has the check's shape and the publisher's side.

## Fix the cause, not the place

A fix's PR says in one sentence why the fault could happen at all. Change that, and delete the
guards it makes needless. A delay, a special case or one more guard in one place means that the
cause is still there. A limit of tmux, git or Claude Code is handled in one place that every caller
goes through.

Two faults have the same cause when one change in the code would have prevented both. The second
time, or when a merged fix needs another, stop: one issue takes the cause. A new agent that wrote
none of the fixes gets the faults, how to see them, the checks that must hold and the facts with
their sources. It plans the smallest design that ends the kind, and taking a feature out is one of
the options. Wait for the owner's OK on that design before you build it. If the kind still comes
back, tell the owner.

## What must always hold

Each claim names one check by words from its title. The parts of each claim and their checks
are in docs/contributing/checks.md, and a test in that table stays. Any other test is deleted.

1. Review and panel text reaches only its own pane. A review is typed but not submitted in an idle
   pane, handed over once at the next Stop in a busy one, and kept in delivered.md until approve. [run.sh: `the composed review lands typed-but-unsent`]
2. Kill, restart and signal hit only the pane or process chosen, checked at that moment. [run.sh: `kill %N re-checks the pane's window id`]
3. A review never changes files, index or branches, and runs nothing the repo configures. Approve
   writes only git objects and its own ref. [run.sh: `repo git config cannot run commands through a review`]
4. Names, paths and titles are data, never run by a shell or tmux. [run.sh: `a name, path or error line never runs as a tmux format`]
5. Screen secrets are redacted before a model call, and tokens are never printed or logged. The
   panel's model call can't edit files or run commands. [cargo: `each_token_shape_is_hidden`]
6. A pane shows the account it really bills. A switch loses no session, and no typed text without asking. [run.sh: `accounts switch restarts a pane's claude`]
7. No agent state stays stuck, and "waiting for you" is never hidden. [run.sh: `a sweep ends the state of a pane whose claude is gone`]
8. A fault in a hook never blocks or breaks Claude Code. [run.sh: `hook_run: each fault of #1619's table`]
9. A layout save comes back whole. A failed save never replaces a good one. [cargo: `a_saved_layout_comes_back_into_a_fresh_server`]
10. Install and uninstall touch only cockpit's own entries. A downloaded binary or tarball is verified before use. [run.sh: `install.sh --uninstall --hooks removes only cockpit's entries`]
11. Removing a worktree never deletes uncommitted or unmerged work. [run.sh: `worktree-create: EnterWorktree lands under`]
12. Cockpit never freezes the tmux server. [run.sh: `cockpit never freezes the tmux server`]

## Keep one way to do each thing

**No backward compatibility.** When a name, option, format or behaviour
changes, the PR removes the old one completely: its code, tests, docs and
comments. No alias, shim, fallback or branch that reads an older format.

**No rollbacks.** A merged change is never reverted and no branch is
force-pushed. Get it right before the merge: a small PR, a reviewer's verdict at
the exact head, and CI run on a merge into the current master. If master goes
red, merges stop until the next PR fixes it, which needs no new test. A flaky
test in the table in docs/contributing/checks.md is fixed, and any other is
deleted, with no issue either way. A deleted test comes back only through a new
PR. Once a commit is pushed, fix it with a new commit, never an amend or rebase.

Builders look for old code the change breaks, check a condition again at the
moment of the write, and make the code handle bad input. A reviewer checks each
PR against this list, names each failed check by number, and reviews at most
twice, each time as a clean agent. After the second round, only a broken claim
or a harm users feel in normal use blocks.

1. **One purpose.** The title names one change, and every file in the diff is
   needed for it. A rename or refactor is its own PR.
2. **The old way is gone.** `git grep` for the old name, option or format, and
   for each holder of it (`SLOT` and `slot_of` in tui/src/poll.rs hold
   `@cockpit_poll_pid`), finds only a line that records why it was retired.
3. **No new fallback.** When the first way to get a value fails on a path a
   user reaches, the code errors or says so. A second path that quietly takes
   over (an older value, a cached copy, another source) stays only if the issue
   or this file allows that exact path.
4. **One flow, one place.** A rule (which folder a pane works in, whether a
   pane runs Claude Code, how a path is quoted) lives in one function, and the
   PR calls it. The reviewer names the grep that found it.
5. **No dead code.** Every function, option and helper the PR leaves behind
   has a caller, and every test it adds runs in CI. No commented-out code.
6. **Proof.** The PR shows its change working from the outside, once. It adds a
   test only for a claim above or a main user flow that has no check, after looking for one
   to extend, and adds its line to the table in docs/contributing/checks.md. No mutants.
   No test for a rare case, wording, a log line, the tests, the harness or CI.
7. **Small.** The reviewer can read the whole diff in one sitting. A PR that
   only deletes or trims tests is exempt, and lists the blocks and files it removes.

## Triage an issue before you work on it

The first time you pick up an issue, have the `issue-triager` agent grade
it, unless its newest `Triage:` comment is still true at the head. Run it
as that agent, not by loading the `issue-triage` skill yourself, so the
issue's wording stays out of your own context. Work only on what it grades
Critical, Major or Enabling. Every finding you report or file names its
scenario, harm and grade as that skill defines them.
