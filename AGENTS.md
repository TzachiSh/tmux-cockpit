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
coordinator, the orchestrator) are not owners. A worktree belongs to
whoever made it, and `git worktree list` shows it.

- Branch work goes in a `~/.cache/cockpit-wt/<branch>` worktree. The main
  checkout stays on `master`.
- Never `reset`, `merge`, `rebase`, commit or push in another owner's
  worktree, or push to another owner's branch. If the branch needs master
  merged in or a fix made, ask its owner: a message to that session, or a PR
  comment if it does not answer.
- Reading is always allowed: fetch a PR's head, check it out detached in a
  worktree you create, build, test and review it there.
- If the owner is gone (no answer to the message or the PR comment), you may
  take the branch over. Say so in a PR comment first, put your name first in
  the PR body, and work in a new worktree made from the remote branch.
- Every worktree shares one `.git`. Never run `git stash`,
  `git worktree prune`, or a fetch without `--no-write-fetch-head`. Fetch PR
  heads into your own refs or no ref. Add or remove only your own worktrees.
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

## When you are stuck, change direction instead of patching more

You are stuck when the same bug survives two fix attempts, a fix needs a patch
on top, a test stays flaky, or the behaviour still differs after those tries.

1. Stop and write down, on the issue or PR, what you are trying to do, what
   you tried and why each try failed. Start the next attempt from that note.
2. Research before the next attempt. Use web search and prefer primary
   sources: docs, issue trackers, the source of tmux and well-known projects,
   and this repo's history. Cite a source for each claim. Look at how others
   solve the same problem, which better ways exist, and which pitfalls they
   hit and why.
3. Compare that with your approach. Come back with the options, a
   recommendation and the cost of switching. Wait for the owner's OK before a
   switch that changes the design, a user-facing option or format, or the
   open PR's purpose.

Say plainly what is uncertain. A guess written as a finding sends the next
attempt the wrong way.

## Keep one way to do each thing

Two rules are fixed for every PR, from every session and lane.

**No backward compatibility.** When a name, option, format or behaviour
changes, the PR removes the old one completely: its code, tests, docs and
comments. No alias, no deprecation notice, no shim, no branch that still reads
an older format, no fallback to the old path.

**No rollbacks.** A merged change is never reverted and no branch is
force-pushed. Get it right before the merge: a small PR, the proof that
check 6 asks for, a reviewer's verdict at the exact head, and CI run on a
merge into the current master. If master goes red, every merge stops until
the next PR fixes it, with a test that fails without that fix. A red row that
a rerun turns green is a flake: file it as an issue, and merges go on. On your
own open branch, a new commit that undoes an earlier one is fine, and so is
dropping an unpushed commit. Once a commit is pushed, fix it with a new commit,
never an amend or a rebase.

A reviewer checks each PR against this list and names each failed check by
number in the verdict:

1. **One purpose.** The title names one change, and every file in the diff is
   needed for it. A rename or refactor is its own PR.
2. **The old way is gone.** `git grep` for the old name, option or format
   finds only a test that asserts it is gone, or a line that records why it
   was retired. The grep also follows each holder of the name: a variable or
   option set to it, or a function that prints it (`SLOT` and `slot_of` in
   tui/src/poll.rs hold `@cockpit_poll_pid`). Literal and held uses are
   counted apart, and a "none" names the holders checked.
3. **No new fallback.** When the first way to get a value fails, the code
   errors or says so. A second path that quietly takes over (an older value,
   a cached copy, another source) is a fallback, even when a comment documents
   it, and even when it sits in a helper the PR newly calls. It stays only if
   the issue or this file allows that exact path.
4. **One flow, one place.** A rule (which folder a pane works in, whether a
   pane runs Claude Code, how a path is quoted) lives in one function, and the
   PR calls it instead of writing a second copy. The reviewer names the grep
   that found it.
5. **No dead code.** Every function, option and helper the PR leaves behind
   has a caller, and every test it adds runs in CI. No commented-out code.
6. **Proof.** A PR that changes behaviour commits a test that fails without
   the change when run the way CI runs it. For each branch or value the change
   adds, the PR body names a mutant (a small hand edit that breaks it) and the
   test it turns red. A rename, refactor or docs PR changes no behaviour: its
   proof is the same CI totals as master, with no test edited beyond the
   rename.
7. **Small.** The reviewer can read the whole diff in one sitting. If not, it
   is split before review.

## Solve what a user hits now, not what might happen

Fix the problem a user has now, not one you can only imagine. Every
finding, in a review, an issue or a PR, states three things:

1. Scenario: the steps by which a user reaches it. Each step is one
   that users really take or really have: a key, a click, a crash, two
   devices on one session, a slow or network drive, a setting that git,
   Claude Code or tmux documents (core.splitIndex, sparse-index,
   apiKeyHelper, a profile), a cockpit option that its docs describe
   (`@cockpit_*`, docs/reference/options.md), or a tmux, git or Claude
   Code release the project will run on. A scenario made of such steps counts even if no
   one has seen it yet.
2. Harm: what that user loses. A bad experience is a loss too, even
   when no data or account is hurt: the user is confused, misled, or
   left without feedback where they expect it. So is UI that breaks or
   shows something other than the project's own UI rules say
   (README's state table, docs/status-bar.md, docs/reference/states.md,
   docs/contributing/tui-code.md): a wrong state glyph or colour, a
   line cut or misaligned, two marks that overlap, a border, tab or bar
   that shows wrong information, or a glyph outside the tier the user
   picked. So is a cost the user pays in speed or resources: a slow
   board, poller or hook, CPU that spins, memory that grows, or a
   process, pane, temp file or handle left behind each time.
3. Severity:
   - Critical: a write into the user's repo or .git that they did not
     ask for, a pane run or billed on an account other than the one
     shown, an agent's state left wrong or stuck, a freeze of the tmux
     session or a leak that grows until it runs out, or a screen that
     misleads the user into a wrong action (it moves another device's
     client, or shows a state that is not true and that they act on).
   - Major: it costs time or trust, or makes the experience worse: a
     hang, a wrong, confusing or missing message, a key or popup that
     seems to do nothing, flicker, focus that lands on the wrong pane,
     UI that draws broken or against those rules, a slowdown the user
     feels, or a leak that does not grow without end.
   - Not relevant: one step of the scenario is not one users really
     take, or nothing is lost.

Only Critical and Major become an issue or a fix, and a fix goes where
the bad value starts. A Not relevant case is one line under "Not
reached" in the PR body, with its scenario question, and nothing more.

Before you keep a finding, try to refute each step of its scenario.
Drop it when one step is not one users really take. Usually Not
relevant: a cockpit script run by hand, a value written by hand
into an option that cockpit itself writes, an invalid value the user
typed, two mistakes at once, an odd file or folder name, a clock
before 1970, a non-ASCII digit, a trigger that only a test stub or a
fault-injection walk makes, or a window closed mid-step that the user
just does again.

Checks 3 and 4 hold for every line a PR adds. They are no reason for
a PR that reworks older code for a Not relevant case.
