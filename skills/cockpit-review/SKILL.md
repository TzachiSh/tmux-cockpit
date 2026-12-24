---
name: cockpit-review
description: Ask the human for a code review of this pane's changes through the tmux-cockpit review popup, then act on the comments. Use when you finished a piece of work and want it looked at before going on, or when the user says "review this" / "get a review".
allowed-tools: Bash(*tmux-review*--request*), Bash(*/scripts/agent-state dir *)
---

If the tree you work in is not your cwd (a worktree you made with `git
worktree add`, driven with `git -C`), say so once first, or the review shows
the wrong tree:

    "$TMUX_COCKPIT_DIR"/scripts/agent-state dir <path-to-that-worktree>

Run it as a command of its own, after any `cd`: the hook that follows a `cd` sets it to the new cwd.

Run this, with a long timeout (the human is reading and annotating, so do not
poll, do not retry, do not run anything else meanwhile):

    "${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}/scripts/tmux-review" --request "$TMUX_PANE"

Read the exit code:

- **10**: the review is on stdout. Follow its header: answer every `??`
  question in chat first, then make the edits in one pass, disagree out loud
  where a comment is wrong, and end with one close-out line per comment
  (`<path>:<line> — done | skipped: <reason>`).
- **0**: the human pinned nothing, or left the review for later (their
  comments stay pinned, and running this again resumes them), discarded, or
  approved. Say so in one line and continue with what you were doing.
- **1**: the popup could not open (no client that can show a popup is attached
  to the pane's session, tmux refuses the popup, no review popup ran, most
  likely because a popup is already open where it would show, the pane is
  gone, no session dir could be made),
  revdiff is not installed or failed, git refuses the repo, or no review could
  be opened (the reason is on stderr).
  Report stderr verbatim. Do not retry, except when stderr says no review popup
  ran: ask the human to close the open popup, or to finish it if it is this
  review, and run this again only when they say so. Never close it yourself.
- **2**: `$TMUX_PANE` is empty or not a pane id, as outside tmux with the env
  scrub off (with it on, that run exits 4), or a `-p` given before `--request`
  is not a pane id. Report stderr verbatim. Do not retry.
- **3**: tmux-review could not load: it found bash older than 4, or one of its
  libraries failed. Report stderr verbatim. Do not retry.
- **4**: there is no state folder to keep the review in. Neither
  `XDG_STATE_HOME` (under the scrub, the tmux server's global one) nor `HOME`
  is an absolute path, or, under the scrub, no tmux server answered when asked
  for its folder. Report stderr verbatim. Do not
  retry.
- **5**: no cockpit-tui runs, or the one there is older than the plugin
  needs (the reason is on stderr). Report stderr verbatim. Do not retry.

If the command timed out, the popup is still open and nothing is lost: wait
for the human to tell you the review is done, then run the same command
again: it resumes the pinned comments, and their `d` at the prompt hands them to you.
