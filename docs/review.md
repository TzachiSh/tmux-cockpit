# Review

## Review the agent's changes

`prefix + r` opens the board; `r` on a row opens that agent's diff in
[revdiff](https://github.com/umputun/revdiff), inside the board's popup. You
comment on lines there, and nothing reaches the agent until you press `d` at the
prompt that follows. revdiff is required: without it `r` says
`cockpit: a review needs revdiff. Install it: github.com/umputun/revdiff` and opens nothing
([install](install.md) has the steps).

revdiff's frames, file list and status line take cockpit's [colours](status-bar.md), the light set
on a light terminal. The colours of the diff itself are revdiff's, on a light terminal those of its
light theme, `catppuccin-latte`. A theme or a colour that you set in revdiff's config file, or in
`REVDIFF_THEME`, `REVDIFF_CHROMA_STYLE` or a `REVDIFF_COLOR_` variable, wins. Set the text and the background of
the selected file together. A role that you set to a colour's name, not to `#rrggbb`, is left to
revdiff. A role that is empty or has a space in it leaves all nine colours of frames, list and status line to revdiff.

The board lists every agent pane, on every session, blocked ones first. Each row
says when its changes wait for a review (`◆`), so
"which of my agents needs my eyes" is answered without visiting each pane.

The tree a row diffs is the pane option `@cockpit_dir` when it names a
directory, else the session transcript's newest `cwd`, else the pane's cwd.
`r` reviews that same tree: tmux-review asks `cockpit-tui workdir %N` for it
for every pane and takes its answer (#2467): for a pane that is no agent's, its
`@cockpit_dir` when that is a folder, else its cwd. When the call runs past its
bound, exits with any status but 0, 3 and 4 (an older board's exit 1 among them),
or prints anything but an absolute path, tmux-review reviews nothing and says `the pane's folder
took too long to read. Is its drive slow? Try again` or `cockpit-tui is too old. Run make tui in
<folder>`: in a message on the board's client for `r`, on stderr with exit 1 for
`--request` and with exit 4 for `--dir` (#2640). A binary that is missing, will
not run, does not answer
`--version` within 2 s or is below `TUI_MIN` is not asked, nor is any with no `timeout` on PATH:
tmux-review says `tui_refusal`'s
line on stderr and exits 5 in every mode that reads a pane (none, `--delta`, `--request`,
`--dir`, and `--loop` when it has a pane), and reviews nothing. `--deliver` exits 5
too, and says the line to its client in a message that names where the comments are kept, as
its other refusals do. The
call is bounded by `timeout 3`. An
agent pane with no session id is the one case left apart: `workdir` does not run
`claude agents` to find its transcript, so it gets its launch dir, where the
board's row may show the transcript's tree. An agent that made its worktree by hand
(`git worktree add` from the main checkout) keeps its process, and so its cwd,
in the main checkout and drives the tree with `git -C`, so its row would read
clean master. One line from the agent fixes that, and every reader (the board,
`--delta` for the Stop hook's ◆, `prefix + i`) follows it:

```sh
"$TMUX_COCKPIT_DIR"/scripts/agent-state dir ~/.cache/cockpit-wt/my-branch
```

It sets the pane's `@cockpit_dir` and, in the same tmux call, `@cockpit_folder`, the name of
the folder the board then picks, which the tab, the border and the board show
(`cockpit-tui workdir --set`). A raw `tmux set-option` of `@cockpit_dir` publishes no
name, so the tab stays on the old folder until the agent's next move. A folder that is not an
absolute path to a folder that is there, or that holds a control character, is refused: exit 2,
one line, and nothing set. A board older than the plugin gets `run make tui` and exit 1.
Run it as a command of its own, after any `cd`: the `CwdChanged` hook that follows a `cd` sets
`@cockpit_dir` to the new cwd.
The value lasts until the session ends: `SessionEnd` puts back the `@cockpit_dir` the
session started with ([reference/states.md](reference/states.md#working-tree)), unless
that folder is gone. Then the dir stays unset and the client gets one held message.

`EnterWorktree` and `claude --worktree` need none of this. They move the
process itself, and the cwd is the tree.

From an **agent pane** the board opens with that pane selected, so `prefix + r`
there is one `r` from its review. Finishing a review returns to the board, on
the pane you just left; `q` is the way out.

The review diffs the **git root of that tree**. `prefix + i` on the pane shows
that root, a review the agent requested names it in the popup title, and a
delivered batch says `Paths are relative to <root>.` An agent that edits another
worktree by absolute path from a main-checkout pane is reviewed on the wrong
tree, and each of those shows the root, so a wrong one is how you notice. The
fix is workflow, not the plugin: an agent that works on a branch lives in that
worktree, which is what the `WorktreeCreate` hook above arranges for
`claude --worktree` and `EnterWorktree`.

The board opens in a popup. `set -g @cockpit_review_window on` opens it as a
real window (`new-window -n board`) instead.

The order is that question's answer: who waits for
you first (see the board's own docs). A blocked pane is listed even with a clean
tree. There is nothing to review there, only someone to unblock. The row has
the agent's name, and the project where two agents share a name. The part over the list has the branch, the folder and
the changes of the agent you are on, and `i` lists the files.

The review mark `◆` is a finished diff nobody has read yet (the `Stop` gate flagged it), and stands in the place of the
row's `✓`. A tile also has `↵`, a review already pasted into that pane and not yet sent. Without them the board keeps sending you back to a pane you
have already been through.

`◆` is written by cockpit-tui's hook, its review-gate plugin under `agent-state
sub-reconcile`, the `Stop` hook (#2112), at the turn boundary where the agent
finishes: it sets `@cockpit_review = pending` when `tmux-review --delta` finds the
pane's tree still differs from its review base, in the same tmux call as the turn's
`done`, and recounts `◆N` in a tmux call of its own after it, as two sums in one call pass the
16384 bytes tmux's client takes. A `Stop` that hands a queued review over flags nothing, and the
pane ends `running`, as the review starts another turn. The same plugin drains the queue in the
same process, before the `◆`: it knows a queued review by `@cockpit_review_queued` in its one
read, and the drain's first call decides inside tmux whether the option still names that
review. A buffer gone while the option is still set is a lost hand-over: the plugin says so and
flags the pane as for a `Stop` with nothing queued. The plugin's grant is the
`Stop`'s, on the pane's options, the sums, the board's wake and `review/`. When tmux refuses
the first call, the hook fails with tmux's words and sends no recount, which only reads what
that call wrote. A `--delta` that cannot tell, or gives no answer within 4 s, leaves the mark
and puts why in `@cockpit_review_err`, said once when it changes. A `Stop` paused on background work, a
subagent, shell, monitor or workflow task still running, is no such boundary: the
mark stays as it is until the `Stop` of the turn after the last of them wakes the
session. The mark clears when the agent starts working again,
when that diff goes empty at a later `Stop`, or when you approve
with `a`. The same step marks the window's tab with `◆` and recounts `◆N` in
`#{E:@cockpit_fleet}`, which tells you how many finished agents nobody has read
across every session, attached or not. Nothing polls, and a redraw still runs no shell.

In a checkout two agents share, a pane's `◆` leaves out a file that only the other
agent wrote. On `PostToolUse` of `Edit`, `MultiEdit`, `Write` and `NotebookEdit`,
cockpit-tui's hook, the writes plugin under `agent-state post-tool`, appends the file to its
session's list,
`$XDG_STATE_HOME/tmux-cockpit/writes/<session_id>` (`~/.local/state` if not absolute), each line
the call's microsecond, a tab and the absolute path the tool was given. A
file is left out of a pane's mark only when the pane's own session has no line for it, and
another session has a line newer than the file. That other session must also be live,
meaning a pane of the server holds it in `@cockpit_session` and runs it, by the rule of
`cockpit-tui panes`' `runs` ([command reference](reference/cli.md)): a claude that died and left
its pane to codex counts for nothing (#1719). The
pane's own line counts whatever its time, since its edit may still be in the file. A file no
session holds, such as one a Bash command or a person wrote, one written again since, or one
deleted, flags every pane on the tree. A path is matched as the tool was given it, so a file
reached through a symlink is no session's. `SessionEnd` drops the session's list, and any list
unwritten for 7 days, when `writes/` is a private folder (`store::present_dir`).
Under Claude Code's env scrub both hooks take the state folder from the tmux server, so
the list is where `tmux-review` reads it too.

The review is revdiff on the tree, untracked files included, against the base in
force (see `b` below). revdiff's own keys apply there, and `?` lists them: you
comment on a line, a whole hunk (put the word `hunk` in the comment) or a whole
file (`A`), `q` quits and keeps what you wrote, `Q` quits without it, and
the comments you had stay unless you delete them at the question below. Comments
kept from an earlier round are loaded into it, so it shows what you
have. When revdiff exits 10 (comments are left), what it wrote replaces the
comments it showed, so those you deleted there are gone. revdiff exits 0 both when
you delete every comment it showed and press `q` and on `Q`, and it cannot say
which, so when it showed any the popup asks whether to keep them.
`Keep` is lit, `y` deletes them, and both go on to the question below. When it
showed none, exit 0 asks nothing. `x` at the question below discards every comment. Any other exit ends the
review with `cockpit: the review closed with an error: <its first stderr line>. Your comments are
kept`, and the comments you had stay.

Only your own answer or a delivery removes a comment (#3363). revdiff leaves out a
kept comment whose file or line has no changes any more, for example since the
agent committed it, and names it on stderr. Such a comment stays, with its quote,
and the question below says how many there are:
`1 of them wasn't shown: its place has no changes now.` A stderr line
that the review does not know, as from another version of revdiff, keeps every
comment that did not come back, deleted ones too, and the question says so. When
the review cannot read what revdiff wrote, or cannot save it, that file stays as
`comments.md.unsaved.<n>` in the review's folder, and a message names its path.

A review can also be cut off: the terminal closes, ssh drops, the client detaches or
tmux ends (#3367). revdiff then writes your comments to a history file, and the review
stays until it has, for 10 s at most, and takes them in as after `q`. So the next
review shows them, and what you deleted in the round that was cut stays deleted, unless
you deleted all of them. A history file that could not be taken in is kept as an unsaved
file, and the next review says
`cockpit: your comments are kept in another file: <path>`. Two things are lost: words
you had not ended with `Enter`, or not saved in an editor, and that round's comments when
revdiff itself is killed, by `kill -9` or `Ctrl-\` in an editor opened from it, or the
machine goes down. A cut at one of the questions changes nothing.
An agent's `--request` whose popup is cut exits 0 with nothing on stdout, and your comments
stay for the next review.

Each comment is stored with the line it points at quoted: the quote it already
had for that anchor, else the line as the tree has it now (for a `-` line, as the
base has it). The quote, not the line number, is what the agent finds the spot
by after it edits again.

When revdiff closes, the popup asks what now. Its first line names the base
(`After the review since last review`), the next says how many comments are
not sent yet, and each answer has a row. `Leave` is lit, `↑` and `↓` move, `Enter`
takes the lit row, and each row has a key of its own. A tap lights a row, and one
more takes it:

| key | when | what it does |
|-----|------|--------------|
| `l`, `q`, `Esc` | always | leave, and the comments stay |
| `d` | there are comments | deliver the batch to the agent's pane, which the row names |
| `a` | there are no comments, and none that could not be read or saved just now | approve what you just read (below) |
| `r` | always | open revdiff again, on the tree as it is now; with comments and no changes, ask again |
| `b` | another base holds | switch to the next base and open revdiff again against it |
| `x` | there are comments | discard them, after one more question, where `No, go back` is lit |

Any other key does nothing, nor does one from the table outside its "when", or
one that was typed or pasted before the question could be read. `?` or `F1`
lists the keys. Leaving keeps the comments on disk:
`prefix + r` and `r` on that pane pick the review up where you left it and say
`cockpit: 2 comments from your last review, not sent yet`. A review opened on a tree that does not
differ from its base never starts revdiff. With no comments it ends with
`cockpit: no uncommitted changes in <dir>`. With comments it asks the question
above at once, with the line `There are no changes now.` A diff that cannot be read at all (no private temp dir, or a blob git
cannot read) is not a clean tree: the review ends with `cockpit: no review, git failed in <dir>. Run
git status there to see why`, keeps the comments, and an agent's `tmux-review --request` gets `no
review opened` and `could not read the diff in <dir>`, status 1. A git read that fails ends the same way, never read as an answer: a
review base it cannot read, a big-file list and a repo it cannot read give you the same line, and
`--request` the read that failed. A removed
line git cannot read is quoted as `[cockpit: git could not read this line]`, and
on `a` a HEAD git cannot read gives `cockpit: not approved, git couldn't save it. Run git status,
then approve again`. The Stop hook's ◆ then stays as it was: such a failure neither sets
nor clears it. The same holds for a pane whose work dir cannot be found (status 2),
when tmux-review cannot run at all, and when it cannot load, under bash older
than 4 or with a library that fails (status 3), with no state folder, or under
Claude Code's env scrub with no tmux server answering (status 4),
and with a board that is missing, will not run, does not answer `--version` within 2 s or is
below `TUI_MIN`, or with no `timeout` on PATH to ask it with (status 5):
only a tree with no difference,
or a work dir outside any git tree, clears the ◆.

**Big files are counted, not hashed.** To tell whether a file changed at all
git hashes the whole of it, about 100 ms at 32 MB and 26 s at 1 GB. So when the
cockpit asks whether a tree changed, a changed or untracked file over **32 MB**
is kept away from git and counted as one binary change instead, though a
tracked file whose size did not change is still hashed once, so git can tell it
changed. The file itself is untouched, and the tree still counts as dirty
because of it, so a pane whose only change is a big file stays on the board and
its review still opens. revdiff runs its own git, so each such file is passed to
it as `--exclude=<path>` and is not in its file list; `a` leaves it out of the
checkpoint, which keeps the version already in the index, and writes no copy of
it into the object store. Under a branch or since-last-review base the same
goes for a file the branch committed or deleted whose blob on either side is
over 32 MB, changed in the worktree or not. Git reads only its size. Under
any base, so does a tracked file whose committed or staged blob is over 32 MB
when the worktree deletes it, shrinks it or stages a smaller one. A
command-line `--exclude` replaces revdiff's own exclude list, so while a big
file is present the cockpit passes that list on too, taken where revdiff would
take it: the `exclude =` lines of its config file (`$REVDIFF_CONFIG`, else
`~/.config/revdiff/config`), and only when that file names none,
`REVDIFF_EXCLUDE`. A config file revdiff would reject adds nothing. A quoted
entry holding a backslash escape is skipped, and so is an entry over 4096
bytes, longer than any path Linux allows. Either still keeps
`REVDIFF_EXCLUDE` out, as in revdiff. revdiff cannot exclude a big file
whose name begins or ends with whitespace. If that file is untracked, the review
shows no untracked files at all. If it is tracked or committed on the branch,
revdiff may diff it in full (at startup if it is first, or when selected), so
revdiff is not started: the popup says
`cockpit: no review: a large file's name starts or ends with a space. Rename it`
and closes with any comments kept. An agent's `--request`
then exits 1 with that reason on stderr, not the 0 of a finished review. Put
core dumps in `.gitignore`, as git's own templates do, and the review never
sees them at all.

**`b` picks what the diff is taken against.** The base is the first of three
that holds: the checkpoint `refs/cockpit/reviewed/<branch>` when a review of
this branch was approved (only what moved since), the merge-base with the
upstream (else `origin/HEAD`'s branch, else `main`, else `master`) when that is
not `HEAD` itself (the branch plus its uncommitted work),
else `HEAD` (today's uncommitted view). An agent that commits as it goes stays
on the board that way instead of dropping out of it the moment it commits. `b`
at the prompt cycles the bases that hold, the prompt's first line names the one
in force (`After the review since last review`), and the choice is kept beside the
comments (`comments.md.base`), so a resumed review reads the same diff it did
before, and so does the `Stop` hook's `◆`.

**`a` approves what you just read.** It writes that tree, untracked files
included, to `refs/cockpit/reviewed/<branch>`, clears the pane's review mark and
removes the review directory:
`cockpit: review approved · the next one shows only what changed`. The next
review of the branch diffs against it, so it shows only what the agent changed
after you looked. In a sparse checkout the diff and the tree both take an
untracked file outside the cone, so you never approve a file the diff did not
show.

The review and `a` need git 2.34 or later, in every repo, sparse or not: both
add with `--sparse`, as the board's count does. An older git refuses the
option, so the review and `a` say that git failed, as above.

The review runs nothing a repo's config names, revdiff's git included: no fsmonitor, hooks,
filters, textconv or external diff, and no git inside a submodule or an embedded repo, whose own
uncommitted changes it leaves out (a moved commit still shows). A file a repo shows through
textconv, such as a docx or a sqlite file, shows as git sees it, a binary file or plain text, as
cockpit's own git diffs show it. This holds in git repos only: in a folder with both `.jj` and
`.git`, revdiff reads the jj repo, and jj runs what its config names. "No hooks" covers the
hooks a repo's config names too, which git takes from 2.54 on: the review switches each off by
name (#2895). An editor you open from
revdiff gets the same guarded git first on its PATH: it runs no hooks, and its git calls have
cockpit's short time limits.

`a` is offered only with no
comments left, since approving a batch nobody sent would throw it away: deliver it with
`d` or discard it with `x` first. Before the repo's first commit there is
nothing to approve against, and `a` says so.

That ref outlives the branch. `git branch -D` and `git worktree remove` both
leave it standing, so a branch deleted and recreated under the same name
inherits the old checkpoint. Nothing collects them. The purge is:

```sh
git for-each-ref --format='%(refname)' refs/cockpit/reviewed | xargs -n1 git update-ref -d
```

A comment lands as:

```text
## scripts/tm:43 (+)
> the quoted fragment
use errors.Is() instead of direct comparison
```

anchored to the line's own **quoted text**, not a bare number, so it still
points at the right spot after the agent edits again. A bare line number
would not survive that. A comment containing `??` is a **question**: the
composed header tells the agent to answer it in chat, not to edit for it.

**Delivery is two steps, never one.** The finished batch lands **typed but
unsent** in the agent's pane (one bracketed paste, never an Enter), and a
human presses Enter there to actually send it. Live-verified on tmux: the
pane shows the pasted text sitting at the prompt, unexecuted, with and
without a trailing newline on the payload. Over 2048 bytes it lands as a
pointer to a `0600` file in `$XDG_RUNTIME_DIR` instead, so a long review is
not a wall of text typed straight into the agent's own prompt. A pane that is
scrolled back jumps to its end for it, and a selection there is gone.

**A delivered review is a state, not a flash.** The notice naming the target
pane stays up until the next message rather than blinking away in 750 ms,
and the pane itself is marked `@cockpit_review = sent` for as long as the
review sits there unsent. `prefix u` walks to those panes after the ones
whose agent is blocked on you, so a review you pasted and then forgot is
still reachable by a keypress instead of by memory. The mark clears the
moment the agent starts working again (pressing Enter is what fires the
prompt's hook, which writes `running`), so it never outlives the thing it describes.
A turn Claude Code starts on its own, such as a prompt queued earlier or a task
notification, writes `running` at its start too (#2799), so a review pasted
there and not yet sent loses its mark then.

**A delivery into a busy pane is queued, not refused.** When the target is running or sitting on a
permission prompt, nothing is pasted: the composed review waits in a tmux buffer, `cockpit-review-N`
for pane `%N`, and the pane is armed with `@cockpit_review_queued`, which names it. The review-gate
plugin under `agent-state sub-reconcile` hands that text to the agent at its next turn end as
`hookSpecificOutput.additionalContext` on stdout, which the transcript shows as Stop hook feedback
rather than a hook error. The hook hands it over only once tmux deleted the drain's copy of it, so a
queued review is handed over once and never repeated. A review of over 2048 bytes is pasted as a
pointer to a file, but the queued text is the whole review. It costs no keystrokes: no paste, no
Enter, no focus change, and the turn boundary is the hook itself. A queued review whose buffer is
gone by then, as a `delete-buffer` or a server's restart leaves it, is lost: the drain says so on
the pane's client, by the pane's label, or its id and why tmux gave no label. The drain takes the
review in two tmux calls (#2817). The take checks the option and, in the same call, points it at a
copy of the buffer named for this drain and prints it, so a review that a paste or a newer queue
takes meanwhile is neither said lost nor deleted. The release deletes that copy, then unsets the
option while it still names the copy, so a review queued since keeps its option. The text is handed
over only when tmux answered the release. A take tmux does not answer within 2 s leaves the review
for the next Stop, even when tmux runs it late. A release tmux does not answer hands nothing over,
and the line says that your review may be missing, as tmux may still run it and delete the copy. It
says the same when another Stop or a session's end took the copy first.
[Troubleshooting](troubleshooting.md) lists each line.

With another agent in front than the claude whose state the pane holds, as a codex started after
^Z, a delivery pastes for the agent in front whatever that state is (#2976). A review queued for the
claude stays queued, for its own next Stop.

That drain is the hook's job and nothing else does it. An observed or `off` review-gate plugin,
or `COCKPIT_READONLY`, drains nothing. Without `agent-state sub-reconcile` installed
(`install.sh --hooks`), a delivery into a busy pane still archives
the batch to `delivered.md` and still queues the buffer, but nothing ever reads
it. Install the hook, or deliver again once the pane is idle.

A `Stop` hook does not fire on a user interrupt (Esc). A review queued for an
agent you interrupted therefore waits: nothing hands it over early, and it
lands at the end of the agent's *next* turn, after whatever you prompt next
has already run. `prefix + r` on that pane does not paste it. It opens a fresh
review of the same tree.

A second review delivered to the same pane before the agent stops replaces the
queued one: the pane has one buffer name, so the agent is handed the newer batch.
A review pasted into the pane once it is idle drops a queued one the same way.
Both are in `delivered.md`. `a` on a later round ends the review directory but
leaves a still-queued review alone. The review you already sent is in flight,
and it still lands at the agent's next `Stop`. A session that ends or starts in
the pane deletes its queued review. `agent-state request off` unsets the option
and leaves the buffer.

tmux can also fail to start the delivery on a stalled machine. Cockpit sees that and asks again, up
to three times in all. After the third the client shows `cockpit: review not sent, comments kept.
Review again to send it. tmux didn't start it`, with where the comments are and how to send them, and the next review of the pane picks them up
too. When tmux itself fails, the message says to look in the pane before sending it again (#2954).

Delivery can still be **refused**: the target is not an agent pane, or is not a
pane id at all, or tmux neither pasted nor queued it, as when the queue stops
before the review is in place, or when tmux cuts its choice between the two each
of the three times the delivery asks (#2948). A busy one is not a refusal, it is
the queue above. When tmux does not answer whether the pane runs an agent, or
cuts that answer at each of three reads, the delivery is refused too, and the message says that tmux
didn't answer (#2945). When tmux does not answer whether
it pasted or queued the review, or cuts that answer at each of three reads, the
delivery cannot tell: the paste may have landed, so the message says the review
may already be in the pane or queued for it and to look there before sending it
again, and a queued review stays in place.
A queue mark left with no buffer under it and no staged buffer, as when cuts end
both of its unsets in a paste, cannot be told either: the mark goes and the
message is the same. That message
and a refusal keep the batch: the comment store is left on disk, and the message names it
along with the `--deliver '' <pane> <store>` that re-sends it, spelled with the
script's own resolved path, not a bare `tmux-review`, so it pastes back even
from a plugin-only install where nothing is on `$PATH` yet. Each of `--deliver`'s lines goes to
the client its first word names, the one whose key ran the review (#2630); the `''` the
message spells is no client, so a delivery run by hand says its lines on the terminal's stderr.

The paste is gated a second time inside tmux, in the same command-queue item,
because the shell's own check is a ~50 ms-stale snapshot: a pane that stops
being an idle agent inside that window takes the queued arm rather than the
paste. A pane that is gone by then takes neither arm, and the store is kept
for the by-hand re-delivery.

What this deliberately does **not** do, and why:

- **Nothing approves by default.** Closing revdiff never approves, and Enter
  at the prompt leaves. Approval is its own key, `a`, offered only when no
  comment is left, after you have been through the diff in revdiff.
- **Never sends Esc to the agent, never auto-submits.** Esc kills whatever
  the agent is mid-tool on, destroying in-flight work. Typed text plus a
  human's own Enter lands at the next turn boundary instead
  (claude-code issue #63190).
- **No review daemon, server, or port.** What *does* outlive the popup is
  one directory per review under
  `$XDG_STATE_HOME/tmux-cockpit/review/<socket>-<pane>-<server>-<root>/` (`~/.local/state` if not absolute),
  where `<socket>` is the path of the tmux server's socket, as two servers can have a pane of one
  number, and `<server>` the pid and the start of the server's process, as a pane number comes
  again after tmux restarts,
  created `0700`, holding `comments.md`, the base `b` chose
  (`comments.md.base`), revdiff's history while a review runs, the batches already delivered
  (`delivered.md`). It exists so a dropped SSH client,
  which tears down a client-owned popup, cannot take a twenty-comment review
  with it: `prefix + r` on the same pane resumes it, with every comment you ended with `Enter`.
  It lives until `a` approves the review or you discard it with `x`. `x` drops
  the comments, and the directory goes with them unless an earlier batch's
  `delivered.md` is in it. A delivered batch leaves `delivered.md` standing, and a
  refused delivery keeps the store and names it in the message. cockpit never removes a
  `comments.md.unsaved.<n>`, also not on `a` or `x`, and the directory stays while one is
  in it: delete the file when you have what you need from it. `prefix + i` prints the
  directory for the pane you are on, with how many comments are not sent yet and
  how many are delivered.
  After tmux restarts no pane loads a review of the server before, as its pane is gone. The
  directory stays where it is, with its `comments.md` as plain text: `ls -t` in
  `~/.local/state/tmux-cockpit/review` lists the newest first, and `cat` reads one. A review
  begun before the name had the server in it (#3428) has no `<server>` in its name. The server
  that wrote it still loads it, when that server started before 2027-01-15 and the pane has no
  directory under the new name. In every other case, and after a restart, it stays on disk in
  the same way and no pane loads it.
  There is no garbage collector; `rm -rf ~/.local/state/tmux-cockpit/review`
  is the purge.
  The spillover file an oversized review lands in is the delivery vehicle,
  not a store. The OS tmpdir is the only garbage collector it gets, the
  same as everything else this plugin writes.
- **Every comment carries `path:line` and the quoted source line**, never a
  line number alone. A bare number goes stale the instant the agent edits
  again, the same staleness that makes a GitHub review comment "outdated"
  the moment the diff it anchored to moves.
- **Delivery is a batch, never a comment at a time.** Nothing reaches the
  agent's pane until `d`: one paste per review, not a stream of small
  interruptions while you are still deciding what you think.
- **Never selects, creates, or focuses a pane as a side effect.** Delivery
  targets `-t <pane>` and leaves focus alone, since tmux focus-stealing has
  raced and corrupted concurrent pane input before.
- **Never `send-keys` for the review's own text.** The body goes through
  `load-buffer`/`paste-buffer` only. `send-keys` is reserved for the Enter a
  **human**, never this script, presses.

**The agent can ask.** `install.sh` links every `skills/*` dir into Claude
Code's `skills/` (`$CLAUDE_CONFIG_DIR/skills` when that is set, else
`~/.claude/skills`), so `/cockpit-review` (or "get this reviewed") runs
`tmux-review --request` from the agent's own pane: one popup, the same
loop, and the batch comes back as the tool's result (exit 10) instead of a
paste. The popup opens, by name, on the most recently active client attached
to the agent's session that is not in control mode (#2630). tmux 3.8's
`list-clients -O activity` sorts the clients by activity time to the microsecond,
and an exact tie goes to the first by name. With no such client, `--request` says
so and exits 1. So it does when tmux refuses the popup, with tmux's words (#2629), or `@cockpit_popup_width` or
`@cockpit_popup_height` is no size, and when no review popup ran, most
likely because a popup is already open where it would show, which tmux turns
down with no words (#2768). Then the agent asks the human to close that popup,
or to finish it if it is this review, and runs `--request` again only when
they say so. A call that opens no popup leaves a review folder that was already
there, and what it holds, as a review still open whose launcher died. `a` there approves as anywhere
else. `tmux-review -h` lists each exit code of `--request`, and the skill
says what the agent does on each.

You can also leave a requested review for later: `l` at the prompt keeps the
comments and `--request` returns 0, so the agent carries on with nothing
in hand. Running `/cockpit-review` again resumes exactly those comments.
