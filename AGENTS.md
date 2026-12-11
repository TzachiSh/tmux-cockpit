# Agent rules for tmux-cockpit

## Never experiment on the live tmux server

Do not install bindings, key-logging shims, hooks, or options on the user's
running tmux server (the attached working session). Rebinding something like
`MouseDown1Status` on the live server hijacks the user's real clicks while they
work, and logging shims flood their session.

Run every experiment on a throwaway private server and kill it after. Run the
sketch in one tool-shell call: each call is a new shell, so `$$` differs and
`$t` is gone, and a later call must carry the socket name and folder by value.

```sh
d=$(mktemp -d); t=$(mktemp -d)
env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR TMUX_TMPDIR="$t" \
    tmux -L probe$$ -f /dev/null new-session -d -c "$d" ...
# ... then:
env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR TMUX_TMPDIR="$t" \
    tmux -L probe$$ kill-server; rm -r "$d" "$t"
```

Start the server without the live session's variables (#1072). A tool shell
inherits `TMUX`, `TMUX_PANE` and `TMUX_COCKPIT_DIR` from the owner's pane. With
`TMUX` set, a bare `tmux` talks to the live server. With `TMUX_COCKPIT_DIR` set,
a server whose plugin load stops early keeps the live plugin's folder, and a
probe then runs the live scripts.

