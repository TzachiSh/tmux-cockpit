# Using the board

This page is how to use the board, `prefix + w`: open it, read a row, open an agent,
the tiles, the info screen and the board as the review queue.

`prefix + w` opens every agent pane in one list: who waits for you first, then who runs, then who is
done. A row has the state glyph, the agent's name and session, what it is doing and how long it has
been doing it. `v` swaps to the tiles, one live `capture-pane` per agent.
`Enter` opens the agent you are on and closes the board. The popup's border
names the open view: `Board`, `Keys` for the help, `Info`, or the question before a kill or a restart, `Kill server?`. `/` narrows the list as you type, over the session, window, title,
state word and last line; `Enter` keeps the filter and `esc` clears it.

See [the board screen](#the-board) for what it looks like.

It is the plugin's required binary, `bin/cockpit-tui`, fetched by `install.sh`
(or by `scripts/tui-fetch` by hand, or built with `make tui`, Rust >= 1.88).
Without it the binding prints one message and exits 0.
The board is the fleet view: every agent pane, in the list or the tiles, and
the one place to act on them, one agent at a time.

The board renders and decides. It never acts. It writes one line,
`<verb> <pane-id>`, and `scripts/cockpit-board` carries it out. Opening a pane is its own
`switch-client`, `select-window` and `select-pane`. `r` runs `tmux-review`, `f` runs
`cockpit-panel` and `L` runs `tm -r`. `m` runs `cockpit-tui accounts switch` and `R` runs
`cockpit-tui resume restart`. `x` is the script's own checks and tmux calls. So is `o`, with
the [resume rules](layouts.md#resume-rules) from `cockpit-tui resume`.

After `r` the board comes back on the same agent, and so it does after `R`, `m`, `o`, a cancelled `L` and `v`. When that agent
is done by now, the done agents show on this board, and the choice kept for the next one stays as it is. After a kill it comes back on the next agent on screen, or the one before
when the last was killed. A review leaves no note: the client's
status line says its outcome. `f` ends the board: it opens the pane, and the panel over it
(#3062). A failure
(`✕`) stays until a key. `i` never leaves it: the pane's info draws over the board.
`@cockpit_board_return off` makes every action that comes back one-way (review, kill,
resume, switch, restart and a cancelled `L`, the layout saves), except that a `✕` note brings the
board back once to show it (#2583). The last selection, whether the done agents show, whether the live side does, and a kept filter are kept in
`$XDG_STATE_HOME/tmux-cockpit/board.state` (`~/.local/state` if not absolute), so the next
`prefix + w` opens the same way.

A pane that shows a background job (the agent view, `claude attach`) runs no
hooks of its own: the poller gives it the job's state, and the board
draws the bound job's name, `→ <job>`, right after the pane's own name (#460). `@cockpit_bg_poll off`
turns the poller off; [docs/reference/states.md](reference/states.md) has the
bind rule.

Options: [docs/reference/options.md](reference/options.md). The panel's screens:
[docs/panel.md](panel.md). `tm`, layout saves and resume: [docs/layouts.md](layouts.md).
The list picker: [docs/pickers-and-menus.md](pickers-and-menus.md#the-list-picker).
The engineering rules:
[docs/contributing/tui-code.md](contributing/tui-code.md).
The board's states: [docs/reference/states.md](reference/states.md#states).

## The board

The list, shown here 100 columns
wide: 13 agents, the first `▲` selected. `w` opens the [live side](#the-live-side) beside it at 96 columns and over.

```
┌─ Board  2 waiting for you · 1 failed · 5 running ────────────────────────────────────────────────┐
│ Waiting for you                                                                                  │
│▎1 ▲ server · api       Ask      Do you want to run npm test?                                ◆ 4m │
│ 2 ▲ docs · web         Ask      plan ready: approve?                                         38s │
│ 3 ✕ terraform · infra  Failed   terraform plan: state lock held                               6m │
│                                                                                                  │
│ Running                                                                                          │
│ 4 ● tests · api        Run      cargo test --workspace                                        1m │
│ 5 ● migrate · api      Edit     migrate.rs                                                   22s │
│ 6 ● dns · infra        Run      dig +short api.internal                                       9s │
│ 7 ● train · ml         Run      python train.py --epochs 40                                  41m │
│ 8 ● ui · web           Run      pnpm test Board                                         ⑂main 3m◂│
│                                                                                                  │
│   ✓ 3 done (◆ 2 to review) · 2 idle                                                         Show │
│──────────────────────────────────────────────────────────────────────────────────────────────────│
│  ▲ server · api:0 · question 1 of 2                                                              │
│  Do you want to run npm test?                                                                    │
│  Yes · Yes, and do not ask again · No                                                            │
│                                                                                                  │
│──────────────────────────────────────────────────────────────────────────────────────────────────│
│  Enter open  a answer  w show live  d show done  f panel  i info  ? keys  esc close       1 of 8 │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

The board is drawn in the frame that all of cockpit's screens share: one border, the rows, and the key line. The border
says `Board` and then how many are waiting for you, how many failed and how many run, all of the board's agents counted.
In a window of its own no popup border stands around it, so its first row says the same. Where the counts do not fit,
those that run drop first, then those that failed, then those that wait, never a cut word. The border says so too where
the window is too small for the board.

One line stands above the list, only when there is something to say: `not updated for 12s` while reads fail, why the agent view cannot
poll, and a filter that is kept, as `Find: test`. In a window of 30 rows or more it stands in the empty row there, so
nothing moves. In a lower one the list gives it a row. What does not fit drops whole, the filter first and `not updated` last.

While `@cockpit_poll_err` is set, the line says why the agent view cannot
poll, in red, as the agent states and jobs may be old
([what it holds and what clears it](reference/states.md#agent-view-and-background-jobs),
#1738):

```
 ✕ agent view cannot poll: no claude on PATH
```

It is cut to fit beside `not updated for 12s`. A failed read keeps the message of the last good one, and
only `not updated` then says that it may be old.

A row is the selection mark, its digit, the state glyph, the pane's name and its session, what the agent does as a
kind and a text, what is special about it, the review mark and its age. The digit, the session, the kind and the age
are dim. The age is in one unit, `22s`, `4m`, `6h` or `2d`, on a waiting agent too.

**Two lines.** A list under 72 columns, as on a phone or beside the live side, has two lines for an agent: the name
with all that stands at the end of a row, then the kind and the text. Both are one target for a click. An agent under
the done line has one line there too, without its kind:

```
│▎1 ▲ server · api         ◆ 4m  │
│     Ask  Do you want to run n…  │
│   ✓ 3 done (◆ 2 to review) Hide │
│ 9 ✓ auth · api  Pushed P…  12m  │
```

In a list of one line for each agent, an empty line stands over `Running` and over the done line while all of it fits.

**What is special.** Between the text and the age a row shows, only where it holds:

- the subagents that run or failed ([below](#the-board)), and an open panel with what its call does
- `spent`, for an account that ran out
- `⑂branch`, when agents work in one repo on different branches
- `dirty`, on a done agent whose repo has changes that are not committed
- `◆` when it has changes for you to review, `↵` when it has your review, typed in its box or under work

A cell with no room is left out, and a branch is cut to 16 cells. On one line they take at most a quarter of the row.
The row does not count lines. Where git gave no answer it says nothing, so no `dirty` is not a promise that all is
committed: `--json` says why ([What git says](#the-board-as-the-review-queue)).

What it does stands as its kind and then the text itself (`data::words`, #3281), such as `Run  cargo test`. The
kind is `Run`, `Edit`, `Read`, `Search`, `Web`, `Message`, `Ask`, `Said`, `Skill`, `Helper`, `Plan` or `Failed`, and
`Tool` for the rest. A shell command shows its description as Claude wrote it, and without one the command, less the `cd`
and the variables before it. A message says to whom and how it starts. A step that did not end well begins with
`failed:`, or with `refused:` when you or a permission rule said no, and a command that Claude left running with
`in the background:`. A `▲` shows `Ask` and the question, or what it asks a permission for, such as `to edit panel.rs`. Where the
hook gives no text and nothing tells for what, it says `a permission`.
With two open calls of the same tool the hooks don't tell which one waits, so it shows what the hook gave, such as `Bash: rm`. A `✕` shows
`Failed` and the API's error, or the last step when the conversation holds no error. A `✓` shows `Said` and the last thing
the agent said. Long text is cut at its end, and a password, key or token in it shows as `[hidden]`. An idle agent says `idle`. With another program than a shell, such as codex or `vim`, in
front of a claude stopped with ^Z, or an agent after one that ended there, the row says `no known state`: that
claude lends it no state, text, title, session, subagents or account (#2976). Only the question of a
claude that still waits there stays, as `claude, stopped behind it: <question>`. An ended agent's state glyph is `◌` (`~` under
`COCKPIT_GLYPHS=ascii`), not the subagent tree's end-unknown mark. `◂` marks
the pane you came from. The selection is
`▎` and the agent's name, both blue and bold as in every list (`chrome::name`), and under `NO_COLOR` bold alone. The name of a session, a branch and
a worktree that has no room is cut in its middle, as two of them often differ only at the end.

**How a pane is named.** A row of the list has the name and the session, `Builder · shop`. The tile and the live
side say more, `Builder · shop/web · Draws the shop page`: its name, its project and
folder, and its description (#3064). The project is the repo, one name for all its worktrees, as in
the panel's Saved prompts, and outside a repo it is the folder. A folder with the project's name is not said twice. With no
description the title stands there, unless it only says the folder again. When the room is short, a pane with a name has its description cut first,
then the folder goes, then the project. The name stays to the last, and is cut in its middle, so `Builder1` and
`Builder2` stay apart. In a pane with no name the title tells it from the others of its project: the project
goes first, then the folder, and the title is cut last. With no title either, the folder stays.
In the list the name's column is as wide as the widest name and session, up to two fifths of the row, or half of it
where a done agent has one line in a narrow list. The session is cut first, to 6 cells, then it goes, and the name is
cut last.

**Order.** The list has three parts: `Waiting for you`, `Running`, and the ones under the done line. `Waiting for you` has
the agents that wait for you, then the ones that failed. Each part is sorted by session name, then by
window. The done line counts what stands under it: how many are done and how many of those wait for a
review, and how many are idle or ended, when there are any.

The agents under the done line are hidden at first. `d`, or a click anywhere on the line, shows them below it, one
row each, and hides them again. They get their digits when they show, after the ones above, so no other row
changes. `Show` and `Hide` are always whole: in a narrow list the counts of idle and ended agents are cut first. What you chose is kept for the next board. A hidden agent that starts to wait for you or to work comes in above the line. Find
shows a match under the line whether they are hidden or not. It gets a digit when `Enter` keeps the filter, as a digit in
the field is text, and `esc` on it shows the done agents. A hidden agent's open subagent tree goes with it, and
is open again when it shows.

The order is set when the board opens (`board::sorted`). While it is open no row changes its place
(`board::arrange`): a row changes its mark, its text and its color. A new agent comes in as the last row
above the done line, and so does one under that line that starts to wait for you or to work again. The counts
in the border are always true, and the done line counts only what stands under it. The next time the
board opens, everything is sorted again. On a board that stays open `^L` does it: the next read is sorted, the
digits start from 1, and the selection stays on its agent, or goes to the first row when that agent is now under a
closed done line.

**The part at the bottom.** Four rows under the list show more of the selected agent than its row does. The first says
who it is and what the rest is. Then comes the question, what failed, what it does or all of what it said, cut with `…`
where the rows end. A question has the names of its choices in the row under it, with no numbers, as digits pick agents,
and of more questions in one call the first shows. For a permission no choices show, as the board does not read them off
the agent's screen. The whole text stands in [the info screen](#the-info-screen), `i`, up to 2000 characters of it.

The part always has the same height, so the list does not move. It is gone while the [live side](#the-live-side) shows, in
a window under 20 rows, its border counted, and where the list would have no room for five agents above it. That goes by
the window's size alone, not by how many agents there are, nor by the line above the list: its row is always counted.

**Selection.** The selection is a pane id, never an index. A refresh finds it by id and keeps it on the
screen row it had, so the viewport moves and the cursor does not. When its pane is gone the row now at its
place is selected.

**Digits and scrolling.** The first nine agents that show have the digits `1`-`9` when the board opens, and an agent keeps its
digit while the board is open. One that comes in above the done line, and one under it the first time it shows, gets the digit after the
highest one given so far, or none after 9. The digit of an agent that is gone goes to nobody else until the board is sorted again. The right end of the
key line says which agent is selected, `3 of 13`.

**What is out of sight.** Where the list goes on below the window, its last row says what is there, such as
`↓ 2 more · ✓ 4 done (◆ 1 to review)`, and after a scroll its first row says what is above. Who waits comes first:
`↑ 2 waiting for you · 1 more`. Agents under the done line count as done where that line is out of sight too. A click on
such a row scrolls a screenful that way, and the last agent you saw stays in sight.

That click and `d` leave the selection where it is, so it can be out of sight. `Enter` and the other keys for an agent still
mean it, and a key that moves goes on from it and shows it again. `d` shows the first of the done agents, with as many more
as fit under the done line, and the selected agent too where there is room for both.

**Find.** `/` opens a field at the top of the list, and the list
narrows as you type. Find reads each agent's session, window index, window
name, title, the pane's name, its project, folder and worktree, state word (`waiting for you`, `error`, `running`, `done`, `idle`, `no known state`) and its
message or doing line. Space-separated terms must all match, each anywhere in
those fields, ignoring case, and in the state word from the start of one of its words. It is a substring narrowing, with no fuzzy
ranking. Find also reads each agent's subagents' types and descriptions, so
`explore` finds the agents running an Explore subagent. A part
with no match hides. The matches keep the digits they had, and the count at the end of the key line is
of the agents that match:

```
┌─ Board  2 waiting for you · 1 failed · 5 running ────────────────────────────────────────────────┐
│                                                                                                  │
│  Find: test▏                                                                                     │
│                                                                                                  │
│ Waiting for you                                                                                  │
│ 1 ▲ server · api       Ask      Do you want to run npm test?                                ◆ 4m │
│                                                                                                  │
│ Running                                                                                          │
│▎4 ● tests · api        Run      cargo test --workspace                                        1m │
│ 8 ● ui · web           Run      pnpm test Board                                               3m◂│
│                                                                                                  │
│   ✓ 1 done                                                                                       │
│   ✓ eval · ml          Said     Wrote eval/test_report.md                                     2h │
│                                                                                                  │
│  Enter keep  ↑↓ move  F1 keys  esc clear                                                 2 of 4  │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

The selection stays on its agent while it matches. When the filter drops it,
it moves to the first match. `esc` clears the filter and closes the field, and
the selection stays on the agent find took it to. `Enter` keeps the filter: the
field closes, the list stays narrowed and the line above it names it,
`Find: test`. `/` edits a kept filter,
and `esc` on the list clears it before it would close the board. The kept
filter is written to `board.state`, so the next board opens narrowed.

With no match the field stays, and the list says so and what find reads. The count is `0 of 13`,
and `Enter` still keeps the filter as typed:

```
│  Find: terrafrom▏                                                                                │
│                                                                                                  │
│  No agent matches "terrafrom".                                                                   │
│  Find reads the session, name, project, folder, title, state word and last line.                 │
```

The tiles (`v`) take no filter: `/` is a list key, and a kept filter waits in
the list for `v` to come back.

**Background jobs (#448).** A pane that shows a background job (the agent view,
`claude attach`) takes its state from the job, not from hooks: the poller (tui/src/poll/tick.rs)
binds it by the job marker on its screen (#2255), never by its title, and records the job on
the pane as `@cockpit_job` (id), `@cockpit_job_name` (name)
and `@cockpit_job_session` (the job's session id), all cleared when the bind ends. The
board draws the name (#460). The viewer runs no hook, so the pane has no
`@cockpit_session`: the board reads the job's session instead, and the row's dir, branch,
doing line and subagents come from the job's
transcript, not the viewer's launch dir (#448). A row's state is the bound job's alone,
never the transcript's. The info screen's `chat id` row is the pane's own session, else
the job's, as `--json`'s is (#1267). The rule, its residual false bind and how the poller
starts are in
[reference/states.md](reference/states.md#agent-view-and-background-jobs).

**Subagents (#313).** An agent with subagents running or failed carries a
badge, the first of its row's extra cells, in two widths by the room the row
has: `✦2·1✕` (running, then failed, the failed count only when there is one), then
their total, `✦3`, which takes 3 cells. The pane's own name comes first, so
beside a long name a narrow row has no badge. Done subagents never count: an agent whose subagents
are all done shows no badge, and its tree still lists them. The badge is
red while a subagent has failed, else the running role. `&` is the
badge in the ascii tier.

Running is the subagents whose `subagents/` files say they run. With no files
to read, it is the hook's `@cockpit_subs`, the background subagents in flight
at the agent's last Stop. An ended agent (#301) runs no subagent, whatever its
files say: its badge counts none running, shows only a failure, in the meta
role and dim, and its tree draws its running and idle subagents with `◌` and
no age.

The board draws its rows before it reads any subagent file (#2876). A thread
of its own reads them after the first rows are drawn, one session at a time:
the selected agent's first, then those waiting for you, then the rest, again
after every fetch. Until an agent's read lands, its badge is `✦…` in the meta
role, its tree has no line, a filter keeps it shown, and a done agent whose
hook counted subagents at its last Stop is drawn running. A read that takes
over 20 s is left to finish on its own: its agent keeps `✦…`, drawn by its
own state, the other sessions go on, and the read is used when it lands.

**Spent (#2673).** A pane that auto mode left on its closed account, as unsent or queued text may be
lost, its turn ended in an error (#2838) or its claude runs in a sandbox (#3037), reads `spent` after its
badge, in red, and its tile reads `spent · m switches` after the account's name, while
`m` is offered on it. A narrow tile drops the model and the context first, then the allowance, then
the account's name, and shows the context alone only where not even the notice fits. A row too
narrow for `spent` leaves it out ([accounts.md](accounts.md#auto-mode)).

A subagent's end is its `finished_at` (#338), the newest row of its transcript.
Without one, the board keeps its own: it stamps each subagent when a read first
sees it failed or done. A failure that ended before the agent's newest prompt
is an earlier turn's: it leaves the badge and the
tree at the same moment, so the two always agree. A background subagent that
started last turn and failed this one stays, while the board stays open: each
popup is a new process and starts with no memory (#338). The newest prompt is a human one;
a subagent's `<task-notification>` report-back does not count. Once the prompt
is out of the transcript's tail the read has none, and the board keeps the
newest it saw. On the first read of a pane, when the board opens, a subagent
already failed or done is stamped old unless it started after the newest
prompt.

`s` opens the selected agent's tree under its row.
Trees never open on their own, and which are open is kept in
memory only, not in `board.state`, and a tree whose subagents all go (`/clear`)
shuts, so the next session's do not open it. The footer offers `s subagents`, or
`s hide` when the tree is open, only where the tree gets a line: not in
a list too long to leave a row spare. There `s` opens
nothing and says `no room for its subagents` for 2 seconds:

```
│ Waiting for you                                                                                  │
│▎1 ▲ server · api       Ask      Do you want to run npm test?                                  4m │
│                                                                                                  │
│ Running                                                                                          │
│ 2 ● tests · api        Run      cargo test --workspace                                  ✦2·1✕ 1m │
│    ├ ✓ 2 done                                                                                    │
│    ├ ● Explore         find auth callers in src/auth                                 12.4k    2m │
│    ├ ✓ Explore         map callers                                                      9k    1m │
│    ├ ✕ general-purpose fix lint in tui/src                                             842    1m │
│    └ ● Plan            draft the migration plan                                       3.1k   45s │
│ 3 ● migrate · api      Edit     migrate.rs                                                 ✦1 1m │
```

A tree line is `├` (`|-` in ascii), the subagent's state glyph, its type, its
description, its tokens (the context of its last request: `842`, `12.4k`,
`3.1M`) and its age since it started. As the row narrows the tokens go first,
then the description shortens to 8 cells, then the type to 6. The age stays.
A done subagent folds into one `✓ N done` line, first in the tree, 2 minutes
after it ended. Each state has its mark (#361):

| state | mark (ascii) | role | age from | folds |
|-------|--------------|------|----------|-------|
| running | `●` (`*`) | running | start | never |
| failed | `✕` (`x`) | needs, red | start | leaves at the next prompt |
| done | `✓` (`+`) | done | start | into `✓ N done`, 2 min after its end |
| stopped by the user | `∎` (`#`), dim | meta | start | as done |
| idle, a teammate between turns | `◦` (`o`) | meta | last sign of life | never: it is alive |
| end unknown | `◌` (`~`) | meta | last sign of life | at once, into `◌ N quiet` |

Only running and failed count in the badge. End unknown is 15 minutes with no
transcript write and no recorded end: a TaskStop mid-turn, or a live agent
waiting on a permission prompt or a long call. It is never red, and as it is
past the 2 minutes by its definition it folds at once, into a line of its own
whose age is the newest sign of life among them. One long session once held 16
done, 51 end unknown and 3 idle subagents: `✓ 16 done`, `◌ 51 quiet` and the three
teammates. `∎` and `◦` are East Asian Width N, one cell everywhere; `■` is A.
A tree takes at most 5 lines, the last reading `+N more` when it has more.

Tree lines take only the rows the list leaves empty, and never more than half
of them, so they never push a row off screen and never make the list scroll. The
selected agent's tree gets rows first, then the blocked agents', then the rest
in board order. An agent that gets none keeps its badge.

No key selects a tree line. `↑` `↓` step over a tree, `⇥`, the digits, `u`,
`n` `p`, `g` `G`, the page keys and find's moves land on agents
only, so `Enter` `a` `r` `f` `i` `x` `o` `m` act on the agent the tree hangs from. The
top of the list is never a tree line or an agent's second line: the viewport moves down to the next row.

## The live side

`w`, or a click on `w show live` in the key line, shows the selected agent's screen beside the list. `w` again, or a
click on `Hide`, puts it away, and the list has the whole width. It is hidden at first, and what you chose is kept for
the next board. It needs a window of 96 columns (D1). In a narrower one the key line does not offer `w`, and the key
says why.

The list then takes the left of the body, `clamp(w/3 + 8, 40, 64)` wide: 40 at 96, 41 at 100, 48 at 120 and 64 at 180,
which leaves the live side 116. At 100 columns:

```
┌─ Board  2 waiting for you · 1 failed · 2 running ────────────────────────────────────────────────┐
│ Waiting for you                        │ ▲◆ server · api:0 · waiting for you                  4m │
│▎1 ▲ server · api               ◆ 4m    │ Live                                               Hide │
│     Ask  Do you want to run npm test?  │ ─────────────────────────────────────────────────────── │
│ 2 ▲ docs · web                  38s    │ ⏺ I added the token-bucket limiter and wired it into    │
│     Ask  plan ready: approve?          │   the router.                                           │
│ 3 ✕ terraform · infra            6m    │                                                         │
│     Failed  terraform plan: state l…   │ ⏺ Bash(npm test -- --runInBand)                         │
│ Running                                │                                                         │
│ 4 ● tests · api                  1m◂   │ Bash command                                            │
│     Run  cargo test --workspace        │                                                         │
│ 5 ● migrate · api               22s    │ npm test -- --runInBand                                 │
│     Edit  migrate.rs                   │ Run the API test suite serially                         │
│   1 ended                      Show    │                                                         │
│                                        │ Do you want to proceed?                                 │
│                                        │ ❯ 1. Yes                                                │
│                                        │ 2. Yes, and don't ask again for npm test commands in    │
│                                        │    this folder                                          │
│                                        │ 3. No, and tell Claude what to do differently (esc)     │
│                                        │                                                         │
│  Enter open  a answer  w hide live  d show done  f panel  i info  ? keys  esc close       1 of 5 │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

One line parts it from the list. Its first row is the list row's glyph and review mark, the agent's name,
`session:window` and the state, `waiting for you` on a `▲` and `ended` on an ended agent. The right end holds the age, which
an idle agent does not have. The second row is `Live` with `Hide`, and a click anywhere on it hides the side. A rule
follows. The path, what was asked and what the agent said stand in [the info screen](#the-info-screen), `i`.

It shows as many screen rows as the frame leaves the list, less those three. The worker captures that many, and none
while the side is hidden.

The rest is the pane's screen: its visible screen (`capture-pane -p -e` with
no `-S`, so the blank rows below the cursor keep their places) and its cursor
(`#{cursor_flag} #{cursor_y}`), read by one tmux command, so one fork. ANSI is
kept, and it is capped at 64 KB. The used part of the screen
runs to the cursor's row or the last row with text, whichever is lower. Rows
past it are never content, and a row of colour only counts as blank. A used
part that fits the pane is drawn whole from the top, as the pane itself looks
(a cleared terminal, a short shell). A taller one:

- with the cursor shown (vim, less, a shell): the cursor sits a third of the way down, as in tmux's
  `choose-tree` preview (`screen_write_preview` in `screen-write.c`), or lower when the used part ends
  before the rows do.
- with the cursor hidden (Claude Code, htop): the view ends at the last row
  with text, which keeps Claude Code's input box and the newest output in view.

When the 64 KB cap takes rows off a view's top, they come back blank, so the
newest row stays where it was.

A tab moves to the next stop of 8 columns, as in the terminal. Any other
control character takes no cell. OSC sequences (titles, hyperlinks) are
dropped before the colours are read, as the parser loses the rest of a line
after a link that ends in `ESC \`. When the 64 KB cap cuts inside a line,
the screen starts at the next one, so no escape is cut in half (one line
longer than the cap keeps the cut). Both apply to the tiles' previews too.
A line too long for the side goes on in the next row (`data::wrap_row`), which counts as a row in the rules above. It
breaks at a blank where it can, and the rows after the first of a list's item start under its text. Blanks and frame
lines at the end of a row are as wide as the agent's own pane, so they are cut and never make a row.
A border, from a frame line to a frame line, is always one row, also with a title in it.
A tile's preview (`v`) does not wrap (#354): a line cut at the tile's edge ends in `›` (`>` in ascii), measured per
grapheme as it is drawn, and a preview taller than the tile keeps its newest rows, the last on the
tile's bottom row.
A done, idle or ended agent's screen is dim, as its tile is. A capture that
failed says `capture failed` in the error role, which is a gone pane. A blank
screen says `The screen is empty.`, and before the first capture of a newly selected
agent it is `reading the screen …`.

Under a find with no match, the live side reads `The agent you pick shows here.`

Only the selection is captured: one `capture-pane` per fetch, on the fetch
thread, and only while the live side shows. A new selection
asks the worker at once rather than waiting for the next second.

The list column draws what a board of its width would draw: a subagent tree
(#313) and an ended row (#301) narrow by the list's
width, not the board's.

Not built here: the panel docked in the live side at 164 columns and over
(D10); `f` still opens it full-area.

## The tiles (`v`)

120 columns, 5 agents, 2 columns, full density. The width is the board's own
area, not the terminal's.

```
 Board  1 waiting for you · 2 running

┌ 1 ▲  henosis:1 · henosis · Openvpn setup ────────────────┐┏▎2 ●◆ henosis:3 · Implement with test review and rig ━━ ◂ ┓
│Ask  to run: sudo openvpn --config                   4m12s│┃Run  shellcheck cockpit.tmux tests/run.sh             32s┃
│/etc/openvpn/work.conf --daemon --log /var/log/ovpn.log)  │┃While the suite and rig run: shellcheck on the two script…┃
│Bash command                                              │┃$ make check                                              ┃
│sudo openvpn --config /etc/openvpn/work.conf --daemon     │┃1001 assertions, 0 failures                               ┃
│Do you want to proceed?                                   │┃$ shellcheck cockpit.tmux tests/run.sh                    ┃
│❯ 1. Yes   2. Yes, don't ask again   3. No                │┃                                                          ┃
│                                                          │┃                                                          ┃
└──────────────────────────────────────────────────────────┘┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━┛
┌ 3 ●  work:2 · tmux-cockpit · Fleet gate review ──────────┐┌ 4 ✓↵ work:4 · tmux-cockpit · Left click issue ───────────┐
│Agent: whole-branch review of phase 1                4m12s││idle · handover pending                                12m│
│Dispatched the review agent; waiting on its report before…││Pushed PR #28 and left the branch on master.              │
│⏺ Agent (fleet-gate-review)                               ││  ✓ pushed to origin/fix/left-click                       │
│  Read tests/fleet.sh, 214 lines                          ││  PR #28 opened                                           │
│  Read scripts/agent-state, 412 lines                     ││❯                                                         │
│                                                          ││                                                          │
│                                                          ││                                                          │
│                                                          ││                                                          │
└──────────────────────────────────────────────────────────┘└──────────────────────────────────────────────────────────┘
┌ 5 ○  work:5 · tmux-cockpit ──────────────────────────────┐
│—                                                         │
│                                                          │
│❯                                                         │
│                                                          │
│                                                          │
│                                                          │
│                                                          │
└──────────────────────────────────────────────────────────┘

  Enter open  a answer  f panel  i info  ? keys  esc close                                                      2 of 5
```

Tile 1 is blocked: red border and the question in place of the doing line;
the footer says `a answer` while it is selected. Tile 2 is the selection: the
thick border, `▎` and its name in bold, both blue, so it still shows under
`NO_COLOR`. It is also tmux's active pane, the `◂` (`@` in the ascii tier) at
its top-right end. The `◆` after its state glyph is a pending review. The right
rail is exactly 5 columns of elapsed duration. A 6-column duration would be
clipped by the rail and lose its leading digit.

The tiles have the list's order and its digits, so who waits for you is on page 1 when the board opens, and no tile
moves while it is open.

The grid is `clamp(width / 48, 1, 3)` columns, then `min(cols, n)`. Height picks
a density: 2 header rows at `h >= 7`, 1 at `h >= 5` (the `said` line drops),
and below that the grid scrolls by whole tile rows. A tile is never half cut and
never resizes as you scroll. The key line's `2 of 5` is the selected tile, and no
scrollbar is drawn.

## Keys

Inside the board, the list (the default layout):

| key | does |
|-----|------|
| `j` `k` `↑` `↓` | next / previous agent |
| `s` | show or hide the selected agent's subagents. See [Subagents](#the-board) |
| `⇥` `⇧⇥` | next / previous agent, wrapping |
| `n` `p` | the first agent of the next / previous session in the list, wrapping |
| `1`-`9` | the agent with that digit. Selects, does not open it |
| `g` `G` | first / last row |
| `u` | the next `▲` agent, wrapping |
| `[` `]` `PgUp` `PgDn` | scroll a screenful. The selection only moves to stay on screen |
| `Enter` | open the selected pane, close the board |
| `a` `r` `f` `i` `x` `o` `m` | as in the tiles |
| `L` | as in the tiles |
| `R` | restart this agent's claude, or every idle claude of its session: the question has a row for each, and `y` there means this agent, whichever row is lit (see Extra actions, #2671, #3281) |
| `d` | show or hide the agents that are done |
| `w` | show or hide the [live side](#the-live-side), in a window of 96 columns or more |
| `/` | find: open the field and filter as you type (see [Find](#the-board)) |
| `v` | the tiles |
| `?` `^L` `q` | as in the tiles |
| `esc` | the first that applies: dismiss a `✕` note, close the info screen or the question window, close the find field (clearing it), clear a kept filter, close the board |
| `^C` | close the board from anywhere, the find field included |

In the find field every printable key is text, `q`, `?` and the act and
`EXTRAS` keys included:

| key | does |
|-----|------|
| letters, digits, space | type, and the list narrows as you type |
| `↑` `↓` `^N` `^P` | next / previous row |
| `⇥` `⇧⇥` | next / previous agent |
| `⌫` | delete the last character |
| `^U` | clear the text. The field stays |
| `Enter` | keep the filter and close the field |
| `esc` | clear the filter and close the field |
| `F1` | the keys |
| `^L` | sort again, off a new read |
| `^C` | close the board |

In the tiles (`v`):

| key | does |
|-----|------|
| `h` `l` `←` `→` | focus one tile left / right |
| `j` `k` `↑` `↓` | focus one tile up / down |
| `⇥` `⇧⇥` | next / previous tile in reading order |
| `1`-`9` | select tile N on this page. Selects, does not open it |
| `g` `G` | first / last tile |
| `u` | the next needs-input tile, mirroring `prefix u` |
| `[` `]` `PgUp` `PgDn` | scroll a screenful, only when rows are hidden |
| `Enter` | open the selected pane, close the board |
| `r` | review its diff (`tmux-review`) |
| `f` | the panel for it (`cockpit-panel`) |
| `i` | info for the selected pane. See [The info screen](#the-info-screen) |
| `a` | answer a `▲` agent, ask any other. The footer says which. On a `▲` whose open AskUserQuestion the board read, it opens [the question window](#the-question-window). On another `▲`, a tool's permission prompt or a subagent's ask, it opens the pane, and on the rest it leaves a note |
| `x` | kill the agent's pane, after a confirm (`kill %N`). The window's other panes stay. On an ended agent it closes the pane left behind |
| `o` | on an ended agent whose `@cockpit_session` is a session id: `claude --resume <id>` in a new pane beside it, in the folder its session started in, `@cockpit_resume_dir`, under the account it ran under, `@cockpit_cfg` (`resume %N`). It asks first, as the new one runs outside any sandbox, unless the hooks of the claude that ended saw that it ran in none (#3043). A claude started before the update to hook ABI 12, or a Claude Code before 2.1.214, leaves no word on that, so it asks for those too. A resume that ends with a non-zero status or a signal keeps its pane, with its words and a cockpit line at the bottom, until a key closes it. Not offered anywhere else, nor on a pane still bound to a background job |
| `m` | on a claude with no turn running or waiting for an answer, and no background subagent or task of it running, move it to the next open account of `@cockpit_pool` (`switch %N`). `cockpit-board` hands that to `cockpit-tui accounts switch`, which switches through the account mod, and restarts the pane when the mod is not loaded or cannot switch it (#1817). It passes the account the tile showed and the claude that ran there, `<account>:<pid>/<session>/<claude pid>:<start>`, as `--seen`, read once after the key is pressed, before the question and off the board's keys (#2986). So a yes never reaches a claude that came after the question: a pane that runs another one by then is left alone with `✕ cockpit: not switched: <label> runs another claude than when it was read: nothing changed`, and one after `/clear` or `/resume` with `✕ cockpit: not switched: <label> is in another session than when it was read, as after /clear or /resume, so its account was not switched: nothing changed, try again`. A pane whose claude no hook named, or whose named one is not in front, is left alone with why and what to do ([accounts.md](accounts.md#a-claude-that-m-r-and-a-save-leave)). A pane that is on another account by then, as after a switch tmux answered late, is left alone with `✕ cockpit: not switched: <label> is on <now>, not <seen> as when you pressed it: nothing changed` (#2695). A refusal comes back as a `✕` note with the switch's reason. On a claude whose hooks set no state, a fresh one that has had no prompt yet included, or `error`, a background command may still run, as nothing counts them then (#2671): when the switch's own first pick for the pane (`fleet::restarts`: the next open account, the account mod's mark and the token file the mod would take) is a restart, it asks first, `A background command may still be running. Claude would lose track of it. Restart anyway?`, and `y` passes `--yes=background` to the switch, through `$COCKPIT_ACTION.yes`. It asks the same before a restart that could lose unsent or queued text, when the account mod's draft mark `@cockpit_draft` does not read `0` for the pane's claude (#2673): `Unsent or queued text would be lost. Restart anyway?` for a `1`, `It may have unsent or queued text. Restart anyway?` for none, as on a claude without the account mod, or another claude's, and `Unsent or queued text may be lost, and Claude would lose track of a background command that may still be running. Restart anyway?` with a background command too. There `y` passes a `--yes=<word>` for each thing the question named, and each covers only what it names (#2673). Before a restart that starts a new session without the pane's conversation it asks `The new Claude would start without this conversation: <why>. Restart anyway?`, and before a resume that leaves out something that changes the session, `It resumes without <what>. Restart anyway?`, with the words above after either when they hold too (#2902). A switch through the account mod ends nothing and asks nothing. A claude whose last `Stop` counted tasks that hold its turn (`@cockpit_bg`) is not offered the key, `done` included. Anywhere else the key is not offered. There it leaves the note `switch needs a claude with no turn or background work running`, and nothing exits |
| `R` | on a claude with a session id where `m` is offered, and no job, restart it in the same pane and resume its conversation (`restart %N`, #2671). It always asks first: `Restart <name>?` in the border, with where it is, what it does now, and `Any unsent text is lost.`, with `A background command may still be running. Claude would lose track of it.` for a claude whose hooks set no state or `error`, and `It starts without <what>.` for what the resume starts it without that changes its session, as `resume restart` names it, read once after the key is pressed, off the board's keys (#2880). `y` passes `--yes=dropped`, `--yes=text` and `--yes=background` for what the question named, `text` only when the account mod's draft mark does not read `0`, so text typed after the question still leaves the pane through the draft gate. `cockpit-board` hands that to `cockpit-tui resume restart %N --seen <pid>/<session>/<claude pid>:<start>`, the claude that ran there when the key was pressed, so a pane that runs another claude by then is left alone with `✕ cockpit: <label> runs another claude than when it was read: nothing changed`, and one whose claude changed its session, or is one that `m` leaves alone too (#2986). A pane the account mod bills is billed to the same account again once its new claude has loaded the mod ([accounts.md](accounts.md#r-on-a-billed-pane), #2868). Its line is the note: `✓ cockpit: <label> restarted and resumed session <id>` on success, and its reason after `✕ cockpit: ` otherwise. Anywhere else the key is not offered. There it leaves the note `restart needs a claude with a session and no turn or background work running`, and nothing exits |
| `?` | the keys: full-popup, one column, generated from the key table itself, with a legend of the tile glyphs. `↑↓` `j` `k` `PgUp` `PgDn` scroll it. Any other key closes it |
| `v` | the list |
| `^L` | sort again, off a new read |
| `L` | the layout saves (`layouts %N`): `cockpit-board` runs `tm -r` in the board's popup. A save restored ends the board on that save's session, and esc, or a refusal, comes back to the board on the same pane. On an empty board it does nothing, as the other keys. A Shift letter, as `G` is: the owner's choice, to pair with the menu's `l` (see [KEYS.md](../KEYS.md)). Under Caps Lock `l` arrives as `L` and opens the picker, and esc comes back |
| `q` `esc` `^C` | close the board. With `?` open, any key only closes the help. With a `✕` note up, `esc` only dismisses it. With the info screen or the question window open, `q` and `esc` close only that, and `^C` still closes the board |

The help and the footer are generated
from the same table the dispatch reads, so a renamed key cannot go stale in one
and not the other.

**One key bar.** The footer row is the only place the board lists keys. No
frame carries a hint. It lists only keys that work on what is selected, in
priority order, and drops one whole hint at a time from the right as the width
shrinks. `Enter`, `?` and `esc` go last (`chrome::fit`). On an agent: `Enter open`, then the key that fits it, `a answer` on a `▲` and
`r review` on a `◆`. On any other agent that place is empty, so no key after it moves. `a` and `r` still work there, and
stand under `?`. Then `w show live` or `w hide live` in a window of 96 columns or more,
`d show done` or `d hide done`, `f panel`, `i info`, then `/ find` in the list,
then `x kill`, `o resume` on an ended agent that has a session id, and
`m switch` on a claude the switch would not refuse. The cut drops those first. With a kept filter, `esc clear filter` stands in place of
`esc close`. In the find field the bar is the field's:
`Enter keep  ↑↓ move  F1 keys  esc clear`, `↑↓ move`
left out when nothing matches. The key line,
the `?` help and the card of a window that is too small are the panel's own, from `chrome`.

**Extra actions.** `EXTRAS` in `board.rs`, the `// #228:` registry, holds the
actions beyond the key table: a key, the footer's label, the `?` help row, the
verb, `confirm`, the question for the selected `Pane`, or none, or the note of
a refusal the key press already knows (`R`'s, #2671), the one place each key's
question lives, the optional `expect` (the value for `.expect`), and
`offered`, whether the agent gets the key at all, with `not_here`, the note the
key leaves where it does not.
Each entry is in the footer on an agent it is offered on, in
`?` under "act on the selected agent", and in the dispatch. Its key may not be
one the table, D6, D7's `/` or D8's `a` takes. `x` → `kill` has a confirm and
`%N @W` (the pane and its window's id) as `.expect`, and is scoped to the pane.
`o` → `resume` has the session id as `.expect`, and asks first unless the pane's
`@cockpit_sandboxed` reads `0` (`board::resume_ask`, #3043). A yes writes `sandbox` to `.yes`, which `cockpit-board`
passes to `resume command` as `--yes=sandbox`. `m` → `switch`
has the account the tile showed and the claude that ran there as `.expect`, which
`cockpit-board` passes as `accounts switch --seen` (#2695, #2986), so a yes never reaches
a claude that came after the question, and asks first only before a restart of a
claude `Pane::busy` doubts (`board::switch_ask`, #2671), whose draft mark does
not read `0` for its claude (`fleet::draft_now`, #2673) or whose conversation or part of its
session the restart would lose (`fleet::restarts`, #2902). A yes to `m`'s question
writes `$COCKPIT_ACTION.yes` with what it covers, any of `conversation`,
`dropped`, `text` and `background` (`board::ConfirmAsk`), each of which `cockpit-board` passes to
the switch as `--yes=<word>`. A pane the board
names no account for is refused with `✕ nothing done: <sess:idx> has no account
to check, switch not sent`. `R` → `restart` (#2671) is offered where `m` is, on a claude
with a session id and no job (`board::restartable`), and has the claude that ran there at the
key press, its pane's process, session id and own process (`data::claude_id`), as `.expect`, which `cockpit-board` passes
as `resume restart --seen`. It always asks (`board::ask_before_resume`): `Restart <name>?` in the
border, as the kill's question, under it what the agent does now, and in the warning color `Any unsent text is lost.`, then for a claude `Pane::busy`
doubts `A background command may still be running. Claude would lose track of it.`, and `It
starts without <what>.` for what its resume starts it without that changes its session, read
once after the key press through the restart's own `layout::resume_flags`. Three things are
refused there instead, with the reason as the note (`board::restart_ask`: `confirm` gives
`Err`): a pane that cannot be read, one whose bill a restart could not make again (#2868), and flags
a save cannot pass again. The rest that `resume restart` refuses, as its session in another pane, a gone account, a
gone or unknown start folder or a missing transcript, comes back after `y` as the restart's own
line. Its yes covers `dropped` for what it starts without, `text` when the draft mark
does not read `0`, and `background` for the doubt, each passed as `--yes=<word>`, so
with a `0` the draft gate still guards the restart. An entry whose `confirm`
gives no question exits at once. An entry with `reads` set, `m` and `R`, reads its `.expect`
and then runs `confirm` off the board's keys (`board::row_read`, #2986), as they read the process
tree, the account folders and tmux (#2880): see the confirm below.

`R`'s question has a third row, `Restart all 3 idle agents in api`, when that would restart another claude than
this one (#3281). The number is read with
the question, by the session's own check below, and counts this agent when it is one of them: `both idle agents`
for two, and `the other idle agent` or `all 3 other idle agents` when it is not. The row leads to the session's
question, which reads them all again, so it has the number of that moment. `y` is for
this agent, also when the session's row is lit, and the key line says so where it has room. On an agent `R` can't restart itself, a busy one, the key goes straight to the
session's question. That question (`board::session_restart_ask`, #2671) reads each claude of the
session in list order by the row's own check, on the same thread as a row's `R` (#2880), and
asks one question: `Restart all 6 idle agents in api?`
(`Restart the one idle agent in api?` for one), with `Any unsent text is lost.` in the warning color. A claude whose draft mark cannot tell goes in, with a yes to unsent text, and the question
names it there instead: `Can't tell if api:4 has unsent text: it would be lost.`, with two labels at most,
then `and N more`. Every other claude the row's R would ask more about is left alone and counted,
in this order: `2 busy agents and 1 agent with typed text are left alone.` The kinds are a busy agent, one `without a session
cockpit knows` (an idle claude with no session id, or bound to a job), `with typed text` (a
draft mark of `1`), `that may run a background command`, `that would lose part of its session`,
`with a bill a restart can't make again`, `with flags cockpit can't pass on`, `in a sandbox` (#3037) and `that cockpit can't read`. The first of the last kind is
named with its reason, as the row's `R` names it, `1 agent that cockpit can't read (api:3: <why>)`, and the log
has a line for each pane left alone for a reason. Panes that run no claude are not counted. The agents under a closed
done line count too, as they are the idle ones (#3281). Under a filter `R` takes only the rows the filter keeps, and
the question says so: `Restart the 2 idle agents you see in api?`. The
pane the board was opened from goes last, as its restart ends the board. `y`
writes `restart` with every pane, each with its own claude and yes, and `cockpit-board` runs
them in order as above. With nothing left the note says why, `✕ nothing to restart in api: 2
busy`, and when the claudes or yes words would not fit one `.expect` or `.yes` line
(`EXPECT_MAX`), `✕ too many to restart at once in api: 45`. The confirm closes with `✕
nothing done` if any of its panes goes, and each `resume restart` reads its pane again before
it writes, so one that turned busy after the question is left as it is with its reason in the
note.

`restart` alone may name several panes, `restart %3 %7 %9`, every other verb one (#2671).
Its `.expect` is one line with each target's claude in target order, space apart, and its
`.yes` one line with each target's words, `;` between targets (`text;;dropped text`), so one
target reads as before. A count in either file that is not the targets' runs no restart, with
the one-target notes. `cockpit-board` restarts the targets in order, one at a time, and says
`restarting 2 of 3: <label>...` before each. It goes on only after a refusal (exit 1), which
wrote nothing. After a resume that failed with the old claude ended (exit 3) it tries no other, as
a claude that cannot start would end every claude after it, and after exit 4 too, as tmux may be
stuck, or the account mod may load in none of them (#2868). Its note is one line that counts the restarted panes and names the rest: `✓ cockpit: 3 of
3 restarted`, or `✕ cockpit: 1 of 4 restarted, 1 not, 1 not known, 1 not tried · <failed lines> ·
not tried: <labels>`, each count only when it is not 0 (`not`, `did not resume`, `not known`,
`not tried`). A failed line names its pane by its label, and the failure that stopped the run
comes first. A restarted pane's line that says what it went without ends either note as `api:2
without the env PATH` or `api:2 without its wrapper x`. Past five failed lines, or five panes that
went without something, the note names the first five and then `and 2 more, see the log`, and
it cuts each of those past 300 characters with `...`, as the board reads at most 4 KiB of a note.
The log keeps every pane's line, and after a stop at exit 3 or 4 it names the panes not tried,
as a note on one row may not reach them. A
HUP, INT or TERM (the popup closed, or Ctrl-C) lets the running restart end, as it runs with the
three ignored, so no pane is left respawned with its `remain-on-exit` still set. It tries no
other, logs the ones not tried, and the board does not come back.

**The confirm.** An entry whose `confirm` gives a question asks it in place of the list or the tiles:
the question and two rows, `No, go back` and, for a kill, `Kill server`. The no is lit, so an Enter that comes by itself
changes nothing. `↑` and `↓` move and `Enter` takes the lit row. An Enter that comes less than
750 ms after the screen changed, or after the Enter before it, does nothing, so one that is still held
answers no question and opens no pane, also when the board opens again after an action
(`buttons::Wait`). A key with Alt answers nothing, as an Esc and an Enter that come together read as one. The confirm owns the keyboard (D18): `y` exits with the action,
`n` and `esc` go back with nothing written, `?` shows its keys, `q` and `^C`
close the board. Every other key does nothing, a digit included. For `x`, `m` and `R` (`reads`, #2880) the question opens at the key press and a
thread of its own reads its question, so an account folder whose `.claude.json` gives no answer
freezes no key. It says `checking the accounts ...`, for `x`
`checking what runs in the pane ...`, once the read has run 150 ms, and a
read that lands sooner shows the question with nothing before it. There are no rows to answer until the
question shows, and `y` and Enter do nothing: a `y` typed ahead is dropped, not kept. `n`,
`esc`, `?`, `q` and `^C` work from the press on. A refusal closes it with its note. An
answer that asks nothing, as `m` on a pane the account mod moves, exits with the action only
while the selected row is still that pane, and else closes with `✕ nothing done: the selected row
moved while it was read, switch not sent`. One read of the accounts and one of what runs in
the pane run at a time: after `esc` on a read that has not ended, `m` and `R` leave the note
`<sess:idx> · still reading the accounts, switch not sent` (or `restart`) until it ends, and `x`
`<sess:idx> · still reading what runs in the pane, kill not sent`. The switch and the restart still check the pane
themselves after `y`.

**What a kill ends.** The window's title asks, `Kill server?  api:2`, with the name that the agent's row has, a job's too. Under it stands what the agent does now,
after its mark, then what is lost, in the warning colour: `This step stops. Any unsent text is lost.`, or the second
sentence alone when nothing runs. The board, the sessions and the menu ask with the same words (`kill.rs`, #3238).
They don't promise that the agent can be resumed.
A pane can hold more agents than the one in front: `^Z` stops one behind
the shell, where a second can start. `x` reads the pane's process tree, counts them and names each one that is not in front
(#2978): `2 agents close, ● 1 is running` and `codex is stopped behind it.`, or `codex runs in the background.`,
`claude is stopped in its shell.` with no agent in front, and `codex, claude are behind it.` It names the other programs
too: `It also runs top.` An agent that another agent runs is not named. When the agent or the tree cannot be read, or
which agent is in front, the question says `It may hold other agents, cockpit cannot tell.`,
and `y` still kills. A dead pane that tmux keeps open holds no agent. After `y` the board reads the tree once more. It says `checking what runs in
the pane ...` at once, so a slow read shows that the `y` was taken. There is no row then, and
`esc` still takes the kill back. If the answer is another one it
kills nothing and asks again, with `This changed meanwhile:` in front and the no lit.

A question too long for the body is never shown cut: the board says
`Make the window taller to read the whole question. It takes no yes until then.`, and `y` does
nothing until it fits (`chrome::choice_fits`, #2671). The footer lists those keys only (D19):
`Enter back  y kill  ↑↓ move  ? keys  esc back`. While it is open a refresh
keeps the rows as they were, so none moves or goes. If the target's pane goes, the confirm closes
itself with the note `✕ nothing done: api:2 is gone, kill not sent`. Step 6's
`deliver` is meant to open the same confirm.

**Clicks and taps.** A click on a row of the list or on a tile selects it, and one on the selected row does
what `Enter` does there: it opens the agent. A click on a line of a
subagent tree is one on its agent. A click on a hint of the key line presses its key. A click that comes
after the window changed its size, and before the screen is drawn again, does nothing. The wheel scrolls
the list by three rows and the tiles by one, and the selection stays on screen.

On the confirm a click on the row that is not lit lights it, and a second one answers. So the yes takes two
clicks, on its row or on `y`'s hint, and a double or a triple click counts as one. While tmux does not
answer, the rows take no click.

The board takes the mouse while it is open, so hold **shift** to mark text with your terminal. See
[Copying with the mouse](pickers-and-menus.md#copying-with-the-mouse).

## The return trip

`scripts/cockpit-board` is a loop. After `review`, `kill`, `switch`, `restart`, a refused
`resume` and a cancelled `layouts` it runs the board again in the same popup, as
`cockpit-tui board --select %N`, with `--said <file>` or `--failed <file>` when the action left a
note: the selection is back on the pane just acted on, and the footer row shows the note. `jump`,
`panel`, `q`, `deliver` (still reserved), a verb the plugin does not know (from an older or a newer binary), a
board that exits non-zero, and
`@cockpit_board_return off` end the loop. With the option off, an action that left a failure
still runs the board once more to show it, and the next action is one-way again.
When an action ends the loop, the popup closes once no key came for 750 ms, so an Enter still held on the yes
reaches no pane.

The note is the action's last line. `review` writes
none, except when the board was opened with no client, where it runs no review and its `✕`
note says so, as `jump` and `panel` do. The review's own lines go to the board's client
(#2630). `i` never leaves the board: it draws the info card in-process. `--failed` marks a
failure or a refusal (#2613): the board draws its `✕` and keeps it until the next key, which also
does its job, except `esc`, which only dismisses it. The note ends with
`· esc dismiss`. Any other note fades after 5 s. A kill that succeeds leaves
`✓ cockpit: killed <label>`, the label read before the kill. When cockpit-tui's pane listing
after the kill fails (#2718), the note is
`✕ cockpit: could not tell if <label> closed: look for it on the board`, and the board's log
line has the listing's words, or `cockpit-tui is older than the plugin: run make tui` for a
board with no listing. An extra-action key
pressed where it is not offered, or `a` on an agent it does not apply to, leaves
a 2 s note.

```
 ✕ cockpit: the pane is gone, nothing killed · esc dismiss
```

The note file is read like the panel's state file: no symlink, a regular file
of at most 4 KiB, one `\n`-terminated line, cleaned by `pick::clean` (a tab is a
space, and control, bidi, line separator and paragraph separator characters are
dropped, #1887). A note that fails those rules is logged and not shown.

A hook folder that is not private gets a `✕` note too. The hook's folders are `subs/`, `writes/`,
`accounts/`, `trace/` (#2119), `review/` (#2112), `msg/` (#2676) and `used/` (#3238) in the state folder's `tmux-cockpit/`. A `subs/`, `accounts/`,
`trace/` or `used/` that is a link, another user's or open to others gets no hook write, and nothing reads it:
not the board, `cockpit-tui accounts` or the doctor (#1921, #1946).
`writes/` holds that rule for the hook's write since #1936 moved its writer into the hook, and
scripts/lib/writes.sh still reads it as it finds it. A `review/` that is a link, another user's or
open to others gets no concession: `cockpit-tui concede` says why and records nothing (#2112).
A `msg/` that is a link, another user's or open to others gets no /clear link, and cockpit-msg
refuses to use it (#2676).
The board puts the first of the seven that the store refuses on its footer as `✕ hooks:` and the
store's line, with what to do, once per run and never over another note (`hook::refused_dir`):

```
 ✕ hooks: /st/tmux-cockpit/subs is not a private folder: it has mode 755: chmod 700 it · esc dismiss
```

A session's log or `.live` in a private `subs/` that the board cannot read is no hook data, and
the first one a fetch meets goes on the footer the same way, once per run, in the words the doctor
uses for it (#1954). A missing log or `.live` is no hook data and no note, and a FIFO or a folder
at a log's or `.live`'s path is one it cannot read, which it does not open. A session's
`subagents/` folder that is there and cannot be listed goes on the footer too, as no subagent, and
so does a subagent's meta file that is there and cannot be looked up, opened or read, which leaves
that subagent out (#1984). So does a meta file that is there and is no meta, which leaves its
subagent out too: a FIFO or a folder at its path, which it does not open, one over 64 KB, and text
that is not a JSON object. A subagent's transcript that is there and that the stat cannot reach,
or a FIFO or a folder at its path, goes on the footer the same way, and keeps its subagent with no
last write (#2026). The board tries each such file again at every fetch: one stat for a FIFO, a
folder or a meta over 64 KB, one read for a meta that is not a JSON object, and one failed stat or
open for a file it cannot reach or read. It reads the file once it can:

```
 ✕ hooks: cannot read /st/tmux-cockpit/subs/<sid>.log: Permission denied (os error 13) · esc dismiss
```

A pane's `@cockpit_subs` that is set and is not a count, such as `x`, ` 2`, `2.0`, `-1` or a
number past 4294967295, goes on the footer the same way, with the pane and the value, cleaned as
the board cleans text it draws and quoted (#2029). The pane's count is 0, so its row draws as one
whose hook counts none:

```
 ✕ hooks: cannot read @cockpit_subs of %3: "x" is not a count · esc dismiss
```

The selection is also kept in
`$XDG_STATE_HOME/tmux-cockpit/board.state` (`~/.local/state` if not absolute), so the next
plain `prefix w` opens on the same pane while it exists, or on the first row when that one is under a closed done line. A `--select %N` wins over
the file. Without either, or when
the pane is gone, the board opens on the first `▲`, else the client's pane,
else the first tile. The file is written on every exit, created new beside it
with `O_NOFOLLOW`, mode 0600, and renamed over it; `COCKPIT_READONLY` skips the
write. It is read back strictly: no symlink, a regular file of at most 64 KiB,
the head `cockpit-board-state 1`, then known `key value` lines: `sel %N` at
most once, then `done show` when the done agents show, then `live show` when the live side does, then at most one `filter <text>` line, the kept
find filter: at most 200 bytes, more than spaces, no control character. The
head is required, and each of the `sel`, `done`, `live` and `filter` lines is
optional. A board before #3281 also wrote `fold <session>` lines: they are read and dropped, so a file it
saved still loads. Anything else is a fresh board
and a 5 s note
`board.state ignored (<why>); starting fresh`. The layout is not kept: every board opens on the list.

```
cockpit-board-state 1
sel %7
done show
filter test
```

The design's first frame drawn from `board.state` before the first fetch is
not built: it would need the fleet's rows in the file, and the file keeps the
selection, the choices for the done agents and the live side, and the filter only. The reopened board shows the loading card for its first fetch.

## The help

`?` covers the whole board, one column, so nothing is cut at 60 columns, and
lists the keys of the layout on screen. Rows that do not fit scroll: the last
line says `↑↓ scroll  esc back` and, at its end, `1-28 of 41`. Any other key closes it.
Every screen's `?` is the same code. The list's:

```
Keys
move
j k  ↑ ↓  row
⇥ ⇧⇥      next / previous agent
1-9       agent by its number, which stays while the board is open
g G       first / last
u         next one that waits for you
[ ]       scroll a screenful
n p       next / previous session

act on the selected agent
Enter     open this pane, close the board
a         answer / ask this agent
r         review its diff
f         panel for this pane
i         info for this pane

view
?         this help
d         show / hide the agents that are done
v         tiles / list
^L        sort again
q esc     close the board

from any pane, after Ctrl+Space
0 2 5     open window 5 of session 2
0 2       open session 2

on a row
▲         waiting for you
✕         failed
●         running
✓         done
○         idle
◆         changes for you to review
↵         it has your review. If it's still in its box, press Enter
5m        for how long, such as waiting or running
dirty     done, with uncommitted changes
▎         the row you are on
◂         the pane you came from
not updated  tmux does not answer, so what you see is old
esc back
```

The rows on the numbers stand there only while a key of the prefix table is bound to them
([Session numbers](status-bar.md#session-numbers)), and name your own prefix and key. Each mark has the color that it has on a row.

The tiles' help lists `h l ← →` as columns, `1-9` as tiles by number, `[ ]` as
pages.

## The triage overlay

Phase 2, not shipped. It answers a blocked agent in place rather than attaching
to its pane, and reserves the action line `deliver %N`. Its design is on
[#61](https://github.com/TzachiSh/tmux-cockpit/issues/61), in the research
lane's `ux.md` §2.

## The question window

`a` on a `▲` agent whose transcript holds an open AskUserQuestion of its main thread shows that
question in place of the board (#1506). It is to read: the answer is given in the pane, which
`Enter` opens. The board's transcript fold reads the question each tick, so the window reads no
transcript and starts no process.

The title says which question it is and who asks, as `Question 1 of 3 · from Lead`. With several
questions the first row has the header of each, and the one on screen is blue and bold. Below
it are the question, `You can choose several.` where that is so, and the answers, each with its
description in full. The answer you are on has its mark `▎` (`>` in ascii), its number and its
name in blue and bold. It also shows the preview its agent gave it, if any, under its
description after a `│` gutter (`|` in ascii): at most half the window's rows, from 2 to 12, each
line cut to the width by `…`, then `… N more lines` for the rest. A tab in it shows as one space.

An option's tags ([ask.md, "Tags"](ask.md#tags)) are not shown as text. `Recommended` stands at
the right of an answer with a `rec` tag, but not of one tagged `risk: high` or `undo: no`, nor of
one whose text keeps a `[risk:` or `[undo:` that is not well formed. A high risk, and that an
answer can't be undone, always show in the warning colour under its name, as
`⚠ high risk · can't be undone`. The name and that line stay in sight while you scroll through a long
answer, and where such an answer is below the last row, that row says so, as `… 14 more: ⚠ high risk`.
`i` shows the rest for each answer: its risk, whether it can be undone and why the agent suggests
it, under a line that says that the agent wrote this and nothing checks it. An action tag at the
end of the question gives a line there too, `The agent says this is: merge PR <n>`, `clean up
lane <branch>` or `continue the queue`. When the answers' quantities compare, each has a bar
line, as `size ███▊ 3mb`, and a qty that does not compare has the line without a bar. A tag that is not
well formed, an action tag included, stays in the text.

| key | does |
|-----|------|
| `Enter` | open the pane and close the board, as `Enter` on its row does |
| `↑` `↓` `j` `k` | move between the answers. One taller than the window scrolls a line at a time before the cursor leaves it, and `↑` on the first one scrolls up to the question |
| `←` `→` `⇥` `⇧⇥` | the previous / next question |
| `i` | the risks of the answers, and back |
| `esc` `q` | back to the answers, or to the board |
| `?` | the keys |

When a new read finds the pane's question gone (answered or dismissed in the pane, or the pane
closed), the window closes with the note `the question is no longer open`; when it finds
another one in its place, with `a newer ask replaced it`. A board too
small for the window shows `Make the window larger or rotate`, and any key closes it.

## The info screen

`cockpit-tui info %N` is what `prefix i` opens, in a popup that runs it through
`scripts/cockpit-info` (#2107). `@cockpit_info_key` still names the key, and `off`
unbinds it. In the board, `i` draws the same screen
as an overlay over the selected pane and `esc` returns to the board. The board
no longer exits with `info %N` for the wrapper, and `cockpit-board` has no
`info` arm: an `info` line from an old binary is an unknown verb. The module is `info` (the
screen) and `data::info` (the facts). Both are in the module table, in
[docs/contributing/tui-code.md, "Modules"](contributing/tui-code.md#modules).

It shows, in this order, and leaves out what is not there: `pane`, `folder` (the pane's cwd),
`set to` (`@cockpit_dir`, and `missing` when the directory is gone), `works in`
as `<dir>  (<source>)`, the work dir (#452) and in words where it comes from, `set for this pane`, `its last commands ran
there`, `Claude's folder` or `the pane's folder` (#1355), `repo` (the git root), `branch` when HEAD is on one,
`state` with its mark and `@panestate_msg` or the whole question, `choices` of that question, `job` with `@cockpit_job` for a viewer pane
bound to a background job (#460), the `doing` / `said` / `asked` rows with their
ages and the `/btw` pointer for an agent pane, `review` with the queued review's buffer,
`changes`, what they are compared with and 10 letters of its commit, `chat id`, the Claude Code session, `title`, `cockpit` (the version, and the binary's path when the plugin asks for another version) and `reviews in`, the review dir, with its pinned and
delivered counts. The git root and the review base are Rust, on the `gitsafe`
flags: the base is `review_base` from `review-diff.sh` (since-review, branch,
uncommitted), so the screen names what `prefix r` diffs against. The shell's
`review_base` splits its ref rows on the US byte and the Rust one on a tab
(`%09`), so on each side an empty upstream field keeps its place and
`origin/HEAD` serves as the base when the branch has no upstream, ahead of a
local `main` or `master`. The root reads as `tmux-review`'s does. A
folder in no repo, where git exits 128 and no `.git` sits on the walk up to
`GIT_CEILING_DIRECTORIES`, has no `repo` row. Any other failure, a repo git
refuses or cannot read, a folder that is gone, a crash or a git that never started, reads
`git could not read the repo at <dir>` (#2572). A folder in no repo and a repo with no
commit yet have no `changes` row (#2660). When git fails to read HEAD (any answer but a sha
or `rev-parse`'s exit 1, #2277) or any read of the base fails, the row reads `git could
not read the review base` (#2572); `merge-base` finding no merge base is an answer, and
the base is uncommitted.
Each read has a limit: the root's and HEAD's `rev-parse` 2 s each, and the base's reads
20 s together. A git past it is killed with its process group, and the row reads
`git timed out after <N> s`. A root that timed out or could not be read leaves no base
and no review dir, since both follow the root.

Text from outside (a transcript, a title, a path) is cleaned by `pick::clean`
before it is drawn (a tab is a space, and control, bidi, line separator and
paragraph separator characters are dropped, #1887). It is not a text-entry
screen: `esc` and `q` close it, `↑↓` `j` `k` `PgUp` `PgDn` scroll, `?` lists the
keys.
`tmux-review --info` is gone.

**`cockpit-tui info --json %N`** (#452) prints one line,
`{"dir":"<path>","source":"<source>"}`: the work dir by the board's rule (`dir` in
[data::Pane](contributing/tui-code.md#datapane)) and its source as `workdir --source` prints
it (#1355), for scripts. The screen's root, base and review dir follow that work dir (#500),
as `prefix r` does since it asks `workdir` for its tree (#470). For every pane, the
screen and `info --json` name the folder and source `workdir --source` prints, by
the one rule (`pane_work`, #2467): an agent's off the board's own row and
candidates, never a
`claude agents` lookup (#1355), and a pane the board does not count, or an agent's
whose folder is not on disk, its `@cockpit_dir` when that is a folder, else its cwd.
For a pane that runs Claude Code and holds no session id, the `doing`, `said` and `asked` rows
still ask `claude agents` for the transcript, by the board's own call and its 2.5 s limit. When that call gives no list, one row says why, such as
`doing  not known: claude agents failed` (#2323), and so does one when it cannot tell
which of several agents in the pane is in front (#2969).
For another agent in front of such a claude, or after it, the screen has no `doing`, `said`, `asked` or `/btw` row, and
`state`, `session`, `title` and the work dir follow the board's row (#2976). `set to` still
shows the option as it is.
The path is decoded as lossy UTF-8, as
every tmux read is: a byte that is not UTF-8 becomes U+FFFD. Exit 0 with the
line, exit 1 and nothing on stdout when the pane is not there, and exit 2 for a
missing or malformed pane id.

**`cockpit-tui workdir %N`** (#500) prints the folder a pane works in, the
path alone and a newline, for tmux-review and every shell reader (goto reads
`pane_dirs`, its own list): the board's
`dir` for an agent's pane, and for any other pane its `@cockpit_dir` when that is
a folder, else its cwd (#2467). `workdir --source %N` (#1343) prints `dir`, a tab
and the source that named it: `declared`, `active-in`, `session` or
`pane-cwd`. A transcript's cwd may hold a tab, so split at the last one. It reads
the pane with one `display-message` of the board's own format, which holds its id,
`@cockpit_dir` and cwd, and the cwd once more at its end with only a `\x1f` made a
space, so a tab or a newline in a folder's name stays (#1189). A failed or short
read is exit 3, never a pane taken for no agent's. It runs the fetch's per-row code
(`row_pane`, `work_candidates`, `workdir::choose`), so its agent test and its order
are the board's. Unlike the fetch it never runs `claude agents`: a pane with no
`@cockpit_session` and no bound job's `@cockpit_job_session` (#448) has no
transcript to read, so its dir is `@cockpit_dir`, else `@cockpit_cwd`, else its
launch dir. An agent's dir that is
not on disk (#507), a removed launch dir or a name that is not UTF-8, which the
lossy decode turns into a path that does not exist, gives way to the rule of any
other pane: the board still draws that path, and a script gets the folder every
shell reader names. That rule never reads `@cockpit_cwd`, a claude's hook cwd that
is stale once that claude is gone. Its last answer, the cwd, is not checked, as
tmux may give a pane a folder since removed. The panel's capture, the info screen
and the window `accounts start` opens take the same rule (`pane_work`), and so do
the branch popup's goto and `msg who` for each pane. While tmux does not answer the
read of the agent list, a pane with no `@panestate` that the test takes for no
agent's may run one the list would name, so the panel's capture, the info screen and
`accounts` say why instead of a folder: the info screen and `info` show the error,
the panel neither opens nor sends, `accounts start` opens no window and `accounts
switch` restarts nothing (#2467). So do they when tmux does not answer the read of
the pane itself. A pane with `@panestate` is an agent's without the list, and keeps
its folder. Goto and `msg who` read every pane in one list and still give such a
pane the plain folder (#2683). Lossy
UTF-8, as above. Exit 0 with the line. Exit 4 and nothing on stdout when the pane
is not there, an exit no board before #2467 gives, and exit 3, a line on stderr and
nothing on stdout when tmux does not answer the read, or the read of the agent list,
without which an agent's pane would pass for no agent's. Exit 2 for a missing or
malformed pane id, with the usage on stderr only. Every shell reader of a pane's
folder (`pane_workdir`, `scripts/lib/workdir.sh`) asks it for every pane and takes
its answer, with no rule of its own (#2168, #2467): exit 4 is status 1, a gone pane,
and exit 3 status 2. A call past its 3 s bound gives status 4 and no folder, and
`pane_no_dir` says
`cockpit-tui workdir took over 3 s for the pane %N` (#2640). Any other exit, exit 1
included, and an answer that is neither empty nor starts with `/`, give status 5
and no folder: a board that does not answer as the plugin needs, as an older one
answers exit 1 for a pane it does not count. `pane_no_dir` says `cockpit-tui
workdir did not answer as the plugin needs for the pane %N: cockpit-tui is older
than the plugin: run make tui`, stale_fix's fix (#1987), never that the pane is
gone. A board
`tui_state` refuses is not asked: for every pane `pane_workdir` then gives
status 3 and no folder (#2146).

**`cockpit-tui workdir --set <dir> %N`** (#2118) makes `<dir>` the pane's folder set by
hand: one `display-message` of the board's own format, then one tmux call that sets
`@cockpit_dir` and `@cockpit_folder`, the name of the folder the board then picks for the
pane (goto's per-row code, `pane_dir`, on that row with `<dir>` in place of `@cockpit_dir`).
So the tab, the border and the board name a folder set by hand at once. `agent-state dir`
runs it. cockpit-tui's hook at `SessionEnd` puts a recorded dir back by the same rule and write,
in process (`data::set_workdir`, #2112). Nothing on stdout. Exit 2 and
one line on stderr for a `<dir>` that is not an absolute path to a folder that is there, or
holds a control character, and nothing set: the rule the session hook takes its folder by
(`data::workdir::settable`). Exit 1 and one line, and nothing set, when the read fails or
answers with another pane's row (`pane_answer`, the test `one_row` and `label_of` make of
their reads), or when the write fails (`COCKPIT_READONLY` refuses it). Exit 2 with the usage
for a missing or malformed pane id. It is no hook verb, so the hook ABI stays 5. A board with
no `--set` answers with its old usage line and exit 2, which `tui_stale` reads as older than
the plugin: both callers say `TUI_BUILD_MSG`, `make tui`.

**`cockpit-tui label %N`** (#1407) prints how a message names that pane, `session:window ·
name` (`data::Label::spelled`), cleaned of control and bidi characters, alone on one
line. A pane the board's agent test counts is named by its description, `@cockpit_desc` (#3064), else its session name, `@cockpit_title`,
else its folder's name, in the order the plugin's `@cockpit_agent_name` gives, and any
other pane by its window name (#2116), or by its program beside the pane that tmux names the window after (#3064), as the panel's header
reads it. Always `·`, as the shell's own notes spell it. Exit 0 with the line, else nothing
on stdout. Exit 1 when the pane is gone or tmux is not reachable. Exit 3 when tmux does not
answer the read of the agent list, `@cockpit_agents_glob`, which the agent test needs, so
the exit says nothing about the pane. Exit 2 for a missing or malformed pane id, or a second
argument, with the usage on stderr only. The shell's one way to a label is `label_ask` (`scripts/lib/label.sh`), which says
`the pane` whenever the binary cannot answer: a gone pane, an unread agent list, or a hang
past its bound. A board `tui_state` refuses is not asked, and a caller that says why gives
`tui_refusal`'s line from its own check (#2146). The shell builds no label of its own.

**`cockpit-tui msg send`** (#1575) passes a message from one agent session to another,
**`cockpit-tui msg read`** prints it for the receiver, **`cockpit-tui msg list`** prints a
session's unread messages (#2670), and **`cockpit-tui msg who`** lists the sessions that can
receive one, by name (#3064). A send runs only as `scripts/cockpit-msg send`, which names
cockpit-msg in the command it prints, and the board run as itself refuses one (#1751).
[Messages between sessions](reference/states.md#messages-between-sessions) holds their rules,
the store and the exit codes.

## The board as the review queue

`prefix r` opens the board, the same command `prefix w` runs, and
`@cockpit_review_window on` opens it in a window. The fzf fleet queue is gone, and
`tmux-review --fleet` went with it. `r` on a row opens the review loop as before.

**What git says.** The row says no more than `dirty` and, when agents of one repo differ in it, the branch
([above](#the-board)). `--json` has the diff stat as `diff`: `+a -d`, the lines added and deleted in tracked files
(a staged new file is tracked), then `?N new` for untracked files, whose lines
count nowhere (#454), an untracked nested repo one of them (#2402); `?N new` alone when only
untracked files changed, `clean`,
`no repo`, `unresolved`, `git slow`, `git timed out` (#2367), `git wait failed`
(#2459), or blank while a folder's first scan is
under 1 s old (#2363, below). The stat of a repo with untracked files needs git
2.34 or later, for `add --sparse`, which in a sparse checkout adds an untracked
file outside the cone too. In a sparse-index repo the count and the review write
their index copy full, as `add -N` in git before 2.56 can crash on a sparse one (#2412).
`prefix r`'s review still diffs untracked files in
full. The branch is `⑂@<short sha>` on a detached HEAD. `--rows` and `--json` carry the same string as `loc`:
`repo⑂branch`, the repo being the project's name, plus ` · wt <name>` in a linked worktree, `@<short sha>` for
the branch when HEAD is detached. The branch, the sha and the worktree come from
the HEAD and `commondir` files of the git dir `rev-parse` finds (#2467): an
unborn HEAD names its branch, a detached one its sha cut to 7 characters, and a
reftable repo, whose HEAD file names `refs/heads/.invalid`, asks git instead.

A folder in a repo whose git dir or common dir, as `rev-parse` printed them, does
not resolve reads `unresolved` (#2094), as after a worktree removed between the
two reads. So does a folder whose `rev-parse` answer is not the three lines the
board can read, as when a printed path holds a newline (#2328), and one whose
HEAD file cannot be read or holds neither a ref nor a sha (#2467).
So does a folder where git fails while it or a folder above it holds a `.git`: a repo git refuses
(`safe.directory`) or cannot read. A folder that is gone reads so too (#2662).
Which repo it is in, and whether it is a linked worktree, are then not known, so
the row has no branch, `loc` is empty, `diff` is `unresolved`, and no
diff scan runs for it. The next read of the folder, within 10 s, or later for a
slow repo (below), looks again. `no repo` is a folder
with no `.git` on the way up, the rule the info screen and the branch popup share.
In a bare repo git finds no work tree, so its folder reads `unresolved` when a `.git` is on the way
up, as where `.git` itself is the bare repo, and `no repo` when none is.

One slow repo holds up no read (#2363). A folder's scan has two steps: one
`git rev-parse`, which finds its repo, with a read of its HEAD for the branch,
then the diff scan, which counts. Each read runs the rev-parse of every folder
it scans before any diff scan, so a slow count holds up no other folder's repo
and branch. The board's reads wait for no scan, so its first paint does not wait
on git. A new folder's counts reach the board one tick after they land. A
one-shot read (`--json`, `--rows`, `info`) waits up to 1 s (`GIT_WAIT`) for the
scans it starts, as its output is final, with no next read to fill in counts. A
folder whose scan is still running then keeps the facts it had. One with no
counts yet has a blank diff while its scan is under 1 s old, and reads
`git slow` past it. Either way it shows its repo and branch, `loc` and the
branch, once its rev-parse answered, and an empty `loc` and no branch
while that has not answered either. A one-shot read waits that 1 s, so it never
shows the blank. The read does not kill the scan: its facts land at a later
read, and no second scan of that folder starts while it runs.

Each git a scan runs has a limit (#2367): 2 s for the `rev-parse`, and a
reftable repo's reads of HEAD after it, together (`PROBE_WAIT`), and 20 s for
all of the diff scan's git together (`SCAN_WAIT`). A git past it is killed with
its process group, and the folder reads `git timed out` in place of its facts,
with no `loc` when the `rev-parse` or a reftable read timed out, until its next
scan. A git whose exit cannot be waited for reads `git wait failed` the same
way. A git that writes, such as the branch picker's switch, has no limit: a kill
in the middle of a write can leave `index.lock` or a half-written index.

A diff scan works on a copy of the repo's index in a private folder under
`TMPDIR`, `cockpit-tui-idx.<pid>.<hex>`, and removes it when the scan ends. An
exit that leaves a scan running removes that folder too (#2387): the board's `q`,
the board's SIGHUP and SIGTERM, the tty hangup watch, a panic, the end of
`--json` and `--rows`, and a stdout they cannot write to. Only the board sets a
SIGHUP and SIGTERM handler, and it does this with async-signal-safe calls only.
The git still running ends with the process, and that count is lost. Up to
64 scans hold a place for this. Past that a scan still runs, and tui.log says
its folder stays on an exit. Whatever stays is removed by a later cockpit-tui's
first scan once it is an hour old: that, a SIGKILL, a SIGINT, and a SIGHUP or
SIGTERM to `--json`, `--rows`, `info` or `diffstat`, which keep the default
action.

A slow repo is scanned less often. A folder's facts are scanned again 10 s
(`GIT_TTL`) after the read that takes its scan, or 4 times as long as that scan
took (`GIT_SCAN_K`) when that is longer, and at most 20 s (`GIT_TTL_MAX`). The time
is that folder's own scan, not the read's. A scan of 4.5 s, three full-tree git
steps of about 1.5 s on a Windows drive under WSL, waits 18 s, so git runs a
fifth of the time for that repo rather than a third. On a Linux disk a scan
takes well under 0.1 s, and the period stays 10 s. So the counts on a slow
repo's row can be up to about 31 s old: up to 20 s before the next scan starts,
a 1 s tick for a read to start it, that scan's own time (up to 9 s), and one
more tick, as a scan still running at a read lands for the next. A pane
changing state still scans its folder again once its facts are 3 s old,
however slow the repo, so a slow repo whose agent flips every few seconds still
scans back to back.

Each tmux call waits at most 2 s (`TMUX_WAIT`, #2364), and a read makes at most
T + 5 of them, T the tiles with rows on screen: one list-panes, one read each of
`@cockpit_agents_glob`, `@cockpit_warn_5h` and `@cockpit_warn_7d` until tmux
answers it, then the previews' batch, and when tmux stops the batch at a gone
pane or its answer does not split, at most one more call a tile (#2369). Each of
those three options is read at most once a read: one that gets no answer stays
unanswered for the rest of that read, and the next read asks again (#2371). Once
answered, an option is kept and never read again. So a read's tmux calls take at
most (T + 5) × 2 s, and it waits for no git scan (#2363). The list view captures
one pane, so its bound is 5 × 2 s. A one-shot read (`--json`, `--rows`, `info`)
waits up to 1 s more for its git scans. A tmux that stops answering costs at most
5 × 2 s: a list-panes past its wait fails the read before any option or preview,
and after a list-panes that answers, each option's read past its wait ends that
option's reads for the read, and the first preview call past its wait ends the
previews. The board shows "tmux is not answering" once a read has taken 3 s, so a
slow tmux can show it while a read is still running.

**Where the facts come from.** `data/fleet.rs`, on a thread of its own that the
fetch starts. One scan per distinct folder however many panes share it, at most
8 per read and one per folder across reads, and the gitsafe flags. The tree the
agent works in is the one `data::workdir::choose` picks, in the order
[data::Pane](contributing/tui-code.md#datapane)'s `dir` note gives (#452, #1343). A relative path
never counts and gets no facts. The list still makes no pane capture.

**Verbs.** `cockpit-board` gains one line, `kill %N` (#288 removed `request %N`).
`kill %N` kills the pane, not its window (#301). The board writes the pane id
and the `#{window_id}` it showed (`%12 @9`, not the name: automatic-rename gives
agents the same name) to `$COCKPIT_ACTION.expect` first. The wrapper checks the
pane id is the action's, compares the window id with the window the pane is in
now, and kills the pane in the same tmux call. It refuses with a `✕` note if
the pane moved to another window, if the file is missing, empty, names another
pane, is a bare `@<digits>` (an older binary's, whose confirm promised the
window) or a symlink, if the pane is gone, or if tmux failed to read the pane or cut its
answer three times, each with a reason of its own (#2933). The `✓` note and the log carry
the pane and the `session:index` and name of its window.
The board's key for it is `x`, one of its extra actions (#228).
