# Using the board

This page is how to use the board, `prefix + w`: open it, read a row, open an agent,
the tiles, the info screen and the board as the review queue.

`prefix + w` opens every agent pane in one list: who waits for you first, then who works, then one line that counts who
is done. Each agent has one row. Over the list stands more of the agent you are on: what it does or asks, in its own
words, and its folder. `i` shows all details of it, and `w` its screen. `v` swaps to the tiles, one live `capture-pane` per agent.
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
(`✕`) stays until a key. `i` never leaves it.
`@cockpit_board_return off` makes every action that comes back one-way (review, kill,
resume, switch, restart and a cancelled `L`, the layout saves), except that a `✕` note brings the
board back once to show it (#2583). The last selection, whether the done agents show, whether the agent's screen does, and a kept filter are kept in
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

The list, shown here 97 columns wide, with the first agent selected:

```
╭─ Board  1 waits for you · 4 working ──────────────────────────────────────────────────────────╮
│                                                                                               │
│  ! Server · waits for you                                                    feat/rate-limit  │
│    ╭ Asks ───────────────────────────────────────────────────────────────────────────── 4m ╮  │
│    │ Which limit should an anonymous caller get? The docs name two, and the tests use the  │  │
│    │ lower one.                                                                            │  │
│    │ 60 a minute · 100 a minute                                                            │  │
│    ╰───────────────────────────────────────────────────────────────────────────────────────╯  │
│    Session  2  limits                                                                         │
│    Folder   ~/api                                                                             │
│───────────────────────────────────────────────────────────────────────────────────────────────│
│▎ ! Server              limits  Adds a rate limit to the API                        Asks   4m  │
│                                                                                               │
│  ● Docs                api     Writes the page about limits                          ✎◫  22s  │
│  ● Tests ←             api     Runs the API suite on the new limiter                 >_   1m  │
│  ● Builder             infra   Moves the DNS records                      quiet 14m  >_  41m  │
│  ● Builder             shop    Card form: labels for screen readers                  ⌕◫   9s  │
│                                                                                               │
│  ◑ Site                web     Builds the new start page                              >   4h  │
│                                                                                               │
│  ✓ 3 done, 1 to review                                                                  Show  │
│                                                                                               │
│  Enter open  i all details  r changes  w live  ? signs and keys  esc close                    │
╰───────────────────────────────────────────────────────────────────────────────────────────────╯
```

The board is drawn in the frame that all of cockpit's screens share: one border, the rows, and the key line. The border
says `Board` and then how many are waiting for you, how many failed and how many run, all of the board's agents counted.
In a window of its own no popup border stands around it, so its first row says the same. Where the counts do not fit,
those that run drop first, then those that failed, then those that wait, never a cut word. The border says so too where
the window is too small for the board.

One line stands above the list, only when there is something to say: `not updated for 12s` while reads fail, why the agent view cannot
poll, the agents that words from before a restart of tmux wait for (see the message box), and a filter that is kept, as `Find: test`. In a window of 30 rows or more it stands in the empty row there, so
nothing moves. In a lower one the list gives it a row. What does not fit drops whole, the filter first and `not updated` last.

While `@cockpit_poll_err` is set, the line says in red that the agent states and jobs may be old, and the board
writes why to its log
([what it holds and what clears it](reference/states.md#agent-view-and-background-jobs),
#1738):

```
 ✕ cockpit: agents may show an old state. Press prefix R. Why: ~/.local/state/tmux-cockpit/tui.log
```

It is cut to fit beside `not updated for 12s`. A failed read keeps the message of the last good one, and
only `not updated` then says that it may be old.

**Accounts.** With two accounts or more, each row names the account that pays for the agent, before its description, and the part over the list
names it before the branch: `main`, or `account 2` for the folder `~/.claude-2`. In a list of less than 72 columns, as on a phone, only
the part over the list names it. Where nobody can tell, it says `account ?`, never another name, and `i` says why. It also shows the
account's email. [accounts.md](accounts.md) says what cockpit goes by.

**The branch's pull request.** Behind the branch stands its open pull request, as `pay #12`, or `pay !12` for a merge request of
GitLab. Claude Code names it in its status line, so this needs [cockpit's status line](install.md), and cockpit tells no agent. Claude Code finds it only with a GitHub token, as `gh auth login` saves one
([its page](https://code.claude.com/docs/en/interactive-mode#pr-review-status)), and only for the folder its session is in. So an agent
that was started in the main checkout and works in a worktree through `cd` in its commands has that worktree's branch here, and the number
only from GitHub, as the next part says.

Each pane keeps what its own line said last until its Claude ends, and the newest one in a folder and on its branch counts for all agents
there. That a branch has none counts only from a pane that named one before, as a Claude that just started has not looked yet. So
when only an idle agent named it, a merged one stays until GitHub says so or that agent's status line is drawn again. A number that a pane holds for one
branch is not taken for another, as a line right after a switch can still have the old one. So after `git branch -m`, or when a branch moves
to another folder, that pane shows no number there until a line has none or its Claude ends.

In a narrow window the branch is cut to 6 columns, and then the number goes, and `i` has both. In a window of 120 columns or more the
number stands in the list too, before the description, for an agent that shares neither its folder nor its branch.

**An agent's own numbers.** Up to 4 pull requests or issues that the agent named with its description stand after its folder, as
`~/api  #12 #7`, or `acme/web#7` for one of another project ([states.md](reference/states.md#a-pane-an-agent-named)). Cockpit checks
their form when they are named. In a project that is not on github.com they have no `#`. The one that the first
line shows as its branch's pull request is left out here. In a narrow window the path is cut to 12 columns, and then the last
numbers go. `i` has all of them, and the list has none.

**What GitHub says.** An open board asks GitHub for the state of the numbers it shows, with your `gh` login. Each then has `open`,
`merged` or `closed` behind it, and an open pull request the issues it closes, as `pay #12 open, closes #7`. A draft counts as open. In a
narrow window the issues go first and then `open`. A merged or closed number has its word or doesn't stand there, and it is not in the list.
A bare number in a fork has no state, as it can be one of the main project.

A branch that no status line has a number for gets its pull request from GitHub too, when the branch was pushed to the remote
`origin` on github.com. Only a pull request counts whose head is that branch of that project, not of a fork. An open one wins. When
two fit, or the name has over 20 of them, there is no number. git keeps `origin/<branch>` after the branch is deleted on GitHub, so
the name alone proves nothing, and the commits have to fit:

| The branch here | An open one shows | A merged or closed one shows |
|---|---|---|
| its upstream is `origin/<branch>`, as after `git push -u` | always | until the branch has a new commit. If GitHub's branch is ahead, only after a `git fetch` |
| pushed without `-u`, with no upstream or `origin`'s default branch | while GitHub has the commit of `origin/<branch>` here, so after another person's push from the next `git fetch` on | never |
| another upstream, as after `git switch -c pay origin/develop` | never, until `git push -u` | never, until `git push -u` |
| pushed without `-u` and then rebased, or a clone with no `origin/HEAD` | never, until `git push -u` | never, until `git push -u` |

A merged or closed one that the status line named shows while the branch is at the commit it ended at.

All boards of a computer share one answer and one call in 2 minutes, also after a board was closed. A board asks for the agents of
its own tmux server only, so with boards open on two servers the numbers of one can wait for a later turn and have no state until
then. The answer is in `tmux-cockpit/github/` of your cache folder (`$XDG_CACHE_HOME`, else `~/.cache`). Only the board reads it, and
no agent is told. The board never waits for GitHub. What goes out are the projects' names, the numbers, and the names of branches
that were pushed. When a call fails, what was known last stands with its age, as `#12 open, as of 14m ago`, and `i` says why.
`@cockpit_board_github off` stops the calls and takes away all of this.

**The part over the list.** Its first line has the agent's sign, its name and its branch. Under it a frame says what the
agent does. The word in the frame's top border is its last action: `Read`, `Edit`, `Write`, `Run`, `Search`, `Web` for a search there,
`Page` for a web page, `Skill`, `MCP`, `Message`, `Agent` or `Thinks`. It is `Allow?` for a permission or a plan, `Asks` for any other question and for a permission whose tool the hooks could not name, and `Failed` after
an error. At the right stands for how long: `now, 4s` for an action that still runs.

The frame has up to four lines, in the agent's own words: the description that Claude wrote for a command, or the
question with its choices. The question comes first: choices that don't fit under it are counted in the frame's
bottom border, as `2 choices, i`, and `i` shows them all. `1 more waits, i` stands there when the agent waits for more than this. While subagents work, the frame says how many and on what. A
password, key or token shows as `[hidden]`.

An action that has no words of its own, such as `Thinks`, shows in grey the last thing the agent said in this turn. With
nothing said yet it is `It has said nothing yet.`, and for an agent other than Claude Code `Cockpit can't see what it
does.` A prompt you type while the agent works leaves the words there until it says something new. What the agent said
in an earlier turn stays on the page of `i`. The frame is empty when the board can't tell, as when the turn wrote over 2
MB since the agent's last words before the board opened. While the agent thinks, the frame always has two rows of text,
so it stays where it is when the words change. The board doesn't show the thinking itself.

**The commands an agent runs.** Under the description stands the command itself, in grey after a `$`, on one row that is cut at its
end. What only leads up to it is left out, such as `cd` and `export`. With several commands at once the frame has the
one that runs longest, and its bottom border says `1 more, i`. A command that runs in the background of a turn has a row
of its own under the folder, `Runs`, which says `in the background`, or `>` where there is no room, with its own time. Of several it is the newest, with `2 more, i`. When the turn has ended, what still runs stands in
the frame the same way, the newest first, whose border says what the agent waits for: `Runs in the background` for a command, `Waits for a subagent`, `a teammate`, `a monitor` or `a workflow`. When the oldest of the others has run for 3 hours or more, its age stands there too, as `1 more, oldest 20h, i`, in
plain text. In the `Runs` row it gives way where there is no room. `i` lists them all in full, the newest first, each with its
own time. Cockpit keeps the 16 newest, or fewer with long descriptions, and `i` ends with how many more there are. Once some
are left out, cockpit may not know when a job began. Such a job stands after the others with no time, and no `oldest` is shown. It can be an older
command that comes back when others end, until the board finds its start in the transcript, or a new monitor or workflow, as no hook tells when one begins. Work of any kind that ended leaves the board at the next read, about a
second later. Claude Code leaves out the end of about 1 in 100 commands of subagents, and such a row stays until the turn ends.

The time counts from the agent's call, so a command that waited for your yes has that wait in it. The command is read
from the transcript and kept in memory only. One that began hours ago is looked for in the background, and until it is
found its description stands there. A monitor keeps its description. A subagent's command stands in another transcript,
so it reads `a command` until the turn ends, and then its description.

The folder is its path, as `~/shop`. In a worktree, a second folder of the project, it is the project's name, `wk/` and that
folder's name, as in `shop  wk/work-4`, and a long project is cut before the rest. `i` has the same, and the path of a worktree
under it.

Under the frame stand the agent's tmux session, with the number that `prefix 0` and that digit go to, the folder, the changes since the commit that `r` compares with, and the newest commit where the rows of the list have none. Agents that
work in one folder or on one branch have no changes and no commit there, as nothing tells whose they are. The board draws
its rows first and asks git after that, so these two come in a moment later.

While messages of other agents wait for an agent that isn't working (#3406), the first row under the frame is `Unread`, with
how many and what brings them: `2, tell it to read them`, `2, run /reload-plugins there` when its cockpit mod is older or
missing, or `2, resume that conversation` when its Claude has ended.

The part has one line of text in the frame and four rows under it, whichever agent you are on, so the list never moves.
A longer text takes the rows under the frame, from the last one up, and they come back when the text is short again. `i`
always shows them. An agent with no changes or no commit shows its task there, and then the last thing it said. A row with
nothing true to show stands empty over the name. In a low window the rows under the frame go first, from the last one up.
Only after that does the list scroll. The popup is as high as what it lists.

**Where you are.** The agent whose pane you opened the board from has a blue `←` after its name. It is never cut: a long
name gives way first. Its row always shows. When that agent is done or idle, the row stands right over the done line, which
does not count it. A board opened from a pane with no agent has no `←`.

**A row** has the agent's sign, its name, its tmux session and its account, each where there are two or more, its description, the sign of what it does now and its time. A done agent whose changes wait for your
review has `◆` in the place of `✓`. The time counts from the start of the turn, or for an agent that waits from its
question. An agent that did nothing new for 12 minutes says so in yellow before that sign, as `quiet 14m`. One whose turn ended while something of it still runs has the time since the turn ended, so a watcher that never ends doesn't make it look stuck. What runs stands in the part over the list, with its own time. Each turn starts the count again, one that the background work woke too, and so does work that begins after it, such as a teammate that you wake yourself. From 3 hours on that time is yellow. A `+` after the time of something that runs, as in `2m+`, says that cockpit does not know the start and counts from when it first saw the work. The description is the one that the agent
gave of its work with its name, and it stands there in every state. With none it is the session's title, and with no title the
folder. An agent that waits for you or failed has `Asks`, `Allow?` or `Failed` in red beside its time. `Allow?` is for a permission or a plan, `Asks` for the rest, also for a permission whose tool the hooks could not name. The question itself
stands in the part over the list while you are on that agent, and `i` shows all of it. In a window of 154 columns or more a row also has the agent's newest commit, and the
part over the list has none. `spent`, in red, stands beside the time for an account that ran out, also in place of `Failed`. Such a word takes its room from the end of its own row's
description, or of the commit's subject where the row has one, so no column moves.

**The signs of the actions.** In place of a word each row has a dim sign of one or two cells right before its time. The part over the
list says in words what it is, and `?` lists them all.

| sign | ascii | the agent |
|------|-------|-----------|
| `◫` | `=` | reads a file |
| `✎◫` | `e=` | changes a file, or writes a new one |
| `⌕◫` | `/=` | searches in files |
| `⌕⊛` | `/#` | searches the web |
| `⊛` | `#` | opens a web page |
| `>_` | `>_` | runs a command now |
| `>` | `>` | its turn ended and a command still runs in the background |
| `★` | `s` | uses a skill |
| `⇄` | `%` | uses a tool of an MCP server |
| `✉→` | `m>` | writes to another agent |
| `♙` | `&` | has a subagent or a teammate at work, or waits for one |
| `✻` | `t` | thinks, between two actions |

Another tool has no sign, and neither has an agent that waits for you, failed, or waits for a monitor or a workflow. Of several things
that still run the sign is that of the newest. A yellow `✉2` before them says that 2 messages of other agents wait for the
agent, and `Unread` in the part over the list says what brings them.

What the frame says comes from the agent's own steps (`data::words`, #3281). A step that did not end well begins with
`failed:`, or with `refused:` when you or a permission rule said no, and a command that Claude left running with
`in the background:`. With another program than a shell, such as codex or `vim`, in
front of a claude stopped with ^Z, or an agent after one that ended there, the row says `no known state`: that
claude lends it no state, text, title, session, subagents or account (#2976). Only the question of a
claude that still waits there stays: the row has its red word, and the part over the list and `i` say
`claude, stopped behind it: <question>`. The selection is
`▎` and the agent's name, both blue and bold as in every list (`chrome::name`), and under `NO_COLOR` bold alone. Text
with no room is cut at its end, with `…`.

**What blinks.** A sign blinks between the bright and the dim shade of its color, and never goes away. A red `!` changes
each second until you answer. A green circle works and a yellow one still runs something after its turn, both full at
first. The yellow one is steady for 3 hours after that end. From then on it is half, `◑`, and dims for a second every 6 seconds. From 5
hours on it is empty, `○`, and blinks like the `!`, as the work may be stuck. That stops when the agent takes a turn, when the work ends, or when you open
the agent's pane in any terminal. If you opened it at 4 hours, it blinks again at 5. In the tabs and the pane borders the
half circle is steady and the empty one blinks, where the terminal shows blinking text. Where cockpit does not know when the
turn ended, the hours count from the start of the newest work, there too. Nothing else blinks. With 16 colors or `NO_COLOR` the dim
shade is the terminal's own.

**How a pane is named.** A row has the agent's name, and its tmux session in a dim column of its own. With all agents in one session there is no such
column. The column is as wide as the longest session, up to 11 cells, and up to 24 where the list is 106 cells wide, as in a window of 120 columns.
Beside an agent's live screen the list is narrower. The column gets its width when the board opens or sorts, so no column moves in between. A longer
name is cut at its end. Only sessions that would look the same then keep their ends too, as `shop-fr…web` and `shop-fr…app`, or the start of each word
that differs, as `cus…bac-api`. Where no such cut tells them apart, a number stands at the end, as in `cus…1`, and a session keeps its number while
the board is open. In a window of less than 57 columns the rows of two sessions or more have no description, `quiet 14m` is `quiet` there, and a word
such as `Asks` stands in the place of the action's sign. Two agents of one name in one session have their project behind the name, as in `Builder ·
web`, or its first words where they are enough to tell the two apart. Where the room is short, the name is cut for it, and then the project in the way
the sessions are, so two of different projects never look the same. Two of one name and one project have nothing behind the name. A message names an agent by its name alone, with the session behind it where two in different
sessions have the same one. A pane with no name shows its description there, else its title, else its folder.

**Order.** The list has four parts with an empty row between them: the ones that need you, the ones that work, the ones that finished but left something running, and the ones under the done line.
On top of those that need you stand the agents that wait for you, then the ones that failed, then the ones whose empty circle blinks like the `!`. Such an agent goes back to the others with something
running at the next sort after you opened its pane. Last stand the finished agents whose answer you have not seen (below). Each part is sorted by session name, then by window. The done line counts what stands under it: how many are done and how many of those wait for a
review, and how many are idle or ended, when there are any.

**An answer you have not seen.** An agent that finishes goes under the done line at once. If it then takes no turn for 5 hours, and you have
not looked at it since, it comes up once, with a green `✓` that doesn't blink and `done, not seen` over the frame. One with changes for you to review comes up too and keeps its
`◆`. It goes back under the done line at the next sort after you opened its pane in any terminal, or had its screen on the board (`w`) for 2 seconds while you were at the keys,
or pressed `s` on its row. `S` marks all of them. Then it doesn't come up again until it has worked again. An agent whose pane you looked at as it finished never
comes up, and neither does one that worked for another agent. [states.md](reference/states.md#what-still-runs) says how cockpit tells. Agents that were done
before tmux started again count as seen.

The agents under the done line are hidden at first. `d`, or a click anywhere on the line, shows them below it, one
row each, and hides them again. `Show` and `Hide` are always whole: in a narrow list the counts of idle and ended agents are cut first. What you chose is kept for the next board. A hidden agent that starts to wait for you or to work comes in above the line. Find
shows a match under the line whether they are hidden or not, and `esc` on it shows the done agents.

The order is set when the board opens (`board::arrange`). While it is open no row changes its place:
a row changes its mark, its text and its color. A new agent comes in as the last row
above the done line, and so does one under that line that starts to wait for you or to work again. The counts
in the border are always true, and the done line counts only what stands under it. The next time the
board opens, everything is sorted again. On a board that stays open `^L` does it: the next read is sorted, and the selection stays on its agent, or goes to the first row when that agent is now under a
closed done line.

**Selection.** The selection is a pane id, never an index. A refresh finds it by id and keeps it on the
screen row it had, so the viewport moves and the cursor does not. When its pane is gone the row now at its
place is selected.

**Digits.** `1`-`9` go to the agent on that row, counted from the first one in sight. The rows don't show them.

**What is out of sight.** Where the list goes on below the window, its last row says what is there, such as
`↓ 2 more · ✓ 4 done, 1 to review`, and after a scroll its first row says what is above. The done line counts those with waiting messages too, as `1 with messages`. Who waits comes first, then who
failed, whose empty circle blinks and whose answer you have not seen: `↑ 2 wait for you · 1 failed · 1 quiet for 5h · 2 not seen · 3 more`. Where that is too long the
done ones go first, then the count of the others, and then the words get short: `↑ 2 wait · 1 failed · 1 quiet 5h · 2 ✓`. The green count goes last. A list of two or three rows has one such line, and
`↑ ↓ 3 more` there counts both ways. Agents under the done line count as done where that line is out of sight too. A click
on such a row scrolls a screenful that way, and the last agent you saw stays in sight. On the line for both ways, a click on
`↑` or beside it scrolls up, and one on the rest scrolls down.

That click and `d` leave the selection where it is, so it can be out of sight. `Enter` and the other keys for an agent still
mean it, and a key that moves goes on from it and shows it again. `d` shows the first of the done agents, with as many more
as fit under the done line, and the selected agent too where there is room for both.

**Find.** `/` opens a field at the top of the list, and the list
narrows as you type. Find reads each agent's session, window index, window
name, title, the pane's name, its project, folder and worktree, state word (`waiting for you`, `failed`, `works`, `still running`, `done`, `idle`, `no known state`) and its
message or doing line. Space-separated terms must all match, each anywhere in
those fields, ignoring case, and in the state word from the start of one of its words. It is a substring narrowing, with no fuzzy
ranking. Find also reads each agent's subagents' types and descriptions, so
`explore` finds the agents running an Explore subagent. A part
with no match hides. The count at the end of the key line says how many match:

```
┌─ Board  1 waits for you · 4 working ─────────────────────────────────────────────────────────────┐
│                                                                                                  │
│  Find: test▏                                                                                     │
│                                                                                                  │
│  ! Server                    Adds a rate limit to the API                             Asks   4m  │
│                                                                                                  │
│▎ ● Tests                     Runs the API suite on the new limiter                      >_   1m  │
│                                                                                                  │
│  ✓ 1 done                                                                                        │
│  ✓ Evals                     Writes the test report                                          2h  │
│                                                                                                  │
│  Enter keep  ↑↓ move  F1 keys  esc clear                                                 3 of 8  │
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

**Subagents (#313).** While subagents of an agent work and it does nothing else, its row has `♙` and the frame says how many work and on what.
[All details](#all-details-i) lists each of them. An agent whose own turn ended while something of it still runs has a row of its own part and
never counts as done.

Running is the subagents whose `subagents/` files say they run. With no files
to read, it is the hook's `@cockpit_subs`, the background subagents in flight
at the agent's last Stop. An ended agent (#301) runs no subagent, whatever its files say.

The board draws its rows before it reads any subagent file (#2876). A thread
of its own reads them after the first rows are drawn, one session at a time:
the selected agent's first, then those waiting for you, then the rest, again
after every fetch. A read that takes over 20 s is left to finish on its own: the other sessions go on, and the read is
used when it lands.

**Spent (#2673).** A pane that auto mode left on its closed account, as unsent or queued text may be
lost, its turn ended in an error (#2838) or its claude runs in a sandbox (#3037), reads `spent` beside
its time, in red, and its tile reads `spent · m switches` after the account's name, while
`m` is offered on it. A narrow tile drops the model and the context first, then the allowance, then
the account's name, and shows the context alone only where not even the notice fits ([accounts.md](accounts.md#auto-mode)).

## All details (`i`)

`i` opens all that the board knows of the agent you are on, in place of the list. `esc` goes back. The arrows, the page keys
and the wheel scroll it, and the key line says so where it is longer than its room. It stays on its agent: when that one leaves the list, the
page closes and a line says so. `⇥`, `u` and the digits go to another agent as on the list, `/` closes the page for the find field, and `d` does nothing there. Top to bottom it has the agent's task, what it does or asks in full, the commands it runs, one row for each of its
subagents with what it does and for how long, its branch, its folder, its changes with the files that changed most, its
newest commits, and the last text it wrote, up to 2000 characters. A subagent that failed says `failed:`, one that you stopped `stopped:`, and a teammate
between turns `waits:`. The ones that are done are counted in one row.

## The agent's screen (`w`)

`w` shows the screen of the agent you are on, and `w` again, or a click on `w hide live` in the key line, hides it. What you
chose is kept for the next board. Where it stands comes from the board's width (`board/live.rs`):

- From 150 columns it is at the right, behind a line. The list stays where it is. The commits leave its rows, and the newest
  one of the agent you are on comes in under its changes, so the details go up by one row. It gives way when the text in the
  frame needs all its four rows. In a window of about 280 columns or more the rows keep their commits, and the details stay as they are.
- In a narrower one it takes the place of the details. A list of up to six rows stays as it is. A longer one gives rows to the
  screen, so that 14 of its rows show, keeps at least six and scrolls. In a low window, one under 30 rows as with the keyboard
  up, the list keeps three rows and the screen gets the rest. The rows of the find field and of the line above the list come
  from the screen there. The agent you are on stays in view, and `w` again puts the list back as it was.

The place of the line over the list, with `w` on and off, comes from the window and from how many rows the list asked for when
the board opened. So do the empty rows between the parts of the list. An agent that comes or goes changes neither: a list that
gets too long scrolls. `d` counts the rows again when it shows the agents that are done. A window that was low for a while and
a filter that you clear leave the list as it was.

One empty row always stays under the top border. The first row of the screen is the agent's sign and name, with `Live` at the
right end, or in a narrow window the branch. The worker captures as many rows as fit under it, and none while the screen is
hidden. When the agent's pane closes, the list goes to the next agent and its screen shows.

Under that is the pane's own screen: its visible screen (`capture-pane -p -e` with
no `-S`, so the blank rows below the cursor keep their places) and its cursor
(`#{cursor_flag} #{cursor_y}`), read by one tmux command, so one fork. ANSI is
kept, and it is capped at 64 KB. The used part of the screen
runs to the cursor's row or the last row with text, whichever is lower. Rows
past it are never content, and a row of colour only counts as blank. A used
part that fits the pane is drawn whole from the top, as the pane itself looks
(a cleared terminal, a short shell). A taller one:

- with the cursor shown (Claude Code, vim, a shell): the cursor sits a third of the way down, as in tmux's
  `choose-tree` preview (`screen_write_preview` in `screen-write.c`), or lower when the used part ends
  before the rows do.
- with the cursor hidden (htop): the view ends at the last row
  with text, which keeps the newest output in view.

Claude Code's own box and the hints under it are left out while the box is empty or has only Claude's grey suggestion, as the
board's box stands there. A box with typed words is always shown, by the rule of
[Send now](panel.md#while-claudes-box-has-text-in-it), and so is a menu
or a question of Claude's. The dialog of a question that you can answer on the board is left out, so that the question
stands there once.

When the 64 KB cap takes rows off a view's top, they come back blank, so the
newest row stays where it was.

A tab moves to the next stop of 8 columns, as in the terminal. Any other
control character takes no cell. OSC sequences (titles, hyperlinks) are
dropped before the colours are read, as the parser loses the rest of a line
after a link that ends in `ESC \`. When the 64 KB cap cuts inside a line,
the screen starts at the next one, so no escape is cut in half (one line
longer than the cap keeps the cut). Both apply to the tiles' previews too.
Claude Code breaks its text at the width of its own pane. In a narrower board the rows of one text are put together
first (`data::whole_lines`), so that no row is broken twice. A row goes on in the next one when that one's first word did
not fit behind it and stands under the start of the text. An empty row, a list's sign, a frame and a table end the text,
and the cursor's row stays a line of its own. Rows also stay apart where the break can be inside a word: beside a
character of two cells, as in Chinese, and between two words that are together too long for a row, as in an address.
A line too long for the board goes on in the next row (`data::wrap_row`), which counts as a row in the rules above. It
breaks at a blank where it can, and the rows after the first of a list's item start under its text. Blanks and frame
lines at the end of a row are as wide as the agent's own pane, so they are cut and never make a row.
A border, from a frame line to a frame line, is always one row, also with a title in it.
A tile's preview (`v`) wraps in the same way with five rows or more for the screen. With fewer, or on an agent that waits for you, a long line is
cut and ends in `›` (`>` in ascii), measured per grapheme as it is drawn, so that the first choices stay in it. One taller than the tile keeps its newest rows, the last on the
tile's bottom row.
A done, idle or ended agent's screen is dim, as its tile is. A capture that
failed says `capture failed` in the error role, which is a gone pane. A blank
screen says `The screen is empty.`, and before the first capture of a newly selected
agent it is `reading the screen …`.

Only the selection is captured: one `capture-pane` per fetch, on the fetch
thread, and only while the screen shows. A new selection
asks the worker at once rather than waiting for the next second.

## A message to the agent

At the bottom of the agent's screen is a box, `Message to` and the agent's name (`board/message.rs`). `⇥`, a click or a tap goes in.
While you write, the key line has the box's keys alone, and every letter is text:

| key | does |
|-----|------|
| `Enter` | sends. One that came along with a paste does not |
| `^J` | a new line |
| `esc` | back to the board. Your words stay in the box |
| `F1` | the help |

The box takes three rows and grows to six as you write. In a low window, as with the keyboard up, and on a board that few
agents keep low, the screen and the box have the whole board until `esc`. A tap on the list leaves the box and does nothing
else than select.

The message goes to the agent that the box names, whatever happens to the list, and only while it is the same Claude in
the same conversation as at your first letter. When that changed, the box says so, and one more `Enter` sends it there.
`scripts/cockpit-send` sends it, with the checks and the paste of the panel ([Panel](panel.md)), as a job of the tmux
server: it goes on when you close the board. After 20 seconds without a paste, as when tmux stood still, it sends nothing. Nothing is sent to an agent that is gone, that asks something, or that has text
in its own box. The box says why, and your words stay.

After a send the box says what is known: `Sending`, then `Sent. Not seen by the agent yet`, and `It arrived` only once the
message is in the agent's transcript. An agent that works gets it when it can, and the box says that too. After 10 seconds without a sign of it
the box says so and keeps your words. A line that starts with `/` or `!`, and a message to another agent than Claude, only gets `Sent`, as no
transcript shows those.

Your words are in `$XDG_STATE_HOME/tmux-cockpit/panel/<server>-<N>.message`, one file for each agent, from the first letter until
they arrived. `<server>` is the tmux server's pid, `:` and its start. After tmux restarts, the words
come back into the box of the pane that runs the conversation they were typed for, not sent, and the send asks for one more
`Enter`. A message that was on its way when tmux ended comes back with what its sender said last, in `<file>.said`: one that
arrived is gone from the box, and of one that was sent with no sign of it the box says `Cockpit can't see whether it was
sent. Look at its screen`. The file keeps that doubt, here and after any send that ended with no sign of the message: every
board says it again, also after tmux restarts, until you change the words or send them. Until that conversation runs again they stay in their file, and the line over the list names who they wait for:
`Words wait for 2 agents that don't run: Cleanup, Builder14`. In a narrow window it has as many whole names as fit,
`Words wait for Cleanup and 1 more`, and only the count when not one fits. A hidden panel's agent is named by its folder, and `an agent with no name` stands for one whose file has none. Two agents with one name are named twice.
A box that already has newer words keeps them, and the older ones come back when it is empty. Of two files for one
conversation the box takes the one written last, and the other goes to tmux's paste list with a note. Words that
waited 30 days from their last write for a conversation that no pane runs go there too, with the note `Cleanup's words are in tmux's paste list, after 30 days`, or `Words for 3 agents are in tmux's paste
list, after 30 days`, and so does what an interrupted write left in a temporary file. Words for a conversation that runs stay, however old, until you choose its agent. A conversation runs while the claude that a pane's hooks named has not ended, also behind another program. A pane whose claude ended keeps its `@cockpit_session` and runs none. The board also counts a background job seen through its viewer and an agent with none of cockpit's hooks. For such an agent it asks Claude Code which conversation it runs, and no words go by their age until that answer is there or its 2.5 s are over. The panel reads the panes' options alone and sees neither, so a hidden panel's words for such a conversation go by their age. When one look has two such notes, the second comes once the first is gone. A file goes only once tmux has its words. Words for a pane with no conversation, as a shell, go to
tmux's paste list, and the board says so (#3428). Two boards, as on a computer and a phone, show and
change the same words: each key reads the file, changes it and writes it under one lock. When the other board changed them
while you write, the box says so. When it did so just ahead of your `Enter`, nothing is sent until one more. When the
agent's pane closes, your words go to tmux's paste list, and the board's note says it, at the next open if no board was open.

## The tiles (`v`)

120 columns, 5 agents, 2 columns, full density. The width is the board's own
area, not the terminal's.

```
 Board  1 waits for you · 2 working

┌ 1 ! Setup · vpn ─────────────────────────────────────────┐┏▎2 ●◆ Tests · cockpit ← ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ ┓
│Ask  to run: sudo openvpn --config                      4m│┃Run  shellcheck cockpit.tmux tests/run.sh              32s┃
│/etc/openvpn/work.conf --daemon --log /var/log/ovpn.log   │┃While the suite runs: shellcheck on the two scripts.      ┃
│Bash command                                              │┃$ make check                                              ┃
│sudo openvpn --config /etc/openvpn/work.conf --daemon     │┃1001 assertions, 0 failures                               ┃
│Do you want to proceed?                                   │┃$ shellcheck cockpit.tmux tests/run.sh                    ┃
│❯ 1. Yes   2. Yes, don't ask again   3. No                │┃                                                          ┃
└─────────────────────────────────────── main · opus · 46k ┘┗━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━ main · opus · 84k ┛
┌ 3 ● Review · work ───────────────────────────────────────┐┌ 4 ✓↵ Clicks · work ──────────────────────────────────────┐
│Agent   Review of phase 1                               4m││Said  Pushed the branch and opened the pull request.   12m│
│The review agent runs. I wait for its report.             ││  ✓ pushed to origin/fix/left-click                       │
│⏺ Agent (fleet-gate-review)                               ││❯                                                         │
│  Read tests/fleet.sh, 214 lines                          ││                                                          │
│  Read scripts/agent-state, 412 lines                     ││                                                          │
│                                                          ││                                                          │
└─────────────────────────────────────── work · opus · 61k ┘└─────────────────────────────────────── work · opus · 30k ┘
┌ 5 · Notes · work ────────────────────────────────────────┐
│idle                                                      │
│❯                                                         │
│                                                          │
│                                                          │
│                                                          │
│                                                          │
└──────────────────────────────────────── work · opus · 9k ┘

  Enter open  a answer  f panel  i info  ? keys  esc close                                                      2 of 5
```

A tile says what a row of the list says, in the same form: the number, the mark, the name and the session in its
border, then the kind, the text and the age. Tile 1 waits, so its border is red, as it is on an
agent that failed; the footer says `a answer` while it is selected. Tile 2 is the selection: the thick border, `▎`
and its name in bold, all blue, also on an agent that waits, so it still shows under
`NO_COLOR`. It is also the pane you opened the board from, with `←` after its name. The `◆` after its state glyph is a pending review.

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
| `⇥` `⇧⇥` | next / previous agent, wrapping. With the agent's screen open `⇥` goes into the [box for a message](#a-message-to-the-agent) |
| `n` `p` | the first agent of the next / previous session in the list, wrapping |
| `1`-`9` | the agent on that row, counted from the first one in sight. Selects, does not open it |
| `g` `G` | first / last row |
| `u` | the next `!` agent, wrapping |
| `[` `]` `PgUp` `PgDn` | scroll a screenful. The selection only moves to stay on screen |
| `Enter` | open the selected pane, close the board |
| `i` | [all details](#all-details-i) of the agent |
| `a` `r` `f` `x` `o` `m` | as in the tiles |
| `L` | as in the tiles |
| `R` | restart this agent's claude, or every idle claude of its session: the question has a row for each, and `y` there means this agent, whichever row is lit (see Extra actions, #2671, #3281) |
| `d` | show or hide the agents that are done |
| `w` | show or hide the [agent's screen](#the-agents-screen-w) |
| `s` `S` | mark this finished agent as seen, or all of them |
| `/` | find: open the field and filter as you type (see [Find](#the-board)) |
| `v` | the tiles |
| `?` `^L` `q` | as in the tiles |
| `esc` | the first that applies: dismiss a `✕` note, close the details or the question window, close the find field (clearing it), clear a kept filter, close the board |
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
| `a` | answer a `!` agent, ask any other. The footer says which. On a `!` whose open AskUserQuestion or finished plan the board read, it opens [the question window](#the-question-window). On another `!`, a tool's permission prompt or a subagent's ask, it opens the pane, and on the rest it leaves a note |
| `x` | kill the agent's pane, after a confirm (`kill %N`). The window's other panes stay. On an ended agent it closes the pane left behind |
| `o` | on an ended agent whose `@cockpit_session` is a session id: `claude --resume <id>` in a new pane beside it, in the folder its session started in, `@cockpit_resume_dir`, under the account it ran under, `@cockpit_cfg` (`resume %N`). It asks first, as the new one runs outside any sandbox, unless the hooks of the claude that ended saw that it ran in none (#3043). A claude started before the update to hook ABI 12, or a Claude Code before 2.1.214, leaves no word on that, so it asks for those too. A resume that ends with a non-zero status or a signal keeps its pane, with its words and a cockpit line at the bottom, until a key closes it. Not offered anywhere else, nor on a pane still bound to a background job |
| `m` | on a claude with no turn running or waiting for an answer, and no subagent of it running, move it to the next open account of `@cockpit_pool` (`switch %N`). `cockpit-board` hands that to `cockpit-tui accounts switch`, which switches through the account mod, and restarts the pane when the mod is not loaded or cannot switch it (#1817). It passes the account the tile showed and the claude that ran there, `<account>:<pid>/<session>/<claude pid>:<start>`, as `--seen`, read once after the key is pressed, before the question and off the board's keys (#2986). So a yes never reaches a claude that came after the question: a pane that runs another one by then is left alone, and so is one after `/clear` or `/resume`. A pane whose claude no hook named, or whose named one is not in front, is left alone with why and what to do ([accounts.md](accounts.md#a-claude-that-m-r-and-a-save-leave)). A pane that is on another account by then, as after a switch tmux answered late, is left alone too, each with `✕ cockpit: <name> changed meanwhile, so nothing was done. Look, then try again` (#2695). A refusal comes back as a `✕` note with the switch's reason. On a claude that left something else running after its turn, and on one whose hooks set no state, a fresh one that has had no prompt yet included, or `error`, a background command may still run (#2671): when the switch's own first pick for the pane (`fleet::restarts`: the next open account, the account mod's mark and the token file the mod would take) is a restart, it asks first, `A background command may still be running. Claude would lose track of it. Restart anyway?`, and `y` passes `--yes=background` to the switch, through `$COCKPIT_ACTION.yes`. It asks the same before a restart that could lose unsent or queued text, when the account mod's draft mark `@cockpit_draft` does not read `0` for the pane's claude (#2673): `Unsent or queued text would be lost. Restart anyway?` for a `1`, `It may have unsent or queued text. Restart anyway?` for none, as on a claude without the account mod, or another claude's, and `Unsent or queued text may be lost, and Claude would lose track of a background command that may still be running. Restart anyway?` with a background command too. There `y` passes a `--yes=<word>` for each thing the question named, and each covers only what it names (#2673). Before a restart that starts a new session without the pane's conversation it asks `The new Claude would start without this conversation: <why>. Restart anyway?`, and before a resume that leaves out something that changes the session, `It resumes without <what>. Restart anyway?`, with the words above after either when they hold too (#2902). A switch through the account mod ends nothing and asks nothing. Anywhere else the key is not offered. There it leaves the note `switch needs a claude with no turn or subagent running`, and nothing exits |
| `R` | on a claude with a session id where `m` is offered, and no job, restart it in the same pane and resume its conversation (`restart %N`, #2671). It always asks first: `Restart <name>?` in the border, with where it is, what it does now, and `Any unsent text is lost.`, with `A background command may still be running. Claude would lose track of it.` for a claude whose hooks set no state or `error`, and `It starts without <what>.` for what the resume starts it without that changes its session, as `resume restart` names it, read once after the key is pressed, off the board's keys (#2880). `y` passes `--yes=dropped`, `--yes=text` and `--yes=background` for what the question named, `text` only when the account mod's draft mark does not read `0`, so text typed after the question still leaves the pane through the draft gate. `cockpit-board` hands that to `cockpit-tui resume restart %N --seen <pid>/<session>/<claude pid>:<start>`, the claude that ran there when the key was pressed, so a pane that runs another claude by then is left alone with `✕ cockpit: <label> changed meanwhile, so nothing was done. Look, then try again`, and so is one whose claude changed its session (#2986). A pane the account mod bills is billed to the same account again once its new claude has loaded the mod ([accounts.md](accounts.md#r-on-a-billed-pane), #2868). Its line is the note: `✓ cockpit: <label> restarted and resumed session <id>` on success, and its reason after `✕ cockpit: ` otherwise. Anywhere else the key is not offered. There it leaves the note `restart needs a claude with a session and no turn or subagent running`, and nothing exits |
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
shrinks. `w` on the list, then `esc`, `?` and `Enter` go last (`chrome::fit`). On the list: `Enter open`, `i all details`,
`r changes`, `w live` or `w hide live`, `? signs and keys` and `esc close`. On the tiles: `Enter open`, then the key that fits
the agent, `a answer` on a `!` and `r review` on a `◆`. On any other agent that place is empty, so no key after it moves.
`a` and `r` still work there, and stand under `?`. Then `f panel` and `i info`, then `x kill`, `o resume` on an ended agent
that has a session id, `m switch` on a claude the switch would not refuse, and `R restart`. The cut drops those first. With a kept filter, `esc clear filter` stands in place of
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
names no account for is refused with `✕ cockpit: account not changed, the account of <name> isn't
known. Send it a prompt first`. `R` → `restart` (#2671) is offered where `m` is, on a claude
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
them in order as above. With nothing left the note says why, `✕ cockpit: nothing to restart in api: 2
busy agents`, and when the claudes or yes words would not fit one `.expect` or `.yes` line
(`EXPECT_MAX`), `✕ cockpit: 45 agents are too many at once. Find fewer with /, then press R`. The confirm closes with `✕
cockpit: nothing done, <name> is closed already` if any of its panes goes, and each `resume restart` reads its pane again before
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
stuck, or the account mod may load in none of them (#2868). Its note counts the restarted panes: `✓ cockpit: 3 of
3 restarted`, or `✕ cockpit: 1 of 4 restarted. checkout is working. Restart it when it is done`, with the reason of
the failure that stopped the run, else of the first one. When there is more to say, as another failure, a pane not
tried or one that went without something, it ends with `. The others: <log>`, unless the reason names the log already. Where all restarted, the note names what
each went without, as `api without the env PATH` or `api without its wrapper x`: past five the first five and then
`and 2 more, see the log`, each cut past 300 characters with `...`, as the board reads at most 4 KiB of a note.
The log keeps every pane's line, and after a stop at exit 3 or 4 it names the panes not tried. A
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
while the selected row is still that pane, and else closes with `✕ cockpit: nothing done, the list
moved. Select <name>, then try again`. One read of the accounts and one of what runs in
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
itself with the note `✕ cockpit: nothing done, <name> is closed already`. Step 6's
`deliver` is meant to open the same confirm.

**Clicks and taps.** A click on a row of the list or on a tile selects it, and one on the selected row does
what `Enter` does there: it opens the agent. A click on a hint of the key line presses its key. A click that comes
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
`· esc dismiss`. One that does not fit on the key line takes up to three rows, over the last rows of the
board: no row moves, and they are back when it goes. Over a list cut to three rows it takes two at most, and never the
selected agent's. What still does not fit is cut at its start, as its end says what to do. Any other note fades after 5 s. A kill that succeeds leaves
`✓ cockpit: killed <label>`, the label read before the kill. When cockpit-tui's pane listing
after the kill fails (#2718), the note is
`✕ cockpit: <label> may still be open. Look for it on the board`, and the board's log
line has the listing's words, or `cockpit-tui is too old. Run make tui in <folder>` for a
board with no listing. An extra-action key
pressed where it is not offered, or `a` on an agent it does not apply to, leaves
a 2 s note.

```
 ✕ cockpit: that pane is closed already · esc dismiss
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
The board says the first of the seven that the store refuses on its footer, with what to do, and writes the
store's line to its log, once per run and never over another note (`hook::refused_dir`):

```
 ✕ cockpit: others can open /st/tmux-cockpit/subs. Run chmod 700 on it · esc dismiss
```

One that is a link, a file or another user's gives `✕ cockpit: /st/tmux-cockpit/subs can't be used. It must be a
folder of your own`.

A session's log or `.live` in a private `subs/` that the board cannot read is no hook data, and
the first one a fetch meets goes on the footer the same way, once per run, and the log has the words the doctor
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
 ✕ cockpit: some subagents may be missing here. Why: ~/.local/state/tmux-cockpit/tui.log · esc dismiss
```

A pane's `@cockpit_subs` that is set and is not a count, such as `x`, ` 2`, `2.0`, `-1` or a
number past 4294967295, gives the same note, and the log has the pane and the value, quoted (#2029). The pane's
count is 0, so its row draws as one whose hook counts none.

The selection is also kept in
`$XDG_STATE_HOME/tmux-cockpit/board.state` (`~/.local/state` if not absolute), so the next
plain `prefix w` opens on the same pane while it exists, or on the first row when that one is under a closed done line. A `--select %N` wins over
the file. Without either, or when
the pane is gone, the board opens on the first `!`, else the client's pane,
else the first tile. The file is written on every exit, created new beside it
with `O_NOFOLLOW`, mode 0600, and renamed over it; `COCKPIT_READONLY` skips the
write. It is read back strictly: no symlink, a regular file of at most 64 KiB,
the head `cockpit-board-state 1`, then known `key value` lines: `sel %N` at
most once, then `done show` when the done agents show, then `live show` when the agent's screen does, then at most one `filter <text>` line, the kept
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
selection, the choices for the done agents and the agent's screen, and the filter only. The reopened board shows the loading card for its first fetch.

## The help

`?` covers the whole board, one column, so nothing is cut at 60 columns, and
lists the keys of the layout on screen. Rows that do not fit scroll: the last
line says `↑↓ scroll  esc back` and, at its end, `1-28 of 41`. Any other key closes it.
Every screen's `?` is the same code. The list's:

```
Keys
signs
!         waiting for you
✕         failed
●         works
●         the turn ended and something still runs
◑         the same for 3 hours or more. It blinks gently until you open the pane
○         the same for 5 hours or more. It blinks like the ! until you open the pane,
          in the tabs and borders too
✓         done
✓         in green: done for 5 hours or more, and you have not seen its answer
·         idle
82%       in a tab: the agent's context is that full, from 80%
–         ended
◆         changes for you to review
←         where you are, the pane you opened the board from
◫         Read: reads a file
✎◫        Edit or Write: changes a file, or writes a new one
⌕◫        Search: searches in files
⌕⊛        Web: searches the web
⊛         Page: opens a web page
>_        Run: runs a command now
>         a command still runs in the background, with its own time
★         Skill: uses a skill
⇄         MCP: uses a tool of an MCP server
✉→        Message: writes to another agent
♙         Agent: a subagent or a teammate works for it
✻         Thinks: between two actions
✉2        2 messages of other agents wait for it. The part over the list says what brings them
· web     behind a name: the project, when two have the same name
account ?  cockpit can't tell which account pays. i says why
wk/       a worktree, a second folder of the project
5m        for how long, such as waiting or working
▎         the row you are on
not updated  tmux does not answer, so what you see is old

move
j k  ↑ ↓  row, or scroll in all details (i)
⇥ ⇧⇥      next / previous agent
1-9       the agent on that row, counted from the first one in sight
g G       first / last
u         next one that waits for you
[ ]       scroll a screenful
n p       next / previous session
/         find: filter the list as you type

act on the selected agent
Enter     open this pane, close the board
a         answer / ask this agent
r         review its diff
f         panel for this pane
i         all details of the agent, with each subagent
s         mark this finished agent as seen
S         mark all finished agents as seen

view
d         show / hide the agents that are done
w         show / hide the agent's screen
?         this help
v         tiles / list
^L        sort again
q esc     close the board

from any pane, after Ctrl+Space
0 2 5     open window 5 of session 2
0 2       open session 2
esc back
```

The rows on the numbers stand there only while a key of the prefix table is bound to them
([Session numbers](status-bar.md#session-numbers)), and name your own prefix and key. Each mark has the color that it has on a row.

The tiles' help lists `h l ← →` as columns, `1-9` as tiles by number, `[ ]` as
pages. It has two marks more, which only a tile draws: `↵` for a review that the agent has, and `▣` for an open panel.

## The triage overlay

Phase 2, not shipped. It answers a blocked agent in place rather than attaching
to its pane, and reserves the action line `deliver %N`. Its design is on
[#61](https://github.com/TzachiSh/tmux-cockpit/issues/61), in the research
lane's `ux.md` §2.

## The question window

`a` on a `!` agent whose transcript holds an open AskUserQuestion or a finished plan of its main thread shows that
question in place of the board (#1506) and takes the answer (#1507). Beside the agent's screen (`w`) the answers stand in
the box at its bottom instead, where they fit: one question, one answer to pick, no preview. The same keys work in both.

The question is open in the agent's pane all the time. The first answer counts, and the other place closes. The board takes
an answer for up to an hour, while the agent's hook waits for it ([ask.md](ask.md#the-flow)). When none waits, the window is
to read and `Enter` opens the pane: with `@cockpit_plugin_ask` off, after the hour (`Too late to answer here. Enter opens it`),
and after ten minutes in a Claude Code whose settings still have the hook without its `timeout`, until `install.sh --hooks`
brings it. A permission other than a finished plan takes no answer on the board, and its box says
`It asks for your OK. Enter opens it`. When a question and a permission wait at once, the board shows the question, whichever the
pane has in front, and your answer ends only that question. Then the permission shows (#3477). The frame's bottom border says
`1 more waits, i`, and `i` lists all that wait, the oldest first, each with `answer on the board` or `answer in its pane`.

Two boards, as on a computer and a phone, show and change the same answer, as they do a message. The one that did not make
the change says `Another board changed your answer`, and its cursor goes to what the other chose. When the change comes just
ahead of your `Enter`, nothing is sent until one more. Of two answers sent at once the first counts.

No answer is lit when a question opens, nor in the next part of one with several, so an `Enter` by habit, or the second of two,
gives none. It does nothing until a number, an arrow or a click lights an answer. One you chose before is lit again.

An answer goes only to the question you saw. When the agent has moved on, nothing is sent and the board says so. After a
send it says `Sending`, and `<agent> has your answer` once the agent's transcript has it. An answer in your own words stays
open then. What you type behind it stays in the field, where `Enter` is a new line, and the line under it says
`This is not sent`. Only `esc` goes back then, and the words go to tmux's paste list. With an empty field `Enter` goes back
too.
An answer by number alone closes by itself. What you type is in
`$XDG_STATE_HOME/tmux-cockpit/panel/<server>-<N>.answer` until then, so `esc` or a closed board loses none of
it. After tmux restarts the question is gone, so what the agent does not have of it goes to tmux's paste list. A sent answer is also in the store's `ask.<session>` (`$XDG_STATE_HOME/tmux-cockpit/store`) until the agent's hook has
ended, which empties it. After a hook that was killed the board that sent it does, or the session's next answer takes its
place. When the question goes without your words, its pane closes, or you leave it with `esc` when it is too late, they are in tmux's paste list.

When the board is back from a question or a plan that got an answer, 2 seconds start in which `Enter` opens no pane. All
other keys and a click work at once.

**A finished plan** (#3467) has the same window, titled `Plan · from Lead`. The plan scrolls with `↑ ↓`, `PgUp`, `PgDn` and the
wheel, and its answers stay in sight under it. They are the ones that Claude Code's own window in the pane has at that moment:

| answer | the agent goes on |
|--------|-------------------|
| `Yes, and use auto mode`, or `Yes, auto-accept edits` where auto mode is not allowed | in the mode it names |
| `Yes, manually approve edits` | and asks before each edit |
| words that you type | with no yes: it gets them as the reason, and plans again |

The board looks at the pane's window again as it
sends. When your answer is not there any more it says `Its answers changed, so nothing was sent`, or `Its answers don't show in its pane now, so nothing was sent` when
another view covers them. A plan that quotes Claude Code's question to you gets no answers on the board either. Other answers, as the one that turns on bypass permissions,
are in the pane alone. Where the board can't read the window, or Code Mode is on, it shows the plan with no answers, and `Enter`
opens the pane. The box beside the agent's screen has the plan's first line, and `a` shows the rest.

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
`F2` shows the rest for each answer: its risk, whether it can be undone and why the agent suggests
it, under a line that says that the agent wrote this and nothing checks it. An action tag at the
end of the question gives a line there too, `The agent says this is: merge PR <n>`, `clean up
lane <branch>` or `continue the queue`. When the answers' quantities compare, each has a bar
line, as `size ███▊ 3mb`, and a qty that does not compare has the line without a bar, or `3 files` with no unit. A tag that is not
well formed, an action tag included, stays in the text.

| key | does |
|-----|------|
| `Enter` | give the answer you are on, and nothing while you are on none. With several questions the next one without an answer follows, and the last one sends them all |
| `1` to `9` | go to that answer, or pick it where you can choose several |
| `space` | pick the answer you are on, where you can choose several |
| any letter | your own answer, in the last row. There a number is text too, and `^J` is a new line |
| `↑` `↓` | move between the answers. One taller than the window scrolls a line at a time before the cursor leaves it, and `↑` on the first one scrolls up to the question |
| `⇥` `⇧⇥` | the next / previous question |
| `F2` | the risks of the answers, why the agent suggests one and the action it names, and back. The key line has it only where an answer has a risk, can't be undone or has a tag that could not be read |
| `esc` | back to the answers, or to the board. What you typed stays |
| `F1` | the keys |

Where the window is only to read, `Enter` opens the pane. A letter does nothing there, as in the window it is text and never
a command.

A click on an answer moves to it, on any of its lines, and picks it where you can choose several. A second one there does
what `Enter` does. A click on a question's name shows that question. A click on a
hint, and one that comes after the window changed its size, are as in the list ("Clicks and taps" under [Keys](#keys)).
The wheel does nothing here.

When the question ends while you are at it, as with an answer in the pane, it stays and says so: `<agent> has an answer,
from its pane or another board`, `<agent> has moved on to another question`, `<agent> has moved on: the question is no
longer open` or `<agent> is gone`. What you type still goes to your own answer, so no letter of it is a key of the board.
`Enter` is a new line there, and only `esc` goes back. Your words are then in tmux's paste list. With an empty field `Enter`
goes back too. When it gets too late to answer here, `Enter` is a new line too while you have words, and the line under them
says `Too late to answer here. This is not sent`. With an empty field it opens the pane. A board too small for the window shows `Make the window larger or rotate` and takes only `esc`.

## The info screen

`cockpit-tui info %N` is what `prefix i` opens, in a popup that runs it through
`scripts/cockpit-info` (#2107). `@cockpit_info_key` still names the key, and `off`
unbinds it. In the board, `i` draws the same screen
as an overlay over the selected pane and `esc` returns to the board. The board
no longer exits with `info %N` for the wrapper, and `cockpit-board` has no
`info` arm: an `info` line from an old binary is an unknown verb. The module is `info` (the
screen) and `data::info` (the facts). Both are in the module table, in
[docs/contributing/tui-code.md, "Modules"](contributing/tui-code.md#modules).

It shows, in this order, and leaves out what is not there: `pane`, `description` (`@cockpit_desc`, whole, when it is not the title), `folder` (the pane's cwd),
`set to` (`@cockpit_dir`, and `missing` when the directory is gone), `works in`
as `<dir>  (<source>)`, the work dir (#452) and in words where it comes from, `set for this pane`, `its last commands ran
there`, `Claude's folder` or `the pane's folder` (#1355), `project` (the repo's name, when the git root's folder has another, as in a worktree), `repo` (the git root), `branch` when HEAD is on one,
`state` with its mark and `@panestate_msg` or the whole question, `choices` of that question, `job` with `@cockpit_job` for a viewer pane
bound to a background job (#460), the `doing` / `said` / `asked` rows with their
ages and the `/btw` pointer for an agent pane, `review` with the queued review's buffer,
`changes`, what they are compared with and 10 letters of its commit, `chat id`, the Claude Code session, `title`, `cockpit` (the version, and the binary's path when the plugin asks for another version) and `reviews in`, the review dir, with how many comments
are not sent yet and how many are delivered. The git root and the review base are Rust, on the `gitsafe`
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
`pane_no_dir` says `the pane's folder took too long to read. Is its drive slow? Try again` (#2640). Any other exit, exit 1
included, and an answer that is neither empty nor starts with `/`, give status 5
and no folder: a board that does not answer as the plugin needs, as an older one
answers exit 1 for a pane it does not count. `pane_no_dir` says stale_fix's line (#1987), never that
the pane is closed. A board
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
the plugin: both callers say `tui_build`'s line, `make tui`.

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

**`cockpit-tui msg`** (#1575) holds the messages between agents: `who` lists the sessions that can
receive one, by name (#3064), and `send`, `list` and `read` store, list and print them. It is run as
`scripts/cockpit-msg`, which sets the store's folder first (#1751), by the mod's `message` tool and by hand.
[Messages between sessions](reference/states.md#messages-between-sessions) holds their rules,
the store and the exit codes.

## The board as the review queue

`prefix r` opens the board, the same command `prefix w` runs, and
`@cockpit_review_window on` opens it in a window. The fzf fleet queue is gone, and
`tmux-review --fleet` went with it. `r` on a row opens the review loop as before.

**What git says.** The part over the list has the branch, the folder, the changes and the newest commit of the agent you are on, and a row
has the newest commit in a wide window ([above](#the-board)). `--json` has the diff stat as `diff`: `+a -d`, the lines added and deleted in tracked files
(a staged new file is tracked), then `?N new` for untracked files, whose lines
count nowhere (#454), an untracked nested repo one of them (#2402); `?N new` alone when only
untracked files changed, `clean`,
`no repo`, `unresolved`, `git slow` (#2363, below), `git timed out` (#2367) or `git wait failed`
(#2459). The stat of a repo with untracked files needs git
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
counts yet reads `git slow`. It shows its repo and branch, `loc` and the
branch, once its rev-parse answered, and an empty `loc` and no branch
while that has not answered either. The read does not kill the scan: its facts land at a later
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