Start every tool-shell command line with
`unset TMUX TMUX_PANE TMUX_COCKPIT_DIR`, before anything in it can call tmux.
The tool shell keeps no state, so an unset in an earlier call is gone. A bare
`tmux` after the unset still uses `/tmp/tmux-<uid>/default`, the live server's
socket. So the same line also exports `TMUX_TMPDIR` set to an existing empty
folder of your own, where a bare `tmux` finds no server (#1091).
A probe that starts an agent or loads the plugin also puts a scratch `HOME` in
front of that command, never exported. With `TMUX_COCKPIT_DIR` unset, the hooks
in `examples/claude-hooks.json` fall back to `$HOME/.tmux/plugins/tmux-cockpit`,
which under the real `HOME` is the live plugin.

Never `eval`, `source` or `sed`-extract any part of `cockpit.tmux` or `scripts/`
in a tool shell: it can reach the live server and rebind the owner's keys
(#1091). Check plugin lines only by loading a whole copy on a private
`-L` server.

`TMUX_TMPDIR` must name a folder that already exists. tmux keeps its sockets in
`tmux-<uid>` under it. From tmux 3.2 to 3.8 it skips a folder that is not there
and uses `/tmp/tmux-<uid>`, the live server's folder. Give the same
`TMUX_TMPDIR` to every call to that server, the `kill-server` too. Without it,
`-L probe$$` looks in `/tmp/tmux-<uid>` and misses the server or finds another
one.

Put the unsets and the folder in one `env` call. An inner `env -u VAR` undoes an
outer `env VAR=x`, since the inner call runs last.

Start the server and every `new-window` or `split-window` with `-c` set to a
temp directory. Without it, the panes inherit your shell's cwd, which is often
the checkout, and a probe of a broken command writes files there.

The test suite already follows this: `tests/run.sh` shims `tmux` onto a private
socket, "never the user's". Add new tests there, on a private socket
registered in `SOCKS` (an `-L` name) or `SOCKP` (a socket path under the
block's own `TMUX_TMPDIR`), not against the live server.

Reading live state is fine as long as it is read-only: `list-keys`,
`show-options`, `capture-pane`, `display -p`. From a tool shell, name the live
socket with `-S /tmp/tmux-<uid>/default` for those read-only commands only. With
`TMUX` unset and the private `TMUX_TMPDIR`, a bare `tmux` finds no server and
`-L` names a private socket. `-S` skips that folder, so a write sent with it
reaches the live server too. Never write to the live server. If a write reached
it anyway, undo only that command at once and tell the owner what you sent and
how you undid it. Unset what it set with the same scope flags plus `-u`
(`set-option -gu`, `set-hook -gu`). Bind a key back to what a fresh
`-f /dev/null` server shows for it (`unbind-key` if nothing). Then ask the owner
whether their own config sets it, and to reload it if so.

## Touch only your own worktree and branch

Several Claude sessions work on this repo at once, each with its own lanes.
The owner of a branch is the first name on the opening line of its PR body.
Names after it (a coordinator, the orchestrator) are not owners. A worktree
belongs to whoever made it for that branch, and `git worktree list` shows it.

- Branch work goes in a `~/.cache/cockpit-wt/<branch>` worktree. The main
  checkout stays on `master`.
- Never `reset`, `merge`, `rebase`, commit or push in another owner's worktree,
  or push to another owner's branch. Unpushed commits live only in the owner's
  worktree, and a `git reset` there loses them.
- If the branch needs master merged in or a fix made, ask its owner: a message
  to that session, or a PR comment if it does not answer. Do not do it yourself
  unless you take the branch over as below.
- Reading is always allowed: fetching a PR's head, checking it out detached in a
  worktree you create, building and testing it there, and reviewing it.
- If the owner is gone (no session or lane answers the message or the PR
  comment), you may take the branch over. Say so in a PR comment first and put
  your name first in the PR body, then work in a new worktree you create from
  the remote branch.
- Every worktree shares one `.git`. Never run `git stash`, `git worktree prune`
  (the worktree hooks prune) or a fetch without `--no-write-fetch-head`. Fetch
  PR heads into your own refs or no ref. Add or remove only your own worktrees.

Every session shares the main checkout's `.omc/notepad.md` and
`.omc/project-memory.json`. Start each entry you write there with your session
name. After a `/clear` or a compaction, an entry without your session name is
not your state, even if it looks like it. One session took over another's PRs
by reading those entries as its own.

## Never signal a pid the hook has not verified

A pid published in a tmux option outlives the process that wrote it, and the
kernel hands that number to another process, so a signal sent to it can end an
unrelated process of the user's. Never signal such a pid, or treat it as alive,
until a check shows it is still that process: its name in `/proc/<pid>/comm`
(the kernel keeps only the first 15 characters, so compare those), or its
command line or start time where the name is not enough. The rule holds for
any option added later. `@cockpit_poll_pid` and each `@cockpit_poll_pid_<key>`
are checked by name in `poll_alive` (`scripts/lib/hook.sh`): code that reads
such a pid calls it rather than writing a new copy. Its one twin is `alive` in
`tui/src/poll.rs`, because the poller, `cockpit-tui poll`, runs the claim in
Rust, which cannot call a shell function. The poller names itself
`cockpit-poll`. `poll_alive`'s check has this shape:

```sh
case $pid in ''|*[!0-9]*) false ;; *)
    read -r comm 2>/dev/null < "/proc/$pid/comm" && [ "$comm" = cockpit-poll ] ;;
esac
```

`2>/dev/null` goes before the `<`, or bash reports a missing `/proc` entry.
The publisher unpublishes the pid on every exit path, signal handlers included.
SIGKILL and a crash still leave it behind, so the reader checks anyway.

## When you are stuck, change direction instead of patching more

You are stuck when the same bug survives two fix attempts, a fix needs another
patch on top to work, a test stays flaky, or the behaviour still differs from
what it should be after those attempts. Then:

1. Stop and write down, on the issue or PR, what you are trying to do, what you
   tried and why each try failed. Start the next attempt from that note.
2. Research before the next attempt. Use web search and prefer primary
   sources: docs, issue trackers, the source of tmux and well-known projects,
   and this repo's history. Cite a source for each claim. Look at how others
   solve the same problem, which better ways exist, and which pitfalls they
   hit and why.
3. Compare that with your approach. Come back with the options, a
   recommendation and the cost of switching. Wait for the owner's OK before a
   switch that changes the design, a user-facing option or format, or the open
   PR's purpose.

Say plainly what is uncertain. A guess written as a finding sends the next
attempt the wrong way.

## Keep one way to do each thing

Two rules are fixed for every PR, from every session and lane.

**No backward compatibility.** When a name, option, format or behaviour
changes, the PR removes the old one completely: its code, tests, docs and
comments. No alias, no deprecation notice, no shim, no branch that still reads
an older format, no fallback to the old path. An old way kept "for one release"
stays for years and doubles every later change.

**No rollbacks.** A merged change is never reverted and no branch is
force-pushed. Get it right before the merge: a small PR, the proof that
check 6 below asks for, a reviewer's verdict at the exact head, and CI run on a
merge into the current master. If master goes red anyway, every merge stops
until the next PR fixes it, with a test that fails without that fix. A red
row that a rerun turns green is a flake: file it as an issue, and merges go
on. On your own open branch, a new commit that undoes an earlier one is fine,
and so is dropping an unpushed commit: nothing merged is undone. Once a commit
is pushed, fix it with a new commit, never an amend or a rebase.

A reviewer checks each PR against this list and names each failed check by
number in the verdict:

1. **One purpose.** The title names one change, and every file in the diff is
   needed for it. A rename or refactor is its own PR.
2. **The old way is gone.** `git grep` for the old name, option or format
   finds only a test that asserts it is gone, or a line that records why it
   was retired. The grep also follows each holder of the name: a variable or
   option set to it, or a function that prints it (`SLOT` and `poll_slot`
   hold `@cockpit_poll_pid`). Literal and held uses are counted apart, and a
   "none" names the holders checked.
3. **No new fallback.** When the first way to get a value fails, the code
   errors or says so. A second path that quietly takes over (an older value,
   a cached copy, another source) is a fallback, even when a comment documents
   it, and even when it sits in a helper the PR newly calls. It
   stays only if the issue or this file allows that exact path.
4. **One flow, one place.** A rule (which folder a pane works in, whether a pane
   runs Claude Code, how a path is quoted) lives in one function, and the PR
   calls it instead of writing a second copy. The reviewer names the grep
   that found it.
5. **No dead code.** Every function, option and helper the PR leaves behind
   has a caller, and every test it adds runs in CI. No commented-out code.
6. **Proof.** A PR that changes behaviour commits a test that fails without
   the change when run the way CI runs it. For each branch or value the change
   adds, the PR body names a mutant (a small hand edit that breaks it) and the
   test it turns red. A rename, refactor or docs PR changes no
   behaviour: its proof is the same CI totals as master, with no test edited
   beyond the rename.
7. **Small.** The reviewer can read the whole diff in one sitting. If not, it
   is split before review.
