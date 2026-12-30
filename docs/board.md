# Using the board

This page is how to use the board, `prefix + w`: open it, read a row, jump to an agent,
the tiles, the info screen and the board as the review queue.

`prefix + w` opens every agent pane in a list: who needs you on top, then a group per
tmux session, with the state glyph, what the agent is doing and how long it has been
doing it. A folded session still shows its blocked agents. `v` swaps to the tiles, one live `capture-pane` per agent.
`↵` jumps to the agent you are on and closes the board. The popup's title is
` board `. `/` narrows the list as you type, over the session, window, title,
state word and last line; `↵` keeps the filter and `esc` clears it.

See [the board screen](#the-board) for what it looks like.

It is the plugin's required binary, `bin/cockpit-tui`, fetched by `install.sh`
(or by `scripts/tui-fetch` by hand, or built with `make tui`, Rust >= 1.88).
Without it the binding prints one message and exits 0.
The board is the fleet view: every agent pane, in the list or the tiles, and
the one place to act on them, one agent at a time.

The board renders and decides. It never acts. It writes one line,
`<verb> <pane-id>`, and `scripts/cockpit-board` carries it out. A jump is its own
`switch-client`, `select-window` and `select-pane`. `r` runs `tmux-review`, `f` runs
`cockpit-panel` and `L` runs `tm -r`. `m` runs `cockpit-tui accounts switch` and `R` runs
`cockpit-tui resume restart`. `x` is the script's own checks and tmux calls. So is `o`, with
the [resume rules](layouts.md#resume-rules) from `cockpit-tui resume`.

After `r` review the board comes back on the same pane. A review leaves no note: the client's
status line says its outcome. `f` ends the board: the client goes to the pane, and the panel opens
there (#3062). A failure
(`✕`) stays until a key. `i` never leaves it: the pane's info draws over the board.
`@cockpit_board_return off` makes every action that comes back one-way (review, kill,
resume, switch, restart and a cancelled `L`, the layout saves), except that a `✕` note brings the
board back once to show it (#2583). The last selection, the folds and a kept filter are kept in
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

The list alone, as a board under 96 columns draws it, shown here 100 columns
wide so every cell fits: 13 agents in 4 sessions, the first `▲` selected. At 96
columns and over the list shares the body with the [right pane](#the-right-pane).

```
┌─ board ──────────────────────────────────────────────────────────────────────────────────────────┐
│  13 agents, 2 needs you, 1 error                                                                 │
│                                                                                                  │
│  Needs you ────────────────────────────────────────────────────────────────────────────────────  │
│▎ 1 ▲◆ 0 api · server         Do you want to run npm test?                                  4m12s │
│  2 ▲  2 web · docs           plan ready: approve?                                            38s │
│  3 ✕  0 infra · terraform    terraform plan: state lock held                               6m02s │
│  ▾ api ─────────────────────────────────────────────────────────────────────────────── ▲1 ●2 ✓1  │
│  4 ●  1 api · tests          Runs cargo test --workspace                                   1m03s │
│  5 ●  3 api · migrate        Edits migrate.rs                                                22s │
│  6 ✓◆ 4 api · auth           Pushed PR #231, waiting on review                               12m │
│  ▾ infra ───────────────────────────────────────────────────────────────────────────── ✕1 ●1 ○1  │
│  7 ●  1 infra · dns          Runs dig +short api.internal                                     9s │
│  8 ○  2 infra · k8s          idle                                                                │
│  ▾ ml ─────────────────────────────────────────────────────────────────────────────────── ●1 ✓1  │
│  9 ●  0 ml · train           Runs python train.py --epochs 40                                41m │
│    ✓  1 ml · eval            Wrote eval/test_report.md                                     2h05m │
│  ▾ web ──────────────────────────────────────────────────────────────────────────── ▲1 ●1 ✓1 ○1  │
│    ●  0 web · ui             Runs pnpm test Board                                          3m40s◂│
│    ✓◆ 1 web · checkout       Opened PR #88: card form a11y                                   25m │
│    ○  5 web · a11y           idle                                                                │
│                                                                                                  │
│  Enter jump  a answer  r review  f panel  i info  space fold  / find  ? keys  esc close          │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

The board is drawn in the frame that all of cockpit's screens share: one border, a first row, the
rows, and the key line. In its popup the border says `board`, and in a window of its own the first row
starts with `Board`. The first row is the agent count, how many need you and
how many are in error, and `stale` while reads fail. When it does not fit,
whole parts drop, never a cut word: the agent count first, then a kept filter,
then the error and needs counts, and `stale` last.

While `@cockpit_poll_err` is set, the line ends with why the agent view cannot
poll, in the error colour, as the agent states and jobs may be old
([what it holds and what clears it](reference/states.md#agent-view-and-background-jobs),
#1738):

```
 3 agents, 1 needs you, ✕ agent view cannot poll: no claude on PATH
```

Its message is cut to fit beside `stale`, and the part drops before
`stale` alone. A failed read keeps the message of the last good one, and
only `stale` then says that it may be old.

A row is the selection mark, its digit, the state glyph and review mark, the
window index, how the pane is named, what the agent asks (`▲`) or is doing, and its
age. What it does stands in plain words (`data::words`, #3281): `Edits panel.rs`, and `Edited panel.rs` once
that step is over. One that did not end well says so: `Failed: edit panel.rs`, or `Refused: edit panel.rs` when you or a
permission rule said no. A command that Claude left running says `Started in the background:`. A shell command shows its description as Claude wrote it, and without one `Runs` and the command, less
the `cd` and the variables before it. A message names the agent that gets it. A `▲` that waits for a permission says `Asks to`
and the step. With two open calls of the same tool the hooks don't tell which one waits, so it says `Asks for a permission`. And a `✓` says the last thing the agent said. Long text is cut at its end, and a password, key or
token in it shows as `[hidden]`. An idle agent says `idle`. With another program than a shell, such as codex or `vim`, in
front of a claude stopped with ^Z, or an agent after one that ended there, the row says `no known state`: that
claude lends it no state, text, title, session, subagents or account (#2976). Only the question of a
claude that still waits there stays, as `claude, stopped behind it: <question>`. An ended agent's state glyph is `◌` (`~` under
`COCKPIT_GLYPHS=ascii`), not the subagent tree's end-unknown mark. `◂` marks
tmux's active pane. The selection is
`▎` and bold text in the value colour. Under
`NO_COLOR` the row is reverse video, so the selection still shows. The name of a session, a branch and
a worktree that has no room is cut in its middle, as two of them often differ only at the end.

**How a pane is named.** `Builder · shop/web · Draws the shop page`: its name, its project and
folder, and its description (#3064). The project is the repo, one name for all its worktrees, as in
the panel's Saved prompts, and outside a repo it is the folder. A folder with the project's name is not said twice. With no
description the title stands there, unless it only says the folder again. The row, the tile and the detail
panel's title all use this order. When the room is short, a pane with a name has its description cut first,
then the folder goes, then the project. The name stays to the last, and is cut in its middle, so `Builder1` and
`Builder2` stay apart. In a pane with no name the title tells it from the others of its project: the project
goes first, then the folder, and the title is cut last. With no title either, the folder stays.
In the list the names take up to half of what they share with the message, and a message keeps at
least 8 cells at 40 columns.

**Order.** The first group is `Needs you`: every `▲` and `✕`, whatever its session (#3281). Then
one group per tmux session, by name. Inside a group, `(state rank, pane id)`. The tiles stand in the
same order. The rows are sorted when the board opens, on `^L`, and when you go to an agent that newly
waits. At no other time does a row move: an agent that starts to wait or finishes changes in its place,
and a new one stands last in its session. The first line names one that newly waits, `New: Cart  u goes
there`, with `+1` when there is one more. `u`, or a tap on the name, sorts the rows and selects it. The
header `Needs you` takes no key and does not fold.

**Folding.** `h`, `space`, `↵` on a header, or `-` fold a group to its header,
which counts what it hides and shows every `▲` and `✕` row it holds, so
folding never hides an agent waiting on you:

```
│  Needs you ────────────────────────────────────────────────────────────────────────────────────  │
│  1 ▲◆ 0 api · server         Do you want to run npm test?                                  4m12s │
│  2 ▲  2 web · docs           plan ready: approve?                                            38s │
│  3 ✕  0 infra · terraform    terraform plan: state lock held                               6m02s │
│  ▾ api ─────────────────────────────────────────────────────────────────────────────── ▲1 ●2 ✓1  │
│  …                                                                                               │
│▎ ▸ infra ────────────────────────────────────────────────────────────────── 2 folded · ✕1 ●1 ○1  │
│  ▸ ml ──────────────────────────────────────────────────────────────────────── 2 folded · ●1 ✓1  │
│  ▸ web ───────────────────────────────────────────────────────────────── 3 folded · ▲1 ●1 ✓1 ○1  │
```

Nothing unfolds by itself: a new session appears unfolded, and a folded
session that gains a `▲` stays folded and shows the row. A fold leaves the agents under `Needs you` where they are. A digit or `u` that
lands in a folded group unfolds it. Folds are kept in `board.state`.

**Selection.** The selection is a pane id, or a session name on a header,
never an index. A refresh finds it by id and keeps it on the screen row it had,
so the viewport moves and the cursor does not. A pane that is gone gives way to
the row now at its place in the same session, else that session's header, else
the first row. Folding the selected agent's group moves the selection to the
header, unless the agent is `▲` or `✕` and stays on screen.

**Digits and scrolling.** `1`-`9` are the first nine agent rows on screen,
renumbered as the list scrolls, a screenful at each `[` `]` `PgUp` `PgDn`. A
header takes no digit. The right end of the key line says which agent is selected, `3 of 13`, and
nothing on a header.

**Find.** `/` opens a field at the top of the list, and the list
narrows as you type. Find reads each agent's session, window index, window
name, title, the pane's name, its project, folder and worktree, state word (`needs`, `error`, `running`, `done`, `idle`, `no known state`) and its
message or doing line. Space-separated terms must all match, each anywhere in
those fields, ignoring case. It is a substring narrowing, with no fuzzy
ranking. Find also reads each agent's subagents' types and descriptions, so
`explore` finds the agents running an Explore subagent. A session with no match hides.
One with a match shows unfolded while
the field is open, and its fold is kept for after. The matches are renumbered
`1`-`9` as any rows are, and the count at the end of the key line is of the agents that match:

```
┌─ board ──────────────────────────────────────────────────────────────────────────────────────────┐
│  13 agents, 2 needs you, 1 error                                                                 │
│                                                                                                  │
│  Find: test▏                                                                                     │
│                                                                                                  │
│  Needs you ────────────────────────────────────────────────────────────────────────────────────  │
│  1 ▲◆ 0 api · server  Do you want to run npm test?                 +42 -7 ⑂feat/rate-limit 4m12s │
│  ▾ api ─────────────────────────────────────────────────────────────────────────────── ▲1 ●2 ✓1  │
│▎ 2 ●  1 api · tests   Runs cargo test --workspace                  +42 -7 ⑂feat/rate-limit 1m03s │
│  ▾ ml ─────────────────────────────────────────────────────────────────────────────────── ●1 ✓1  │
│  3 ✓  1 ml · eval        Wrote eval/test_report.md                          +15 -4 ⑂exp-40 2h05m │
│  ▾ web ──────────────────────────────────────────────────────────────────────────── ▲1 ●1 ✓1 ○1  │
│  4 ●  0 web · ui       Runs pnpm test Board                          +120 -33 ?2 new ⑂main 3m40s◂│
│                                                                                                  │
│  Enter keep  ↑↓ move  F1 keys  esc clear                                                 2 of 4  │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

The selection stays on its agent while it matches. When the filter drops it,
it moves to the first match. `esc` clears the filter and closes the field, and
the selection stays on the agent find took it to. `↵` keeps the filter: the
field closes, the list stays narrowed and the first row names it,
`Find: test`. Kept, the folds apply again, except the group of the agent
you picked, which unfolds (as a digit's pick does). `/` edits a kept filter,
and `esc` on the list clears it before it would close the board. The kept
filter is written to `board.state`, so the next board opens narrowed.

With no match the field stays, and the list says so and what find reads. The count is `0 of 13`,
and `↵` still keeps the filter as typed:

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
never the transcript's. The info screen's `session` row is the pane's own session, else
the job's, as `--json`'s is (#1267). The rule, its residual false bind and how the poller
starts are in
[reference/states.md](reference/states.md#agent-view-and-background-jobs).

**Subagents (#313).** An agent with subagents running or failed carries a
badge, the first of its row's extra cells, in two widths by the room the row
has: `✦2·1✕` (running, then failed, the failed count only when there is one), then
their total, `✦3`, which takes 3 cells. The pane's own name and 8 cells of the message come first, so
beside a long name a 40-column row has no badge. Done subagents never count: an agent whose subagents
are all done shows no badge, and its tree still lists them. The badge is in
the error role while a subagent has failed, else the running role. `&` is the
badge in the ascii tier.

Running is the subagents whose `subagents/` files say they run. With no files
to read, it is the hook's `@cockpit_subs`, the background subagents in flight
at the agent's last Stop. An ended agent (#301) runs no subagent, whatever its
files say: its badge counts none running, shows only a failure, in the meta
role and dim, and its tree draws its running and idle subagents with `◌` and
no age.

The board draws its rows before it reads any subagent file (#2876). A thread
of its own reads them after the first rows are drawn, one session at a time:
the selected agent's first, then those that need you, then the rest, again
after every fetch. Until an agent's read lands, its badge is `✦…` in the meta
role, its tree has no line, a filter keeps it shown, and a done agent whose
hook counted subagents at its last Stop is drawn running. A read that takes
over 20 s is left to finish on its own: its agent keeps `✦…`, drawn by its
own state, the other sessions go on, and the read is used when it lands.

**Spent (#2673).** A pane that auto mode left on its closed account, as unsent or queued text may be
lost, its turn ended in an error (#2838) or its claude runs in a sandbox (#3037), reads `spent` after its
badge, in the error role, and its tile reads `spent · m switches` after the account's name, while
`m` is offered on it. A narrow tile drops the model and the context first, then the allowance, then
the account's name, and shows the context alone only where not even the notice fits. A row too
narrow for `spent` drops it and the cells after it ([accounts.md](accounts.md#auto-mode)).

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

`s` opens the selected agent's tree under its row. On a header, `s` shuts every tree in
the session when all are open, else it opens them all.
Trees never open on their own, and which are open is kept in
memory only, not in `board.state`, and a tree whose subagents all go (`/clear`)
shuts, so the next session's do not open it. The footer offers `s tree`, or
`s hide` when the tree is open, only where the tree gets a line: not in a
folded group, nor in a list too long to leave a row spare. There `s` opens
nothing and says `no room for its subagent tree` for 2 seconds:

```
│  Needs you ────────────────────────────────────────────────────────────────────────────────────  │
│▎ 1 ▲  0 api · server       Do you want to run npm test?                            no repo 4m12s │
│  ▾ api ────────────────────────────────────────────────────────────────────────────────── ▲1 ●2  │
│  2 ●  1 api · tests    Runs cargo test --workspace                      ✦2·1✕ +42 -7 ⑂main 1m03s │
│     ├ ✓ 2 done                                                                                   │
│     ├ ● Explore         find auth callers in src/auth                                12.4k 2m12s │
│     ├ ✓ Explore         map callers                                                     9k 1m35s │
│     ├ ✕ general-purpose fix lint in tui/src                                            842 1m08s │
│     └ ● Plan            draft the migration plan                                      3.1k   45s │
│  3 ●  3 api · migrate     Edits migrate.rs                                      ✦1 no repo 1m03s │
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
| failed | `✕` (`x`) | error | start | leaves at the next prompt |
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
in board order. An agent that gets none keeps its badge. A folded group's trees
stay shut, only the badges show.

No key selects a tree line. `↑` `↓` step over a tree, `⇥`, the digits, `u`,
`n` `p`, `g` `G`, the page keys and find's moves land on headers and agents
only, so `↵` `a` `r` `f` `i` `x` `o` `m` act on the agent the tree hangs from. The
top of the list is never a tree line: the viewport moves up to the agent, or
down past its tree when the selection would leave the screen.

## The right pane

At 96 columns and over (D1) the list takes the left of the body,
`clamp(w/3 + 8, 40, 64)` wide: 40 at 96, 41 at 100, 48 at 120 and 64 at 180,
which leaves the pane 116. The selected agent fills the right, at 100 columns:

```
┌─ board ──────────────────────────────────────────────────────────────────────────────────────────┐
│  6 agents, 2 needs you, 1 error                                                                  │
│                                                                                                  │
│  Needs you ──────────────────────────  │ ▲◆ api:0 · api · server               needs you · 4m12s │
│▎ 1 ▲◆ 0 server Do you want to … 4m12s  │ /src/api · ⑂feat/rate-limit   ◆ review pending          │
│  2 ▲  2 docs   plan ready: app…   38s  │ asked  add a token-bucket rate limiter to the router    │
│  3 ✕  0 terra… terraform plan:… 6m02s  │ said   I added the token-bucket limiter and wired it i… │
│  ▾ api ─────────────────────── ▲1 ●2   │ needs  Do you want to run npm test?                     │
│  4 ●  1 tests  Runs cargo test… 1m03s◂ │                                                         │
│  5 ●  3 migra… Edits migrate.rs   22s  │ ── live · 13 lines ──────────────────────────────────── │
│  ▾ web ─────────────────────── ▲1 ◌1   │ ⏺ I added the token-bucket limiter and wired it into t› │
│  6 ◌  0 ui     ended                   │                                                         │
│                                        │ ⏺ Bash(npm test -- --runInBand)                         │
│                                        │                                                         │
│                                        │ Bash command                                            │
│                                        │                                                         │
│                                        │ npm test -- --runInBand                                 │
│                                        │ Run the API test suite serially                         │
│                                        │                                                         │
│                                        │ Do you want to proceed?                                 │
│                                        │ ❯ 1. Yes                                                │
│                                        │ 2. Yes, and don't ask again for npm test commands i›    │
│                                        │ 3. No, and tell Claude what to do differently (esc)     │
│                                        │                                                         │
│                                        │                                                         │
│                                        │                                                         │
│                                        │                                                         │
│                                                                                                  │
│  Enter jump  a answer  r review  f panel  i info  space fold  / find  ? keys  esc close          │
└──────────────────────────────────────────────────────────────────────────────────────────────────┘
```

One line parts it from the list. Its first row is the list row's glyph and review mark, `session:window`
and how the pane is named, cut in the middle. The right end holds the state, `needs you` on a `▲`, `ended` on an
ended agent, and the age, which an idle agent does not have. Then five rows:

- where it runs: the path and `⑂branch`, then `◆ review pending` or `↵ review
  sent`. The path is cut in its middle and goes first. No pane id: the info
  screen's first row and the log keep it (#1409).
- `asked`, the newest human prompt; `said`, the agent's last text; `doing`, its
  last step in the row's words. On a `▲` the third row is `needs` and the question, in the needs role.
  On a `✕` it is `error` and the error, and on an ended agent `doing ended`. Nothing to
  show reads `—`.
- a blank row, then the rule `── live · N lines ──`.

The pane shows as many screen rows as the frame leaves the list, less seven for the rows above the
screen. The worker captures that many.

The rest is the pane's screen: its visible screen (`capture-pane -p -e` with
no `-S`, so the blank rows below the cursor keep their places) and its cursor
(`#{cursor_flag} #{cursor_y}`), read by one tmux command, so one fork. ANSI is
kept, nothing wraps, and it is capped at 64 KB. The used part of the screen
runs to the cursor's row or the last row with text, whichever is lower. Rows
past it are never content, and a row of colour only counts as blank. A used
part that fits the pane is drawn whole from the top, as the pane itself looks
(a cleared terminal, a short shell). A taller one:

- with the cursor shown (vim, less, a shell): tmux's third-down rule, clamped
  to the used rows. tmux's `choose-tree` preview (`screen_write_preview` in
  `screen-write.c`) puts the view's top at `cursor_y - rows / 3`, so the cursor
  sits a third of the way down, and clamps it to the screen's height. Here it
  is clamped to `[0, used - rows]`. tmux's horizontal pan is not taken: a long
  line is clipped instead.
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
A line cut at the pane's edge ends in `›` (`>` in ascii), measured per
grapheme as it is drawn. Blanks a TUI pads its lines with are not a cut. A
wide TUI still shows its left part only, marked. A tile's preview (`v`) is
drawn by the same code (#354): a line cut at the tile's edge ends in the same
mark, and a preview taller than the tile keeps its newest rows, the last on the
tile's bottom row.
A done, idle or ended agent's screen is dim, as its tile is. A capture that
failed says `capture failed` in the error role, which is a gone pane. A blank
screen is `live · blank`, and before the first capture of a newly selected
agent it is `reading the screen …`.

On a header, or under a find with no match, the pane reads `The agent you pick shows here.`

Only the selection is captured: one `capture-pane` per fetch, on the fetch
thread, never at 95 columns or under and never on a header. A new selection
asks the worker at once rather than waiting for the next second.

The list column draws what a board of its width would draw: a subagent tree
(#313), an ended row (#301) and a worktree cell (#312) narrow by the list's
width, not the board's. Under 96 columns the board is the list alone, byte for
byte what it was.

Not built here: the panel docked in the right pane at 164 columns and over
(D10); `f` still opens it full-area.

## The tiles (`v`)

120 columns, 5 agents, 2 columns, full density. The width is the board's own
area, not the terminal's.

```
 5 agents, 1 needs you

┌ 1 ▲  henosis:1 · henosis · Openvpn setup ────────────────┐┏▎2 ●◆ henosis:3 · Implement with test review and rig ━━ ◂ ┓
│permission: Bash(sudo openvpn --config               4m12s│┃Runs shellcheck on cockpit.tmux and tests/run.sh       32s┃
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

  Enter jump  a ask  r review  f panel  i info  ? keys  esc close                                              2 of 5
```

Tile 1 is blocked: red border and the question in place of the doing line;
the footer says `a answer` while it is selected. Tile 2 is the selection: the
thick border, `▎` and its number in reverse video, so it still shows under
`NO_COLOR`. It is also tmux's active pane, the `◂` (`@` in the ascii tier) at
its top-right end. The `◆` after its state glyph is a pending review. The right
rail is exactly 5 columns of elapsed duration. A 6-column duration would be
clipped by the rail and lose its leading digit.

Tiles stand in the list's order, so page 1 begins with who needs you, and they
do not reorder while you read them.

The grid is `clamp(width / 48, 1, 3)` columns, then `min(cols, n)`. Height picks
a density: 2 header rows at `h >= 7`, 1 at `h >= 5` (the `said` line drops),
and below that the grid scrolls by whole tile rows. A tile is never half cut and
never resizes as you scroll. The key line's `2 of 5` is the selected tile, and no
scrollbar is drawn.

## Keys

Inside the board, the list (the default layout):

| key | does |
|-----|------|
| `j` `k` `↑` `↓` | next / previous row, headers included |
| `h` `←` | fold the selected group |
| `l` `→` | unfold the selected group. On an open header, enter it |
| `space` | fold / unfold the selected group |
| `-` `=` | fold all / unfold all |
| `s` | open or close the selected agent's subagent tree. On a header, every tree in that session. See [Subagents](#the-board) |
| `⇥` `⇧⇥` | next / previous agent, skipping headers, wrapping |
| `n` `p` | next / previous session header, wrapping |
| `1`-`9` | the Nth agent row on screen. Selects, does not jump. A row in a folded group unfolds it |
| `g` `G` | first / last row |
| `u` | the `▲` agent the first line names as new, else the next one, wrapping. It unfolds its group |
| `[` `]` `PgUp` `PgDn` | scroll a screenful. The selection only moves to stay on screen |
| `↵` | jump to the selected pane, close the board. On a header, fold / unfold |
| `a` `r` `f` `i` `x` `o` `m` | as in the tiles, on an agent. A header does not take them |
| `L` | as in the tiles. A header takes it too, and the board comes back to its first agent |
| `R` | on a header, restart every idle claude of that session, one at a time, after one question (see Extra actions, #2671) |
| `/` | find: open the field and filter as you type (see [Find](#the-board)) |
| `v` | the tiles |
| `?` `^L` `q` | as in the tiles |
| `esc` | the first that applies: dismiss a `✕` note, close the info screen or the ask popup, close the find field (clearing it), clear a kept filter, close the board |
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
| `↵` | keep the filter and close the field |
| `esc` | clear the filter and close the field |
| `F1` | the keys |
| `^L` | refetch and redraw now |
| `^C` | close the board |

In the tiles (`v`):

| key | does |
|-----|------|
| `h` `l` `←` `→` | focus one tile left / right |
| `j` `k` `↑` `↓` | focus one tile up / down |
| `⇥` `⇧⇥` | next / previous tile in reading order |
| `1`-`9` | select tile N on this page. Selects, does not jump |
| `g` `G` | first / last tile |
| `u` | the next needs-input tile, mirroring `prefix u` |
| `[` `]` `PgUp` `PgDn` | scroll a screenful, only when rows are hidden |
| `↵` | jump to the selected pane, close the board |
| `r` | review its diff (`tmux-review`) |
| `f` | the panel for it (`cockpit-panel`) |
| `i` | info for the selected pane. See [The info screen](#the-info-screen) |
| `a` | answer a `▲` agent, ask any other. The footer says which. On a `▲` whose open AskUserQuestion the board read, it opens [the ask popup](#the-ask-popup). On another `▲`, a tool's permission prompt or a subagent's ask, it jumps to the pane, and on the rest it leaves a note |
| `x` | kill the agent's pane, after a confirm (`kill %N`). The window's other panes stay. On an ended agent it closes the pane left behind |
| `o` | on an ended agent whose `@cockpit_session` is a session id: `claude --resume <id>` in a new pane beside it, in the folder its session started in, `@cockpit_resume_dir`, under the account it ran under, `@cockpit_cfg` (`resume %N`). It asks first, as the new one runs outside any sandbox, unless the hooks of the claude that ended saw that it ran in none (#3043). A claude started before the update to hook ABI 12, or a Claude Code before 2.1.214, leaves no word on that, so it asks for those too. A resume that ends with a non-zero status or a signal keeps its pane, with its words and a cockpit line at the bottom, until a key closes it. Not offered anywhere else, nor on a pane still bound to a background job |
| `m` | on a claude with no turn running or waiting for an answer, and no background subagent or task of it running, move it to the next open account of `@cockpit_pool` (`switch %N`). `cockpit-board` hands that to `cockpit-tui accounts switch`, which switches through the account mod, and restarts the pane when the mod is not loaded or cannot switch it (#1817). It passes the account the tile showed and the claude that ran there, `<account>:<pid>/<session>/<claude pid>:<start>`, as `--seen`, read once after the key is pressed, before the question and off the board's keys (#2986). So a yes never reaches a claude that came after the question: a pane that runs another one by then is left alone with `✕ cockpit: not switched: <label> runs another claude than when it was read: nothing changed`, and one after `/clear` or `/resume` with `✕ cockpit: not switched: <label> is in another session than when it was read, as after /clear or /resume, so its account was not switched: nothing changed, try again`. A pane whose claude no hook named, or whose named one is not in front, is left alone with why and what to do ([accounts.md](accounts.md#a-claude-that-m-r-and-a-save-leave)). A pane that is on another account by then, as after a switch tmux answered late, is left alone with `✕ cockpit: not switched: <label> is on <now>, not <seen> as when you pressed it: nothing changed` (#2695). A refusal comes back as a `✕` note with the switch's reason. On a claude whose hooks set no state, a fresh one that has had no prompt yet included, or `error`, a background command may still run, as nothing counts them then (#2671): when the switch's own first pick for the pane (`fleet::restarts`: the next open account, the account mod's mark and the token file the mod would take) is a restart, it asks first, `A background command may still be running. Claude would lose track of it. Restart anyway?`, and `y` passes `--yes=background` to the switch, through `$COCKPIT_ACTION.yes`. It asks the same before a restart that could lose unsent or queued text, when the account mod's draft mark `@cockpit_draft` does not read `0` for the pane's claude (#2673): `Unsent or queued text would be lost. Restart anyway?` for a `1`, `It may have unsent or queued text. Restart anyway?` for none, as on a claude without the account mod, or another claude's, and `Unsent or queued text may be lost, and Claude would lose track of a background command that may still be running. Restart anyway?` with a background command too. There `y` passes a `--yes=<word>` for each thing the question named, and each covers only what it names (#2673). Before a restart that starts a new session without the pane's conversation it asks `The new Claude would start without this conversation: <why>. Restart anyway?`, and before a resume that leaves out something that changes the session, `It resumes without <what>. Restart anyway?`, with the words above after either when they hold too (#2902). A switch through the account mod ends nothing and asks nothing. A claude whose last `Stop` counted tasks that hold its turn (`@cockpit_bg`) is not offered the key, `done` included. Anywhere else the key is not offered. There it leaves the note `switch needs a claude with no turn or background work running`, and nothing exits |
| `R` | on a claude with a session id where `m` is offered, and no job, restart it in the same pane and resume its conversation (`restart %N`, #2671). It always asks first: `restart <label> and resume its conversation? Unsent text in its prompt is lost.`, with `A background command may still be running. Claude would lose track of it.` for a claude whose hooks set no state or `error`, and `It starts without <what>.` for what the resume starts it without that changes its session, as `resume restart` names it, read once after the key is pressed, off the board's keys (#2880). `y` passes `--yes=dropped`, `--yes=text` and `--yes=background` for what the question named, `text` only when the account mod's draft mark does not read `0`, so text typed after the question still leaves the pane through the draft gate. `cockpit-board` hands that to `cockpit-tui resume restart %N --seen <pid>/<session>/<claude pid>:<start>`, the claude that ran there when the key was pressed, so a pane that runs another claude by then is left alone with `✕ cockpit: <label> runs another claude than when it was read: nothing changed`, and one whose claude changed its session, or is one that `m` leaves alone too (#2986). A pane the account mod bills is billed to the same account again once its new claude has loaded the mod ([accounts.md](accounts.md#r-on-a-billed-pane), #2868). Its line is the note: `✓ cockpit: <label> restarted and resumed session <id>` on success, and its reason after `✕ cockpit: ` otherwise. Anywhere else the key is not offered. There it leaves the note `restart needs a claude with a session and no turn or background work running`, and nothing exits |
| `?` | the keys: full-popup, one column, generated from the key table itself, with a legend of the tile glyphs. `↑↓` `j` `k` `PgUp` `PgDn` scroll it. Any other key closes it |
| `v` | the list |
| `^L` | refetch and redraw now |
| `L` | the layout saves (`layouts %N`): `cockpit-board` runs `tm -r` in the board's popup. A save restored ends the board on that save's session, and esc, or a refusal, comes back to the board on the same pane. On an empty board it does nothing, as the other keys. A Shift letter, as `G` is: the owner's choice, to pair with the menu's `l` (see [KEYS.md](../KEYS.md)). Under Caps Lock `l` arrives as `L` and opens the picker, and esc comes back |
| `q` `esc` `^C` | close the board. With `?` open, any key only closes the help. With a `✕` note up, `esc` only dismisses it. With the info screen or the ask popup open, `q` and `esc` close only that, and `^C` still closes the board |

`h`/`l` fold in the list and move a column in the tiles: tree-view convention
in one, grid convention in the other. The help and the footer are generated
from the same table the dispatch reads, so a renamed key cannot go stale in one
and not the other.

**One key bar.** The footer row is the only place the board lists keys. No
frame carries a hint. It lists only keys that work on what is selected, in
priority order, and drops one whole hint at a time from the right as the width
shrinks. `?` and `esc` always stay. On an agent: `Enter jump`, `a answer` or `a ask`,
`r review`, `f panel`, `i info`, then `space fold` and `/ find` in the list,
then `x kill`, `o resume` on an ended agent that has a session id, and
`m switch` on a claude the switch would not refuse. The cut drops those first. On a list
header: `space fold` or `space unfold`, `l open`, `- fold all`, `= open all`,
`n p sessions`, `/ find`, `R restart`. With a kept filter, `esc clear filter` stands in place of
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
Each entry is in the footer on an agent it is offered on, and on a header where its `head` is set (`R`'s alone), in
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
as `resume restart --seen`. It always asks (`board::ask_before_resume`): `restart <label> and
resume its conversation? Unsent text in its prompt is lost.`, then for a claude `Pane::busy`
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

`R` on a session's header (`board::header_restart_ask`, #2671) reads each claude of that
session in list order by the row's own check, on the same thread as a row's `R` (#2880), and
asks one question: `Restart 6 idle claudes in
api? Each resumes its session.` (`Restart 1 idle claude in api? It resumes its session.` for
one). A claude whose draft mark cannot tell goes in, with a yes to unsent text, and the question
names it: `Can't tell if api:4 has unsent text: it would be lost.`, with two labels at most,
then `and N more`. Every other claude the row's R would ask more about is skipped and counted,
in this order: `Skipped: 2 busy, 1 with typed text.`, the kinds `busy`, `without a session
cockpit knows` (an idle claude with no session id, or bound to a job), `with typed text` (a
draft mark of `1`), `that may run a background command`, `would lose part of its session`,
`with a bill a restart can't make again`, `with flags cockpit can't pass on`, `in a sandbox` (#3037) and `unreadable`. The first unreadable one is
named with its reason, as the row's `R` names it, `1 unreadable (api:3: <why>)`, and the log
has a line for each pane skipped for a reason. Panes that run no claude are not counted. Under a
filter `R` takes only the rows the filter keeps, as what is shown is what is acted on. A folded
group without a filter is all of its claudes, as a fold hides none from the header's count. The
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
the question (`kill pane api:2 · server?`, the pane by its label) and two
rows, `No, go back` and `Kill api:2 · server`. The no is lit, so an Enter that comes by itself
changes nothing. `↑` and `↓` move and `Enter` takes the lit row. An Enter that comes less than
750 ms after the screen changed, or after the Enter before it, does nothing, so one that is still held
answers no question and jumps to no pane, also when the board opens again after an action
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

**What a kill ends.** A pane can hold more agents than the one in front: `^Z` stops one behind
the shell, where a second can start. `x` reads the pane's process tree and names each such agent
(#2978): `kill pane a:1 · api, and codex, stopped behind it?`, `and codex, in the background?`,
`and claude, stopped in its shell?` with no agent in front, and `and 2 more agents behind it:
codex, claude?`. An agent that another agent runs is not named. When the tree cannot be read, or
which agent is in front, the question ends with `it may hold other agents, cockpit cannot tell`,
and `y` still kills. A dead pane that tmux keeps open holds no agent. After `y` the board reads the tree once more. It says `checking what runs in
the pane ...` at once, so a slow read shows that the `y` was taken. There is no row then, and
`esc` still takes the kill back. If the answer is another one it
kills nothing and asks again, with `This changed meanwhile:` in front and the no lit.

A question too long for the body is never shown cut: the board says
`Make the window taller to read the whole question. It takes no yes until then.`, and `y` does
nothing until it fits (`board::confirm_fits`, #2671). The footer lists those keys only (D19):
`Enter back  y kill  ↑↓ move  ? keys  esc back`. While it is open a refresh
keeps the rows as they were, so none moves, folds or goes. If the target's pane goes, the confirm closes
itself with the note `✕ nothing done: api:2 is gone, kill not sent`. Step 6's
`deliver` is meant to open the same confirm.

**Clicks and taps.** A click on a row of the list or on a tile selects it, and one on the selected row does
what `Enter` does there: it goes to the agent, or folds the session. A click on a line of a
subagent tree is one on its agent. A click on a hint of the key line presses its key. The wheel scrolls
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
plain `prefix w` opens on the same pane while it exists. A `--select %N` wins over
the file. Without either, or when
the pane is gone, the board opens on the first `▲`, else the client's pane,
else the first tile. The file is written on every exit, created new beside it
with `O_NOFOLLOW`, mode 0600, and renamed over it; `COCKPIT_READONLY` skips the
write. It is read back strictly: no symlink, a regular file of at most 64 KiB,
the head `cockpit-board-state 1`, then known `key value` lines: `sel %N` at
most once, then one `fold <session>` line per folded session, each name once,
with no control character, then at most one `filter <text>` line, the kept
find filter: at most 200 bytes, more than spaces, no control character. The
head is required, and each of the `sel`, `fold` and `filter` lines is
optional. A later layout change bumps the head. Anything else is a fresh board
and a 5 s note
`board.state ignored (<why>); starting fresh`. A header selection is saved as
its group's first agent, and a fold whose tmux session is gone is dropped on the
next write. A session that is still there keeps its fold even while it has no
agent pane. The layout is not kept: every board opens on the list.

```
cockpit-board-state 1
sel %7
fold infra
fold web
filter test
```

The design's first frame drawn from `board.state` before the first fetch is
not built: it would need the fleet's rows in the file, and the file keeps the
selection, the folds and the filter only. The reopened board shows the loading card for its first fetch.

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
1-9       agent by its number on screen
g G       first / last
u         next blocked
[ ]       scroll a screenful
n p       next / previous session

groups
space     fold / unfold the group
h ←       fold the group
l →       unfold, or enter an open group
-         fold all
=         unfold all

act on the selected agent
↵         jump to this pane; on a header, fold / unfold
a         answer / ask this agent
r         review its diff
f         panel for this pane
i         info for this pane

view
?         this help
v         tiles / list
^L        refresh and sort
q esc     close the board

on a row
▲         needs you
✕         error
●         running
✓         done
○         idle
◆         review pending
↵         review sent
▾         an open group
▸         a folded group
▎         the selection
◂         tmux's active pane
esc back
```

The tiles' help lists `h l ← →` as columns, `1-9` as tiles by number, `[ ]` as
pages, and no group keys.

## The triage overlay

Phase 2, not shipped. It answers a blocked agent in place rather than attaching
to its pane, and reserves the action line `deliver %N`. Its design is on
[#61](https://github.com/TzachiSh/tmux-cockpit/issues/61), in the research
lane's `ux.md` §2.

## The ask popup

`a` on a `▲` agent whose transcript holds an open AskUserQuestion of its main thread draws
that ask over the board (#1506). The board's transcript fold reads the ask each tick, so the
popup reads no transcript and starts no process. It is read-only: its first row says
`Ask read-only, answer in the pane`, and the answer is given in the pane.

The line under it lists each question's header, then `check`. The one on screen is marked by `▎`
(`>` in ascii) and reverse video, so it shows under `NO_COLOR`. Below it are the question,
"question k of N" when there are several, and its options as the panel draws them, each
option's description wrapped in full under its label. The option under the cursor also shows
the preview its agent gave it, if any, under its description after a `│` gutter (`|` in
ascii): at most half the popup's rows, from 2 to 12, each line cut to the width by `…`, then
`… N more lines` for the rest. A tab in it shows as one space. Each option has a mark: `[ ]`
on a multi-select question, `( )` on another, and `[x]` or `(x)` once picked. Nothing is
picked when it opens. The picks stay in the popup only and fill the check step, which lists
every question by its digit with its picks, or `— not answered`.

An option's tags ([ask.md, "Tags"](ask.md#tags)) are not shown as text. Under its description
a dim line reads `risk: <level> · can't be undone` (or `can be undone`), each part only when its
tag is there, and the next reads `agent suggests: <reason>` for a `rec` tag. `★ recommended`
follows the label of a `rec` option (`*` in ascii), but not of one tagged `risk: high` or
`undo: no`, nor of one whose text keeps a `[risk:` or `[undo:` that is not well formed. A
starred option with no `risk` tag reads `risk not given`. `risk: high` takes the warning colour.
A question whose options carry any of these, or whose text has an action tag (the same section
of ask.md), has one line under its text, `tags are the agent's own, not checked`. The action
tag gives one dim line under that, `agent says this is: merge PR <n>`, `clean up lane <branch>`
or `continue the queue`. When the options' quantities compare, each option
has a bar line under those, as `size ███▊ 3mb` ([ask.md, "Tags"](ask.md#tags)), and the qty
leaves the text. A tag that is not well formed, an action tag included, and a qty that does not
compare, stay in the text.

| key | does |
|-----|------|
| `↑` `↓` `j` `k` | move between the options. An option taller than the popup scrolls a line at a time before the cursor leaves it, and `↑` on the first option scrolls up to the question. On the check step they scroll it |
| `space` | pick the option: a multi-select question toggles it, another replaces its pick |
| `←` `→` `⇥` `⇧⇥` | the previous / next question. `→` past the last is the check step |
| `c` | the check step |
| `1`-`9` | on the check step, back to that question |
| `↵` | jump to the pane and close the board, as `↵` on its row does |
| `esc` `q` | close the popup |
| `?` | the keys |

When a new read finds the pane's ask gone (answered or dismissed in the pane, or the pane
closed), the popup closes with the note `the question is no longer open`; when it finds
another ask in its place, with `a newer ask replaced it`. A board too
small for the popup shows `Make the window larger or rotate`, and any key closes it.

## The info screen

`cockpit-tui info %N` is what `prefix i` opens, in a popup that runs it through
`scripts/cockpit-info` (#2107). `@cockpit_info_key` still names the key, and `off`
unbinds it. In the board, `i` draws the same screen
as an overlay over the selected pane and `esc` returns to the board. The board
no longer exits with `info %N` for the wrapper, and `cockpit-board` has no
`info` arm: an `info` line from an old binary is an unknown verb. The module is `info` (the
screen) and `data::info` (the facts). Both are in the module table, in
[docs/contributing/tui-code.md, "Modules"](contributing/tui-code.md#modules).

It shows, in this order: `pane`, `cwd`,
`dir` (`@cockpit_dir`, and `missing` when the directory is gone), a second
`dir` row `<dir>  (<source>)`, the work dir (#452) and its source as
`workdir --source` names them (#1355), `root`,
`state` with `@panestate_msg`, `job` with `@cockpit_job` for a viewer pane
bound to a background job (#460), the `doing` / `said` / `asked` rows with their
ages and the `/btw` pointer for an agent pane, `review` with the queued review's buffer,
`base`, `session`, `title`, `tui` and the review dir with its pinned and
delivered counts. The git root and the review base are Rust, on the `gitsafe`
flags: the base is `review_base` from `review-diff.sh` (since-review, branch,
uncommitted), so the screen names what `prefix r` diffs against. The shell's
`review_base` splits its ref rows on the US byte and the Rust one on a tab
(`%09`), so on each side an empty upstream field keeps its place and
`origin/HEAD` serves as the base when the branch has no upstream, ahead of a
local `main` or `master`. The root reads as `tmux-review`'s does: a
folder in no repo, where git exits 128 and no `.git` sits on the walk up to
`GIT_CEILING_DIRECTORIES`, shows the folder itself. Any other failure, a repo git
refuses or cannot read, a folder that is gone, a crash or a git that never started, reads
`git could not read the repo at <dir>` (#2572). A folder in no repo and a repo with no
commit yet have no `base` row (#2660). When git fails to read HEAD (any answer but a sha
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
`state`, `session`, `title` and the work dir follow the board's row (#2976). `dir (@cockpit_dir)` still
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
other pane by its window name (#2116), or by its program beside the pane that tmux names the window after (#3064), as the board's kill confirm and the panel's header
read it. Always `·`, as the shell's own notes spell it. Exit 0 with the line, else nothing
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

**Row cells.** The list draws, between the message and the age: the diff stat
and the branch. The stat is `+a -d`, the lines added and deleted in tracked files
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
full. The branch
cell is `⑂branch` (`⑂@<short sha>` on a detached HEAD), plus
` · wt <name>` for a pane in a linked worktree (#312), unless the row names that folder already. The
repo is the project the row names already. The review mark stays in the row's leading column. A cell that does
not fit is dropped with every cell to its right. The cells take at most a third
of the width the name and message share, and leave the pane's own name whole and the
message 8 cells, so a 40-column row may show none.

As the row narrows a worktree's name in the branch cell is cut first (to at least one character),
then dropped, and the branch goes last, whole: it is not cut to fit, past a cap of 16 cells. With the detail panel open the list is narrow, so most rows show
`⑂branch` alone. `--rows` and `--json` carry the same string as `loc`:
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
the row has no branch cell, `loc` is empty, `diff` is `unresolved`, and no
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
branch cell, once its rev-parse answered, and an empty `loc` and no branch cell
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
