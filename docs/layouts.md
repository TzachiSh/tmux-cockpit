# Using tm, layout saves and resume

This page is how to use `tm`, the session launcher, and how to save and restore a layout and
resume a Claude Code session: the sessions picker, layout saves, the plan of a restore, the
restore, the saves picker and the resume rules.

The `tm` picker is `cockpit-tui sessions` (#245, #228), not fzf. See
[The sessions picker](#the-sessions-picker) below for the keys and the action contract.

## tm, the session launcher

`prefix + s` opens it in a popup sized to its sessions: no empty half-screen.

```sh
tm <name>     attach to <name>, creating it if missing
tm            pick a session; a name nothing matches + Enter creates it
tm --needs    the picker, only the sessions waiting for you or failed
tm -k [name]  kill sessions (no name = pick one: ^X, then y)
tm -l         list sessions
tm -r         pick a layout save to restore: Enter restores it, s saves now
tm -r <save>  restore a layout save (latest: the newest), then attach to its first session
tm -r --dry-run <save>   what a restore would do, changing nothing
tm --save     save the layout now
tm --saves    the saves, newest first
```

Each row reads `1 ! api-gateway  2 agents  2 windows  ◉  5m`: the session's number, the
worst agent state in the session (`!` waiting for you, `✕` failed, a green `●` works, a yellow circle
when something still runs after the turn, `✓` done, `·` idle, blank for no agent), the name, counts, `◉` when another client
is on it, and when you last used it. Sessions waiting for you come first, the
rest by last use, and your own session last with `(here)`, so `prefix + s Enter`
opens the session you just left. The order holds still while the
picker is open. The glyphs refresh every 2 s.

In the picker: typing **filters**. `Enter` opens the session, or creates the typed name when
nothing matches; `alt-Enter` creates it even when something does. `^X` asks before
it kills, and names what you would lose (agents, windows, unsent text), and another
terminal that the session is open on: `y` kills, `Enter` and `esc` go back. Your own session refuses (`tm -k <name>` still
kills anything, by name). `F2` renames. `1`-`9` open the session with that number while the filter is empty.
The preview, when the popup is 60 columns or wider, shows the session's windows
with their states and the question a waiting agent asks. After a kill or a rename
the picker comes back. `tm` uses `switch-client` inside tmux and `attach-session`
outside, and checks `session_attached` rather than `$TMUX` to tell the
difference: anything launched from a pane inherits `$TMUX`, so a terminal
opened inside tmux still carries it after the session is detached. `tm` finds a
session by its name in the session list, and reads the list, `session_attached`,
and the pane and session it runs in again when tmux's format time limit cuts the
answer; after three cut reads it says what it could not read and exits 1, and a
session it has just made is left in the picker.

`tm` acts on what the picker wrote only after checking it again: the target must
be a session id, and the name the picker showed must still be the session's live
name, so a kill never lands on a session renamed or replaced since the screen was
drawn. A refusal says why with a `✕`.

**Touch.** A click selects a row and a click on the selected row opens it. A click on a hint of the key line is
its key, so `^X kill` asks. In the question a click lights a row and a second one on it answers. There
is no separate touch layout. Below 100 client columns the popup is full width. `set -g @cockpit_icons
ascii` swaps the glyphs for `! x * + .` where a terminal draws them at the wrong
width.

A client with under 14 lines beside its status bar has no room for a popup and its border, so `prefix + s` opens `tm`
in a window of the client's session instead. The window closes when `tm` is done. Under 13 lines
even that is too short and the screen asks for a larger terminal.

Without a terminal, `tm` lists the sessions and reads a name. At a terminal the
picker needs `cockpit-tui`: without one that runs, or with one older than `TUI_MIN`,
`tm` refuses with a line that names `make tui` and `scripts/tui-fetch` (#1899).

## tm and layout saves

`tm --save`, `tm --saves`, `tm -r --dry-run <save>` and `tm -r <save>` run `cockpit-tui layout
save`, `list`, `plan` and `restore` (see [Layout saves](#layout-saves) below). A
save is a name from `tm --saves`, or `latest`. A `cockpit-tui` older than `TUI_MIN`
(`scripts/lib/tui.sh`) runs none of them: `tm` checks the board before its first verb,
and refuses with the line that names `make tui` and `scripts/tui-fetch` (#1899).

**Bare `tm -r`** opens the saves picker, `cockpit-tui layouts` (see [The saves
picker](#the-saves-picker) below). `Enter` on a save restores it as `tm -r <save>` does,
and esc leaves it: tm then exits 1, as the picker does, and exits 0 only once a restore has
attached. The board's `L` reads that to end the board or come back to it. The picker needs a
terminal: without one, `tm -r` names `tm -r latest` and `tm --saves` instead. A `cockpit-tui`
older than `TUI_MIN` is refused before the picker opens, as `tm -r <save>` is.
`tm` tells the picker what of tmux-resurrect's the server has, and the picker warns as `tm -r`
does. With no server there is nothing to tell it yet, and the restore says so once it has
started one. The menu's `Layouts…` row (`prefix + a l`) opens the same picker in a popup, and
the board's `L` in the board's popup. There a refusal waits for `Esc`, `q` or a tap, so its line is not lost
as the popup closes. A stale binary's line goes to the client's status line, as in the sessions
popup.

`tm -r` prints the restore's report, then attaches to the session the restore names, the save's
first session that is there (`attach-session` outside tmux, `switch-client` inside). The client
then shows the report's counts line until a key, and the key to the saves picker, where the
restored save's preview shows that report:

```
restored 48 of 51 panes, 3 failed · prefix a l
```

When the restore started panes in your home folder, the counts say how many, as in
`restored 51 of 51 panes, 2 in your home folder`
(#2689).

`prefix a l` is the ≡ menu's `Layouts…` row, behind the key bound as the menu
(`@cockpit_menu_key`). With no menu key bound, `off` or one tmux refused, the line ends at its
counts.

A restore that named no session says so with a `✕`, and `tm` exits with the restore's code (4:
every pane to restore failed), or 1 when that was 0. A refused restore exits 1 with the binary's
line.

For a tmux.conf that still loads tmux-resurrect or tmux-continuum, `tm -r` warns first. While
the server has `@continuum-restore on`, it says so: continuum restores tmux-resurrect's save as
a server starts, and the restore then finds those windows already there. While tmux-resurrect
is loaded without that (it sets some `@resurrect-*` options on itself), `tm -r` says that its
own restore would make these windows a second time. Either warning ends with the fix that
`install.sh --check`'s `resurrect` row gives too, held once in `scripts/lib/resurrect.sh`:
remove both plugins' `@plugin` lines and their options from tmux.conf, as cockpit saves and
restores the layout itself (#1691).

With no tmux server, `tm` starts one with a placeholder session, `_restore<pid>`, and removes it
once the restore is done, or when `tm` ends first. That start sets the server's environment,
which every pane the restore makes takes, so it leaves out one Claude session's variables, as a
new session's does (below). `tm` starts that session from `/`, as it does a new session, so
the placeholder's own shell starts in `/`.

**With no session running**, plain `tm` at a terminal offers the save `cockpit-tui layout
pinned` names, by name. Every save counts then, on no server and on a server with no session
alike, as `exit-empty off` keeps one up once its last session closed: that is the newest save,
past any exit save that lost panes as a session closed ("What is kept" in [Layout
saves](#layout-saves)):

```
Restore 1795951160000-manual.json (2h ago: 2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)) [Y/n]
```

`Enter` or `y` restores it as `tm -r` does. Any other answer goes on to the name prompt. Without
`cockpit-tui`, a terminal or a save, there is no offer. A refused `layout pinned` shows the binary's
line and offers nothing. An answer that is not a save line offers nothing too, and `tm` says why
(below). `layout pinned` has 4 s here, `TUI_LOCK_BOUND`, as at the plugin's load: on a slow or stuck
drive under the state folder `tm` says `cockpit: no answer from the saves folder in 4 s, so no
restore is offered. Once it answers: tm -r`, offers nothing and goes on to the name prompt. The
server it then starts stays undecided, and its load asks again (#2688). `tm -r` has no bound: it
waits on a drive that is still stuck. A `cockpit-tui` older than `TUI_MIN` gets no offer and no line
(#1899). The offer is a passive path, as the first-start line below is, and the owner ruled on #1785
that an old `cockpit-tui` shows no line there: the plugin's load shows its stale hint to the first
client, and `tm -r` refuses with the stale line.

**On a server `tm` did not ask about**, the first client is told instead. `tm <name>`, a plain
`tmux` and an attach to a server started detached never reach the offer. So when the plugin
loads with no client on a session, and `cockpit-tui layout pinned` names a save, the first
client shows, until a key:

```
tmux-cockpit: 1795951160000-manual.json holds the layout to restore: 2 sessions, 5 windows, 9 panes (3 claude, 1 ssh) · prefix a l
```

On a server with a session, that save is from before the server started. On a server with no
session, as `exit-empty off` keeps once its last session closed, `layout pinned` counts the
server's own saves too (#1891), so the save may be one of them. The line does not say when the
save was made.

The line names the save, not `latest`: a later save does not hide it, and pruning keeps it. It
ends with the menu key as the line after a restore does, and with none bound it names the save
alone.

**The restore decision** is the server option `@cockpit_restore_decided`. `tm` sets it once it
has restored or its offer was declined, and the client it attaches is then not shown the line.
On the paths `tm` does not see, the line's one-shot sets it once the first client has been
shown the line. A load sets it at once when `layout pinned` names no save, or
when a client is on a session already (the plugin added to, or reloaded into, a
running server). A `cockpit-tui` that cannot say (missing, stale, refusing it, or silent past
its bound) leaves the
decision to a later load: a reload decides at once, since a client is
on a session then, and otherwise it is the next server's start. The automatic saves wait for
the decision: until it is made, each one writes no save and records `skipped: the restore is
not decided yet` ([Layout saves](#layout-saves) below).

A refused `layout pinned` shows `cockpit: the last layout can't be read. Choose another one with tm
-r` in its place, as for a save 0.8.0 wrote in schema 1, which `tm -r` would refuse too. An answer
with exit 0 that is not a save line, one line of `layout list`'s four tab-separated fields with none
empty, is refused the same way (#1827). `tm` prints why after `cockpit:`. A `layout pinned` that
gives no answer within its bound, `TUI_LOCK_BOUND` (4 s), shows `cockpit: layouts aren't saved now,
their folder doesn't answer. Later: tm -r restores` ([Installing](install.md) says more, #2666).

Creating `foo` from the sessions picker starts it in `~/foo` when that holds a
`.git` (a repo or a linked worktree). The name as typed is looked up, so
`my.repo` finds `~/my.repo` while the session is called `my_repo`. A name with a
`/`, `..`, a leading `-` or a control character never matches. Otherwise the
session starts in the pane's work folder, the one the board shows for it (#1805): the pane the
key was pressed in, else the pane `tm` runs in, never a session's active pane (#1885). With
neither, as in a popup a binding of your own opens without `TM_PANE`, it starts in `tm`'s own
folder.
When the folder for a new session is gone or can't be entered, `tm` makes no session
and says why (#1796). It does the same when the pane it takes the folder from is gone, or
dead with no folder of its own (no `@cockpit_dir`), or tmux fails to read it (#1810). It
still opens a session that is there, whatever the folder.
`tm` makes a new session from `/`, so a tmux server that `tm` starts runs in `/`. In
tmux 3.8, when the folder a server runs in has been deleted, every later pane starts
in that folder, whatever `-c` says. `/` is always there, so a server that `tm`
starts does not have this bug (#1796). A server started another way can still have
it, and a plain shell then still starts in the wrong folder ("What the folder check
can't see" in [The plan of a restore](#the-plan-of-a-restore) below).
A tmux server copies the environment that starts it into its global environment, which every
pane of every later session takes (tmux(1), "GLOBAL AND SESSION ENVIRONMENT"). So the call that
can start one, a new session or the restore's placeholder, leaves out the variables Claude Code
sets for one session's subprocesses ([env-vars](https://code.claude.com/docs/en/env-vars)):
`CLAUDECODE`, `CLAUDE_CODE_CHILD_SESSION`, `CLAUDE_CODE_MESSAGING_SOCKET`,
`CLAUDE_CODE_MESSAGING_TOKEN`, `CLAUDE_CODE_SESSION_ID`, `CLAUDE_PID` and `CLAUDE_EFFORT`
(#1791). A `tm` run from a Claude Code shell, or from an IDE terminal that sets `CLAUDECODE`,
would otherwise hand that one session's values, its messaging token among them, to every pane
of the server. A launch of `cockpit-tui` whose verb can start a Claude Code process goes without
them too, so that process gets no one session's values (#2096, #2108). The board and prefix i's
info popup can run `claude agents --json`, the panel runs `claude -p`, and `tm`'s accounts
picker runs `claude auth status`. Every other launch, `tm`'s sessions and saves pickers and its
`accounts start` and `accounts add` among them, starts none and leaves the variables as it finds
them. `accounts start` and `add` only open a window, which takes the server's environment. One
function holds the list: `claude_unset_session` in `scripts/lib/claudeenv.sh`. Your own
variables, such as `CLAUDE_CONFIG_DIR`, still reach each of them.

A `cockpit-tui` built before the plugin gained a screen exits 2 with `unknown
screen sessions` (#276). `tm` then says "cockpit-tui is too old" and names `make tui` alone: `tm` refuses a board below `TUI_MIN` before any
verb, and tui-fetch keeps one that meets it (#1987). Exit 2 without that line
keeps the plain "exited 2".

## The sessions picker

<!-- sessions view (#245) -->

`cockpit-tui sessions [--needs] [--current $N]` is `tm`'s picker (#228, decision
6), built on `pick`. One `list-panes -a` read gives every session with its
windows. A fetch thread repeats it about every 2 s, so the glyphs move while the
list is open. A listing tmux's format time limit cut is read again, up to three times. With no
list at the start, as tmux failed it or cut it at each read, the picker exits 2 with
`cockpit-tui: sessions: <why>`. A refresh with no list keeps the one on screen (#2718).

```
 Find: ▏
 5 sessions · !1 ✕1 ●1
▎1 ! api                   1 agent    45s │ api · 2 windows
 2 ✕ ops                   1 agent     5s │  0 ! claude (current) waiting for you
 3 ● web                   1 agent  ◉  1m │       Run rm -rf build/ before the
 4   docs                  —           4m │       tests?
 5 ✓ cockpit (here)        1 agent        │  1   shell no agent
 Enter open  ^X kill  F2 rename  ↑↓ move  F1 keys  esc close            1 of 5
```

Each row is the session's number ([status-bar.md](status-bar.md#session-numbers)), the worst agent state over the session's panes (`!` waiting for
you, `✕` failed, a green `●` works, a yellow circle when something still runs after the turn, `✓` done, `·` idle, blank for no agent), the name,
agent and window counts, `◉` when another client is attached, and the time since
the session was last used, in its largest unit (`45s`, `4m`, `1h`, `2d`). Each column after the name is as wide as its longest text, and the names have the rest.
The windows stand only where they cut no name, and the agents where a name has 10 cells. A pane is an agent when its command's basename is in `@cockpit_agents_glob`
(`./claude` is `claude`, #840), the test `agent-state` uses, so a stale `@panestate` on a
shell is not believed. A pane whose claude waits for an answer behind a shell or a pager counts as an
agent too (#3036).

**Order.** Waiting first, then failed, then the most recently used. The session
`--current` names goes last and is marked `(here)`. The order is read once and
frozen: a refresh updates states and ages, keeps every session where it was, drops
the ones that went and appends new ones, so the cursor keeps its
session. `--needs` shows only the waiting and the failed, falling back to every
session (`nothing is waiting for you`) when there are none. It takes no new sessions on
refresh. `--current` must be `^[$][0-9]+$`.

The preview (when the screen is 60 columns or wider) lists the windows with their
state, and wraps the question a waiting window asks. Narrower screens have no
preview.

| key | does |
|-----|------|
| letters, `⌫` `^U` | filter by name (a substring, case-insensitive) |
| `1`-`9` | open the session with that number, only while the filter is empty. A number that no session in the list has moves nothing, and the picker says so |
| `Enter` | open the selected session. With nothing matching, create the typed name |
| `alt-Enter` | create the typed name even when a row matches |
| `^X` | ask before a kill, in the list's place. The title asks, `Kill session api?  2 windows`, and under it stands what closes: `4 agents close, ! 1 waiting for you, ● 1 is running`, then what is lost, in the warning colour. `It is open on another terminal.` when it is. It counts the agents stopped or in the background behind another program too: `2 agents close, 1 is stopped`. A window that another session has too, by a session group or a link, stays open there, so neither it nor its agents are counted: `No agent closes.` and `2 windows stay open in another session.` (#3050). When a pane's processes cannot be read, or tmux gives no list, it says `It may hold other agents, cockpit cannot tell.` Under it are two rows, `No, go back`, which is lit, and `Kill api`. `y` kills, as `↓` and `Enter` do. `n`, `esc` and `Enter` on the first row go back. `q` closes the picker, `?` shows the keys, and every other key does nothing. The yes reads again, and asks once more if the agents changed, or a window opened, closed or came to be shared. Otherwise it kills. To a question that could not tell, it is a yes only when the second read cannot tell either. When one read can tell and the other cannot, whichever came first, it asks again. While it reads, it says `Checking what runs in it ...` and takes no yes. Where the question does not fit, it says so and takes no yes. A window too small for the list keeps the session too. Your own session refuses |
| `F2` | rename: the search line becomes `New name: ` with the old name; `Enter` confirms, `esc` goes back |
| click | select. Click the selected row again to open it (two taps, so a stray one never does) |
| `F1`, `esc` `^C` | the keys, close |

**The action contract.** The binary mutates nothing. It writes one line,
`<verb> <target>`, to `$COCKPIT_ACTION`, the target a tmux id (`$N`, checked
against `^[$][0-9]+$` by the caller, never a name) or `-`:

| line | side files | caller does |
|------|-----------|-------------|
| `switch $N` | none | `switch-client` / `attach-session` |
| `new-session -` | `.text`: the new name, already cleaned | create it in the pane's work folder, then open it. With that folder gone, or one that can't be entered, create none and say why (#1796) |
| `kill-session $N` | `.expect`: the name that was shown | kill `$N` if its live name is still `.expect` |
| `rename-session $N` | `.text`: the new name; `.expect`: the old name | rename `$N` if its live name is still `.expect` |

Free-form text never rides on the action line. `.text` and `.expect` are one line,
mode 0600, created new with `O_NOFOLLOW` and written before the action line, like
the panel's files. With `COCKPIT_ACTION` unset only `switch` has anywhere to go
(its line is printed on stdout) and `^X`, `F2` and creating say
`✕ ... needs COCKPIT_ACTION` instead of doing anything: one contract, so a name
never has to be split out of a stdout line. Exit 0 with an action written, 1 for a
cancel (nothing written), 2 for a bad argument, no terminal or tmux, 3 when the
action could not be written.

`scripts/tm` re-checks all of it before it acts: the id against the pattern, the
name against `tmux display-message -p -t $N '#{session_name}'`, and refuses with a note (on stderr
after a `✕`, and on the client's status line when in a popup) if the session is closed, was renamed
between the print and the act (`that session has another name now: x. Open the list again`), or is the one `tm` runs in. A kill or a
rename that goes through puts the picker back, in the same popup. `@cockpit_icons
ascii` reaches the picker as `COCKPIT_GLYPHS=ascii`; `nerd` draws the default
there.

## Layout saves

`cockpit-tui layout save` writes the tmux layout to
`$XDG_STATE_HOME/tmux-cockpit/layouts/<ms>-<trigger>.json`, else under `~/.local/state`: 0600 in
a 0700 folder of the user's own (`store::own_leaf`), the name the save's time in milliseconds,
so names sort by time, and its trigger: `manual` for a save by hand, `event`, `exit` and `timer`
for the automatic saves below. `cockpit-tui layout list` prints one line per save, newest first:
its name, trigger, age and what it holds. `cockpit-tui layout plan <save>` previews what a restore
of that save (a name `layout list` prints, or `latest`) would do on the live server. It changes
nothing. `cockpit-tui layout restore <save>` carries it out. Epic #1691 adds `tm` and the menus
on top.

- **The last save's record.** Each save, `layout save`, `layout save --auto` and the saves
  picker's `s`, leaves what came of it in the server option `@cockpit_layout_last`, whether it
  saved, found the newest save the same, skipped, was cut or failed:
  `<seconds since 1970>\t<trigger>\t<outcome>`, the outcome `saved <name>`, `same as <name>`,
  `skipped: <why>` (an automatic save alone, below), `cut: <why>`, a save whose pane listing tmux
  cut at each read ("One read" below), or `failed: <why>`, the save's refusal, which is one line.
  A save whose prune kept every save from before the start ("What is kept" below)
  records `saved <name>; the saves from before the start are kept: <why>`. The time is the record's own, taken after the save. It is written while the save
  still holds the saves folder's lock, so of two saves at once the later record is the later
  save's. It is written through `data::tmux_write_said`, the one write path, so under
  `COCKPIT_READONLY` it is not kept. When tmux does not take it, the save's line, refusal and
  exit code stay as they are, and a save by hand says on stderr in one line that the record
  was not kept, with tmux's words, escaped as a refusal's are. When tmux does not answer it in
  2 s, the line says that in place of "not kept", as tmux may still keep it (#2695).
  `cockpit-tui layout last` prints
  the record as one line, `<age> ago (<trigger>): <outcome>`, the age as `layout list` gives it,
  and nothing while the option is unset. The option can be set by hand, so the trigger and the
  outcome are escaped as tmux's words in a refusal are. It refuses a value that is not three
  tab-split fields with the time in digits, naming the value, and a tmux it cannot read: `no tmux
  server running` when none runs. Its read of the option ends in `\037` and the server's pid,
  so a read tmux's format time limit cut, which comes back empty or short, is read again, up to
  three times, and never passes for no record (#2747). Cut at each read, it refuses with `tmux
  cut the read of @cockpit_layout_last three times`. The doctor's `layout-save` row prints
  that line (docs/install.md).

- **The automatic saves.** `cockpit-tui layout save --auto event` is the save cockpit.tmux
  runs from its `[10]` hooks on `window-linked`, `pane-moved` and `after-split-window`, and cockpit-tui's
  hook when it saves a new session id, `hook session` for `agent-state session` and
  `hook sub-reconcile` for its `Stop` alike, or when `hook session` sees a launch of
  claude under the id the pane holds (#2077), so the session is in a save a second
  later (docs/reference/states.md "Session identity"). `--auto exit` is the one from its `[10]`
  hooks on a pane or window that went away: `pane-exited`, `after-kill-pane` (as the menu's Kill
  pane fires no `pane-exited`)
  and `window-unlinked`. Each of them runs a bump, the server option `@cockpit_layout_bump` or
  `@cockpit_layout_bump_exit`, with `run-shell -C '#{@cockpit_layout_bump}'` or `_exit`'s. The
  two are alike but for their save's trigger. A bump adds one to the server option
  `@cockpit_layout_seq`, which both share, and a delayed `run-shell -b -d 1` runs the save only
  when no later bump moved it again, so a burst of changes makes one save, a second after the
  last, by the last one's trigger: a session that closes pane by pane saves as `exit`. So does a
  moved window: tmux links it into its new place first (`window-linked`) and unlinks it from the
  old one after (`window-unlinked`). That save holds every pane still, so `layout pinned` keeps
  it ("What is kept" below). The load sets both options only when the
  binary meets `TUI_MIN` (`tui_check`, #1899), and unsets them otherwise: an older binary would
  print its usage and exit 2 in a client on every exit. The hooks stay set either way. With the
  options unset they run nothing. An automatic
  save writes no save in two cases, and records `skipped: <why>`:
  - before the restore decision (`@cockpit_restore_decided`, "The restore decision" in
    [tm and layout saves](#tm-and-layout-saves)): `skipped: the restore is not decided yet`.
    A save of a server that is still empty must not become the newest one. It reads the option
    in the same `display-message` as the server's start;
  - while another layout command holds the saves folder past the wait, as a restore does from
    its plan to its last step: `skipped: another layout command held <folder> for 2 s`.

  It runs from `run-shell -b`, which shows a client whatever it prints and any exit but 0, so
  it prints nothing on stdout or stderr and exits 0 whatever came of it, a record tmux did not
  take included. The record and the doctor's `layout-save` row tell what came of it. This save
  logs nothing: tmux's `run-shell -b` gives it no `COCKPIT_LOG`, so it has no log to write to.
  The timed saves below do log a refused save. A usage error still exits 2.

- **The timed saves.** `cockpit-tui layout save --auto timer` is the save the default
  poller runs every `@cockpit_layout_interval` minutes (a dir poller, which comes and goes,
  runs none). As it starts and first in each tick, the poller reads `@cockpit_bg_poll`,
  `@cockpit_layout_interval`, `@cockpit_layout_last` and tmux's own clock (`%s`) in one
  `display-message`, so the record's time and now are on one clock. The save is due when the
  interval is not `off` and the record's time is at least that many minutes old, or there is no
  record. A record `layout last` refuses, such as one of newlines alone, or one whose time is
  not a number or is past 2^64 - 1, is no save: the doctor's row warns about it, and it stays
  until a save by hand or an event writes a good one. A time with a leading zero is decimal, as
  `layout last` reads it, and one of zeros alone is 0. A time of more than 18 digits without
  its leading zeros is never due: `layout last` reads it as in the future up to 2^64 - 1, and
  refuses it past that (#1875). The save records what came of it, a skip or a failure too, so
  the next one comes a whole interval later. A `cut:` record is the exception: the next timed
  save comes a minute after it, as the cut came from a stall, not from the layout (#2718). A
  server read cut three times is not that exception. It is recorded as `failed:`, so the next
  timed save waits the whole interval. The failure's words name the server read, and `cut:`
  names the pane listing alone. That is kept small on purpose (#2747). With
  the interval `off`, the next event save is the next try.
  The poller runs it by `COCKPIT_TUI_BIN`, which
  its start exports to it, never by its own file: a `make tui` moves a new board over that
  file, and a poller started before it then reads its own path as `<path> (deleted)`. When
  `COCKPIT_TUI_BIN` is unset or empty, or the board cannot be started, the poller writes the
  record itself, `failed: cannot run the timed layout save: <why>`, under the saves folder's
  lock, as a save writes its record (#2422). When the saves folder cannot be made or is not a
  private folder, another layout command holds its lock past the wait, or the folder's open or
  flock fails, the record is still written, as a save's is, and names that fault after `; `
  (#2455). When tmux does not answer that record in 2 s, the poller's stderr line says so in place
  of "not kept", as tmux may still keep it (#2695).
  `@cockpit_layout_interval` is minutes, 15 when unset, from 1 to 999999, leading zeros
  allowed, and `off` turns the timer off. Any other value runs no timed save, and the doctor's
  `layout-save` row warns, even before any save exists, with
  `@cockpit_layout_interval is '<value>': minutes from 1 to 999999, or off`. The one rule is
  `layout::every` in the binary (#2255). The poller runs it in-process, and the doctor asks
  `cockpit-tui layout every <value>`, which prints the seconds between saves or `off`, and
  refuses any other value with those words. A board that gives no answer to it within
  `TUI_BOUND` (2 s) gets a warn row that names it and the bound. The timer runs only in the
  poller: with `@cockpit_bg_poll off` only the event and exit saves run, as with
  `@cockpit_layout_interval off`, and the doctor's row says so.

- **What a save keeps.** Each session's windows in tmux's order, with their name, whether
  tmux names it (`auto_name`, from `#{automatic-rename}`: `false` after
  `rename-window` or `new-window -n`, with `automatic-rename` off, or when a program set the
  name with `\ek...\e\\` while `allow-rename` is on) and `#{window_layout}`, and each
  pane's index, folder, `@cockpit_role` (cleaned as the board shows it), whether an agent set it (`role_agent`, #3064),
  its description (`desc`, #3064), neither of the two when cockpit gave it (#3112),
  the numbers it named (`numbers`, #3439),
  and what it runs,
  by the panel's window kind (`panel::capture::window_kind`):
  - Claude Code by the shared rule (#1359), with its `@cockpit_session` when that is a
    session id, else `null`, and its account as `config`: the config dir the hooks saw in
    `@cockpit_cfg`, `""` for Claude Code's default dir. The save keeps the dir the pane's
    hooks recorded for its session when the pane holds a session id and they did not mark the
    dir `@cockpit_cfg_unseen` `1` or `bad`, as they do for a dir with a control character
    (docs/reference/states.md). Otherwise `config` is `null` (`data::session_cfg`, #2003).
    `@panestate` is not the test: the hooks unset it for `off` (SessionStart,
    SessionEnd, idle_prompt), `interrupted` and `input-ended`, while the dir stays the
    session's. An unknown account is never saved as the default. Its `run` is
    `{"claude": {"session", "config", "dir", "args", "args_fault", "left_out"}}`. `dir` is
    `@cockpit_resume_dir`, the folder the session started in, which `agent-state session`
    writes with a new id and at each launch of claude, `startup` or `resume` (#2077), and `null`
    when the pane has none: a restore resumes the session there, not in the pane's folder,
    which follows the shell and Claude's own `cd`. `args` is
    the flags a restore passes again, as typed, but with a flag written again before each value
    after its first ("Passed again" below). `args_fault` is why it cannot pass them. Exactly one
    of the two is set, and the other is `null`. `left_out` has the notes on what `args` leave
    out, and is `[]` with an `args_fault`. All three come from the argv of the job in the
    pane's foreground (for a claude behind a wrapper, that claude's, below), read from /proc as
    for ssh, when that job is Claude Code. Its name in
    `/proc/<pid>/comm` decides that, by Claude Code's own rule (`agentid::claude_cmd`, #1359).
    Another agent's argv is never read as Claude Code's, even when the agent list names it. The
    argv is read before and after the name, and both reads must be the same. In every other
    case `args_fault` is `its flags could not be read`: there is no /proc, the job is not Claude
    Code (a claude ended and its shell is back), the argv changed between the reads, or it has
    no first word, has an empty first or second one, is not UTF-8, or is 1 MiB or longer. A title
    written over the argv leaves NULs after it, which read as empty words. A claude started
    with an empty first argument reads the same, so its pane fails too. An empty word later on
    is kept, as in `--tools ""`.
    With two claudes in one shell and the older one back in front, the pane's session is the newer
    one's until the older one's next prompt (#2974). The save tells it by `@cockpit_claude_pid`, which
    names no claude, or one that ended, or one in another process group than the one whose argv this
    is. A claude in a sandbox has no process there to compare, so its session is kept until it ends
    or a claude outside any sandbox is in front (#3009). An argv that resumes that session is its own.
    Then `session` is `null` and
    `args_fault` is `the claude in it was not the one its hooks last named, whose session the pane
    held, so its conversation is not known`. A pane that holds no session id has none of another
    agent's: its flags are kept, and a restore says `no session id saved`. Save a layout again when a save from before #2974 had
    two agents in one shell: it may join one claude's flags to the other one's session.
  - Claude Code behind a wrapper (#2169). tmux names a pane by its foreground job, so a script
    that runs claude names its pane by its interpreter, `sh`. When the board calls such a pane
    an agent's and the agent in its process tree (`data::tree_claude`) is Claude Code by its name
    in `/proc/<pid>/comm`, the save keeps the pane as Claude Code's, with that process's argv as
    above and the pane's session. An agent that another one runs is not the pane's, so a codex that
    runs a claude is saved as a shell. Of agents side by side in one shell, the others stopped with
    ^Z, the pane's is the one with the terminal's foreground process group in its tree (#2969), so a
    codex in front of a stopped claude is saved as a shell too. With none in front, as with a
    shell in front of two, it is the first in the order of the board's agent test. When cockpit cannot
    tell which is in front, the pane is kept as Claude Code's with the `args_fault`
    `its wrapper could not be read: <why>`, so a restore says it. A
    restore resumes the claude with `claude --resume` and does not run the wrapper again. So
    `left_out` also says `its wrapper <name>`, the foreground job's own name in
    `/proc/<pid>/comm`, which for a script is its file name. When the wrapper gave the claude
    variables that its own environment does not hold, or holds with another value, it says
    `the env <names>` too, sorted. It holds names only, never a value, as one can hold a token.
    The names leave out `_`, `SHLVL`, `PWD` and `OLDPWD`, which a shell sets for each child
    itself, and `TERM`, which tmux sets in each new pane from `default-terminal`, so a resumed
    claude gets its own. Both environments are read from `/proc/<pid>/environ`, which holds
    the environment each process was started with, so a variable that either one changed later
    is not seen. A wrapper whose name or environment cannot be read gives the `args_fault`
    `its wrapper could not be read: <why>`. The note leaves out `CLAUDE_CONFIG_DIR` when the
    save holds a `config`, as a restore sets it again from that. `left_out` says `its sandbox`, with or
    without a wrapper, when the claude runs in other namespaces than the tmux server, where a restore
    starts it (#3037).
  - Claude Code that tmux names claude, as one that an alias, a shell function or
    `env VAR=x claude` starts in the pane's shell (#2512), gets the same `the env <names>`
    note on the variables its environment holds and the shell's does not, or holds with another
    value, both as started, with the same names left out. A restore runs `claude --resume`
    with tmux's environment, so it goes without each one. When claude is the pane's own
    process, as after `exec claude` or `new-window claude`, there is no shell to compare with
    and no note, though a variable that `exec env VAR=x claude` set is lost too. A shell whose
    environment cannot be read gives the `args_fault` `its shell could not be read: <why>`.
    A variable that must survive a restore goes in the `env` of the `settings.json` in the
    account's config folder, `CLAUDE_CONFIG_DIR` or else `~/.claude`: "To keep the
    home-directory files somewhere else, set `CLAUDE_CONFIG_DIR`; Claude Code then stores your
    settings, session history, and plugins there instead"
    (<https://code.claude.com/docs/en/settings>), and "Add variables under the `env` key in a
    `settings.json` file, creating the file if it doesn't exist. Claude Code reads them directly
    from the file, so they take effect no matter how `claude` was launched"
    (<https://code.claude.com/docs/en/env-vars#set-variables-in-settings-files>).
  - ssh, with the argv of the job in the pane's foreground, read from /proc (`null` where there
    is no /proc). Of the panel's ssh-like commands (`panel::capture::SSH_LIKE`) ssh alone: the
    epic restores ssh panes by their argv and leaves other programs out, and mosh's
    `mosh-client` takes its key from `MOSH_KEY`, not its argv;
  - anything else `null`, a shell to a restore.

  No pane contents, and of the environment only the names in a wrapper's note. Cockpit's own
  panes, such as its popups, are left out, by the first field of the listing's rows, not a `-f` filter (#1248,
  #2718).
- **One rule for every flag.** A resume by id restores the conversation, the model and the
  permission mode, but not every launch flag. Two of the cases where it does not restore the
  mode could give the session more access ("Known limits of the flags" below). Claude Code's
  docs do not say which flags are safe to leave out. So a restore passes some flags again, drops
  a short list, and fails the pane for any other. `layout::pass_again` reads the flags, for the
  save and again for the restore, and `layout::flag_rule` has each flag in one group. A word
  that starts with `-` and is longer than one character is a flag (`layout::is_flag`). A bare
  `--` ends the flags. A `--flag=value` is one word with one value.
  - **Passed again**, in `args`, in order: the flags Claude Code lists under "Flags to pass
    again when you resume" (<https://code.claude.com/docs/en/sessions.md>). `--mcp-config`,
    `--add-dir`, `--tools`, `--allowedTools`, `--allowed-tools`, `--disallowedTools` and
    `--disallowed-tools` take each word after them up to the next flag. Claude Code reads them
    the same way. Its parser takes the first word as a value whatever it is. After that it ends
    the list at a word longer than one character that starts with `-`, `--` too. A
    `--flag=value` takes no other word. So it reads a `-` alone as one of the values, and that
    fails the pane (below). The CLI reference shows the value of `--tools` as one word, its
    names joined by commas, and does not say that it takes no more
    (<https://code.claude.com/docs/en/cli-reference.md>). `--plugin-dir`, `--settings` and
    `--fallback-model` take one word. When a flag that takes many words has two or more values
    after it, `args` has the flag again before each value after the first, spelled as typed. So
    `--allowed-tools Edit Bash` is saved as `--allowed-tools Edit --allowed-tools Bash`. A
    restore has no prompt, and Claude Code stops a launch that has none when a later value of
    `--tools`, `--allowedTools` or `--allowed-tools` reads as a prompt. A repeated flag adds to
    the values before it, so Claude Code gets the same list. This was read in Claude Code 2.1.334,
    not tested (#1973, #1980).
  - **Dropped with no note**: `--model`, `--permission-mode`, `--session-id`, `--name` and `-n`,
    each with one value. `--resume`, `-r` and `--from-pr`, whose value is optional. Nobody has
    verified that for `--from-pr`: the CLI reference shows it with a value and does not say
    whether it needs one (<https://code.claude.com/docs/en/cli-reference.md>). `--print`, `-p`,
    `--continue`, `-c`, `--fork-session` and `--teleport`, with no value. Claude Code restores
    the model and the permission mode itself, so a launch value would undo a `/model` or
    Shift+Tab change. Two of the cases where it does not restore the mode could give the session
    more access ("Known limits of the flags" below).
  - **Dropped with a note**, the flag's own name, once each: `--effort`, `--autocompact`,
    `--debug-file` and `--teammate-mode`, each with one value. `--debug`, whose value comes
    only as `--debug=x`. `--verbose`, `--ide` and `--ax-screen-reader`, with no value.
  - **The bypass flags**, dropped with a note: `--dangerously-skip-permissions` and
    `--permission-mode bypassPermissions` give `bypassPermissions` once, and
    `--allow-dangerously-skip-permissions` gives its own name once. They do not fail the pane.
  - **Any other flag fails the pane**, for a reason below. That includes `--restricted`,
    `--safe-mode`, `--bare`, `--disable-slash-commands`, `--chrome`, `--no-chrome`, `--agent`,
    `--agents`, the system prompt flags, `--worktree`, `--plugin-url`, `--strict-mcp-config`,
    `--setting-sources`, and each new flag. It also includes short flags joined to each other
    or to a value, such as `-pc`, `-nx` or `-n=x`, and a `=value` on a flag that takes none.
    On a bypass flag that is no fault.
  - **A value** goes with its flag. A dropped flag with one value takes the next word too, so
    that word is never read as a flag. After a flag whose value is optional, the next word is
    left as an ordinary one. Every word that is no flag and no flag's value is dropped with no
    note, as it can be a prompt. Dropped values and words are never saved or shown.
  - **JSON typed as a value** of `--mcp-config` or `--settings`, a value that starts with `{`
    after any spaces (`layout::inline_json`), is kept as typed, in its place, as any other value
    is, and a restore passes it again there (#2008). Claude Code takes the value of either flag as
    a file or as JSON (<https://code.claude.com/docs/en/cli-reference.md>), and merges the configs
    of `--mcp-config` in order, the later one winning for a server name that two of them have.
    So the restored session gets the configs the live one had, in the same order. This was read
    in Claude Code 2.1.334, not tested. Such a value is no path: it is not checked for one, and
    nothing is looked up for it. A restore tests the mode that `--settings` JSON sets as it tests
    a settings file's ("The flags of a conversation to resume" below). The JSON can hold a token,
    so no output shows it. The plan's and the restore's lines show it as `{...}`, or
    `--settings={...}` for a `=value`, and no reason or note holds it. A value of `--add-dir`
    or `--plugin-dir` that starts with `{` is a relative path, as before.
- **Flags that fail their pane.** In these cases the save keeps none of the pane's flags and no
  notes: a restore could not be sure to pass each one as the session had it, or could give
  Claude Code more access. `args_fault` is the reason, and the restore fails the pane with it.
  The parser stops at the first one it finds, so nothing after it is read. Here `<flag>` is the
  flag, and "the docs" are Claude Code's.
  - `a restore cannot pass <flag> again`: a flag in none of the groups that are passed again
    or dropped. `<flag>` is the flag without its `=value`. It is shown only if it is one or
    two dashes, then an ASCII letter, then only ASCII letters, digits and dashes.
  - `a restore does not know one of its flags`: any other such word. It can be a prompt, such
    as `- fix the login bug`, so the reason has none of its text.
  - `a value of <flag> is no tool name or rule`, for `--tools`, `--allowedTools` and
    `--disallowedTools`, in both spellings. A value is names or rules joined by commas, such as
    `Edit` or `Bash(git log *)`. It has no space outside parentheses, its parentheses
    balance, and it has no control character. A name has ASCII letters, digits, `_`, `-` and
    `*`. It starts with a capital letter, as each built-in tool but `propose_skills` does
    (<https://code.claude.com/docs/en/tools-reference.md>), or has a `_`, as each MCP tool
    (`mcp__…`) does, or is `*` (<https://code.claude.com/docs/en/permissions.md>). `--tools`
    also takes `default` and the empty value, which turns its tools off
    (<https://code.claude.com/docs/en/cli-reference.md>).
  - A `-` alone after a value of a flag that takes many words is one more value. So it fails
    as `a value of <flag> is no tool name or rule`, or as
    `a later value of <flag>: not an absolute path`. Claude Code reads it and the words after
    it as values too (above), and these can hold a deny rule.
  - `<flag> <path>: not an absolute path`, for the first value of `--add-dir`, `--mcp-config`,
    `--plugin-dir` or `--settings`: the docs do not say which folder a relative path starts
    from.
  - `a later value of <flag>: not an absolute path`, `: no folder there` for `--add-dir` or
    `: no file there` for `--mcp-config`. A prompt typed after a flag's values reads as one
    more value, and `/review` looks like a path. So a later value is kept only when its folder
    or file is there as the save is made. The reason never has the value.
  - `<flag> has no value, or one that starts with -`, for a flag whose value is not optional,
    passed again or dropped. `<flag> has an empty value`, for a path or a model that is passed
    again. Claude Code's parser takes the next word as the value of such a flag whatever it is,
    an empty word too, and stops with an "argument missing" error when there is no next word.
    This was read in Claude Code 2.1.334, not tested (#1980). The board still refuses these. To
    the board a word longer than one character that starts with `-` is a flag, so past it the
    board would read the words differently from Claude Code. A `-` alone is a value to both, and
    it is no path, tool rule or model that the board can check. An empty value is no path or
    model that it can check either. And Claude Code does not start with a flag that has no value.
  - `its flags could not be read`, as above.
- **Prompt text that a save can still hold.** A prompt after the values of any tool flag is
  kept when it reads as a tool name or a rule, such as `Continue`, `fix_it` or
  `Fix(the login bug)`. Claude Code reads such a word as a value too. After the values of
  `--add-dir` or `--mcp-config` it is kept when it is the absolute path of a folder or a file
  that is there. The first value of a path flag and the value of `--fallback-model` count as
  values whatever they say, and are saved, in `args` or in the reason. A value of `--mcp-config`
  or `--settings` that starts with `{`, after any spaces, is JSON, first or later, and is kept in
  `args`. So is a prompt that starts so after the values of `--mcp-config`. A prompt
  with no spaces can read as a flag's name, such as `--fix-the-login-bug` or `-fix`, and is then
  shown in the reason. What comes after a flag that is not listed is never read, so its value is
  not saved, whatever it says.
- **What a save cannot tell.** A Claude Code that replaced its argv with a title, with no NULs
  after it, is saved as one started with no flags. A live one keeps its flags there (checked
  2026-11-30, #1691). The session id and the argv are read one after the other. If a new
  Claude Code starts in between, its flags are saved with the old session's id, so a restore
  could give that session flags that are not its own.
- **Known limits of the flags.** None of these was tested with real Claude Code.
  - A restore never passes `--permission-mode`. Of the cases where a resume does not restore the
    mode (<https://code.claude.com/docs/en/sessions.md>, "Permission mode on resume"), two could
    give the session more access than the live one had. One is a pane in Manual mode when the
    user's settings set a `defaultMode`: the session resumes in that mode. The other is plan
    mode when a deny rule removes `ExitPlanMode`, as `--disallowedTools ExitPlanMode` does, or
    when `permissions.denyInsteadOfPrompting` is on: the session starts in the mode a new one
    would.
  - A relative path inside a tool rule, such as `Edit(./x/**)`, is passed again as written.
    Claude Code reads such a path from a folder
    (<https://code.claude.com/docs/en/permissions.md>), and it may be another folder than the
    one the live session read it from.
  - A token typed in JSON of `--mcp-config` or `--settings` is kept in each save that holds the
    pane until a prune removes that save. A prune keeps the newest `@cockpit_layout_keep` saves,
    50 when unset, however old they are, and never removes the save `layout pinned` names or the
    one just before it ("What is kept" below). So no time limit applies. No layout command
    removes a save the user names, so the user deletes its file, `<ms>-<trigger>.json` in the
    layouts folder (above), the name `layout list` prints. A
    save is 0600 in a 0700 folder, the mode Claude Code gives `~/.claude.json`: Claude Code
    2.1.334 writes it with `mode:384`, near byte 344543242 (read as text, not run). A restore
    passes the JSON in the command that starts the pane, and tmux keeps each command it runs in
    its message log (`show-messages`) and as the pane's `#{pane_start_command}`. Both stay in
    the tmux server's memory, which only the owner of its socket can read, and `message-limit`
    (1000 by default in tmux 3.8) rolls the log over (#2008).
  - tmux's client refuses a command whose words pass 16 KB (`MAX_IMSGSIZE`, 16384 bytes, in its
    `client.c`). So JSON that pushes the command that starts a pane past that fails the pane
    with `tmux: command too long`, and the restore goes on. When that pane is the first of its
    window, tmux makes no window, so the other panes of that window fail with the same words.
- **One read.** The board's own `list-panes -a` format, which carries `pane_index` and
  `window_layout` as its fields `Field::PaneIndex` and `Field::Layout` for it, and as
  `Field::PathOdd` whether the folder holds a newline, a tab or `\037`. The board's field
  turns those into spaces, so such a folder is saved as `null`, never as the spaced copy. A
  folder tmux could not read, which it prints as nothing, as for a dead pane, is saved as
  `null` too (#2689), and a restore starts such a pane in your home folder. Its
  `Field::AutoRename` is `#{automatic-rename}`, which tmux prints as `1` or `0`. A row with
  anything else there is left out. `Field::ResumeDir` is `@cockpit_resume_dir`, its newlines,
  tabs and `\037`s turned into spaces as in `Field::Cfg`.
  A read of the agent list (`@cockpit_agents_glob`) that fails refuses the save, and so does
  a list that is empty, as on a server where cockpit.tmux never ran (#2066): without it a
  claude with no `@panestate` would be saved as a shell. The empty list's refusal names the
  fix, loading the plugin in the tmux config. A row that does not parse is left out, and the
  line says how many panes were. Every field that can hold a newline, a tab or a `\037` turns
  it into a space, as a pane option keeps the value it was set to. A row split at a newline
  would read as cut at each read for as long as its pane lives (#2718). A row without its end,
  `\037` and the server's pid, was cut by tmux's 100 ms format time limit, and the listing is
  read again, up to three times (`data::slot_listing`, #2718). A save whose
  listing was cut at each read writes no save. It says `tmux cut the pane listing three times;
  no save written` and records it as `cut:`. An automatic save prints nothing. A timed save
  writes that line to the log too. An event save has no log ("The automatic saves" above).
- **No twin saves.** A save identical to the newest is not written: the line says `same as
  <name>`. A newest save that cannot be read is named in the line, and the new one written.
- **One save at a time.** A save holds an exclusive `flock` on the folder while it reads tmux
  and the newest save, writes and prunes, so of two saves at once the later reads the newer
  layout. The list holds a shared one. Each waits up to 2 s for another save
  (`store::hold`), then gives up and says so.
- **What is kept.** The newest `@cockpit_layout_keep` saves, 50 when unset. The count is read
  in the one `display-message` of the server's start and the restore decision, ended by `\037`
  and the server's pid: a cut there would read the count as unset. So a read tmux's format time
  limit cut is read again, up to three times (#2747). Cut at each read, the save fails: it writes
  and removes nothing, says `tmux cut the server read three times`, and records it as
  `failed:`. An automatic save prints nothing, so the record is where that shows: `layout
  last`, and the doctor's `layout-save` row, which warns on a `failed:` record. A timed save
  also writes the line `layout save --auto timer: failed: <why>` in tui.log. An event save has
  no log. Of the older ones,
  a save keeps the newest in each clock hour for 24 h and the newest in each day for 7 days,
  and removes the rest. Ages count from the newest save in the folder. Hours and days
  are UTC's, so a day ends at midnight UTC, not at local midnight. The rules add up, as borg's
  and restic's keep rules do: an hour or a day whose newest save is one of the newest
  `@cockpit_layout_keep` keeps no other. The save `layout pinned` names, and the save just
  before it, are never removed. `layout pinned` names the newest save made before the server
  started (`#{start_time}`), except the exit saves passed over below. So after a crash the saves
  of a half-restored server never push out the last one of the server that crashed.
  As a server or a session goes down, its panes exit one by one, and each exit save holds
  fewer: an `exit` save with fewer panes than the save just before it, counted across every
  session and window, is passed over, and so is a run of them, back to the full one. A save of
  another trigger never is. Were the save just before a pinned exit save removed, the next prune
  would weigh the exit save against an older save, which may hold more panes, and pin that one
  in its place. Only those exit saves and the save before each are read. One that
  cannot be read refuses `layout pinned`, by name. A prune past the kept count then cannot tell
  which save from before the start is the last of the server that crashed, so it keeps every
  one of them, and thins the saves made since the start as ever. The save's line ends
  `; the saves from before the start are kept: <why>`, and so does its record, why in the refusal's
  words. A schema bump leaves every older save unreadable, so on the first server after one
  whose newest save from before its start is an exit save, those saves stay, and its own are
  thinned. `cockpit-tui layout pinned` prints that save's `layout list` line, or nothing when
  every save is from the server's start on. With no server running, or a server with no
  session, every save counts as from before the start: `exit-empty off` keeps a server up once
  its last session closed, and that server's own saves hold the layout that closed. A load from
  the config file, as tpm's run is, comes before the server's first session, and a fresh server
  has made no save of its own, so the answer is the same. On a load with no client on a
  session, `cockpit.tmux` names it to the first client, and with no session `tm` offers it
  ([tm and layout saves](#tm-and-layout-saves)).
  `layout list` and the saves picker list every save, the `exit` ones too.
- **One tmux per save.** tmux 3.8 writes `#{window_layout}` as JSON (`{"V":2,...}`): a save is for
  the tmux that wrote it. The save keeps only the panes it lists in that text: a pane of cockpit's own is
  taken out, floating or tiled, and a tiled one's space goes to the pane beside it. When it was the active pane, the pane active before it is saved as the active one
  (#3062).
- **One schema.** A save holds `schema_version` 4 (1 had no `auto_name`, 2 no `dir`, 3 no
  `args`, `args_fault` or `left_out` in a Claude pane's `run`). A save of another schema
  cannot be read: `layout list` says so on its line, and a save does not take it for the newest
  one's twin. A plan or a restore refuses a save of another shape whole, such as one with both
  `args` and `args_fault` set, or neither.
- **Exit codes.** 0 done; 1 refused, with one line on stderr: no tmux, no pane, no agent list
  or an empty one,
  no state folder, a folder that is no private one, a folder another layout command (a save,
  a list, a plan or a restore) held past the wait,
  a bad `@cockpit_layout_keep`, a `@cockpit_layout_last` of another shape, a server read or a
  read of `@cockpit_layout_last` tmux cut at each of three reads, a clock before 1970,
  a save name taken or an old save that cannot be removed, where the line says the new save
  landed; 2 usage. On a refusal's line, tmux's words, its
  answers for the server's start and for the restore decision, and the value of
  `@cockpit_layout_keep` are escaped as a restore's notes are.
  The name of a save that is not there is escaped as a session name is. Both are under "One line
  for each pane" below.

### The plan of a restore

`layout plan` reads the save under the folder's shared lock, asks tmux with `list-sessions`
whether a server runs, reads every live pane with the save's `list-panes -a`, and asks
`resume::running`, the rule behind `cockpit-tui resume running`, in-process about each
conversation it would start. It prints one line per saved pane, `<session>:<window>.<pane>` then
what a restore does with it, but none for a pane of a window that is there,
unless the pane or its Claude Code is missing, or runs in another window, or runs without a session id, then a line per window added elsewhere, made with fewer panes or
not made, then the counts:

```
s:0.0  restore: shell in /a
s:0.1  restore: claude 0b5e7c1a (/h/.claude-work) --add-dir /d in /b, without bypassPermissions, role "api" held by t:0.0, left off
s:2.0  already running in %7: claude 1c2d3e4f, a shell in /b
s:4.0  fail: folder gone: /c (ssh -p 2222 u@h)
u:1.1  already there, no claude 2d3e4f50 in it
t:3.0  restore: shell in /a
t:4.0  restore: shell in /a
s:4    fails: no pane to restore
t:3    add at 4: index 3 held by "build"
t:4    add at 5: index 4 held by "logs", a window of this save
restore 4 of 8 panes, 1 fail, 3 already there or running
```

- **A server with no session**, as `exit-empty off` keeps once its last session closed, has no
  pane and runs nothing, so the plan is against none (#1893): every saved pane is one a restore
  makes. tmux refuses `list-panes -a` there, with `no current target`. `layout restore` plans
  so too, and makes them, every saved session with `new-session` (#1957).
- **A session** matches by its name. Into a live server a restore only adds: a window that is
  there is not changed, and only the counts have its panes. A saved conversation that no pane
  runs now is named, `no claude <id8> in it`, or `missing: claude <id8>` when the window has no pane
  left for it. One that a pane of another window runs, as after `join-pane`, is
  `already there, claude <id8> runs in %7`. Only a pane whose claude runs that
  session counts, by `data::session_runs` (#2048): a pane's `@cockpit_session` outlives its
  Claude Code, and one that is no session id names no session.
- **A window that is there with fewer panes** has each saved pane compared with a live pane of its
  own (#3337): a claude by its session, then the others by folder and what they run, by folder, and
  last in their order. A saved pane that is left over is `missing: shell in /b`. A line for the
  window says once what to do, `is open, so no pane is added: split it in the folder of a missing
  one`, or `is open at 1, so ...` when its number is not the saved one, and the counts line has how
  many, as in `restored 0 of 3 panes, 2 missing`. The exit code counts none of them as failed. When a pane
  changed its folder since the save, the number is right, but the line can name the pane that is
  still there.
- **A claude whose pane holds no session id yet**, as one a restore started before its
  SessionStart hook ran, runs the conversation its argv resumes, `--resume <id>` or
  `--resume=<id>` (`layout::unmarked`, #2859). So a second restore does not resume it
  again: its window matches as below, and its pane is
  `already there, claude <id8> runs in <pane>`, the live pane's id, such as `%7`. Once the pane
  holds a session id, the argv is not read: after a `/clear` it still names the conversation
  before. The limit: a claude with its hooks off that was moved to another conversation still
  counts as the one its argv names. `-r` is not read: a restore always writes `--resume`, and
  that claude is the one this is about. With `--fork-session` the argv names no conversation, as
  that claude runs a new one.
- **A window named by hand** (`auto_name` false) matches the live window of that name in its
  session, wherever its index is now. Not live, it is added at its saved index, or at the
  first free one above when another window holds it.
- **A window tmux names whose Claude panes saved a session id** matches the live window of its
  session that runs one of those conversations, wherever its index is now: with
  `renumber-windows` on, closing a window moves every later one down (#2453). One of its
  conversations is enough, and the others are named as above. When they run in two live
  windows, which one it is cannot be told: its panes fail, saying so, and no window is made.
- **A window tmux names whose conversations no live window runs** had its Claude Code exit. It
  is the live window at its saved index when no Claude Code runs in that one, and its panes are
  named as above. When another Claude Code runs there, with a session id or none yet,
  that window is another one, and this one is added. So is one whose conversation runs in a live
  window another saved window matched, as a pane joined to it: its Claude Code did not exit.
- **A window tmux names with no saved session id**, as one with no Claude pane or with a Claude
  saved with session `null` or a value that is no session id, matches the live window at its
  index, never one this restore adds.
- **A live window** matches one saved window at most: a name first, then a conversation, then
  an index.
- **A held index** is named in the added window's note, `add at 4: index 3 held by "build"`,
  unless no pane of that window is made: its note is then `fails: no pane to restore`. When the
  holder is a window of the save and not a live one, the note adds `, a window of this save`,
  made or not: the plan takes its index before it checks its panes.
- **Where a pane starts** goes by its fate, which holds the folder (`pane_fate`). A
  conversation resumes in the folder its session started in, the save's `dir`, where
  `claude --resume` finds it. Its pane's `cwd`, which follows a `cd`, is not read. A shell
  standing in for a conversation that runs already, and every other pane, starts in its `cwd`,
  where the pane was.
- **A pane with no folder saved** (`cwd` null, or an empty folder) starts in your home folder,
  the restore's `HOME`, when that is a full path (#2689). This holds for a shell, an ssh pane
  and a shell standing in for a conversation that runs already. The restore always names the
  folder to tmux, so tmux never picks one. The pane's line says so right after the folder,
  before any other note, as in `shell in /h, in your home folder: none was saved`, and the
  counts line ends with how many panes started there, as in `, 2 in your home folder`. A pane
  that fails because that folder is gone or can't be entered says it was your home folder after
  the reason, as in `fail: folder gone: /h, your home folder: none was saved (shell)`. A pane
  that fails for another reason, such as an ssh pane saved with no command, has no such note.
  A conversation to resume does not read `cwd`, so it is not one of them.
- **A conversation saved with no start folder** (`dir` null) takes the one its transcript
  names (#2406). The hooks record that folder only for a new session id or a
  `claude --resume` launch, so a session that ran before the plugin was updated is saved
  without one. The restore finds the transcript by the session's id under its account's
  `projects` folder, the saved `config` or `~/.claude` for an empty one, and reads its records
  up to the first one with a non-empty `cwd`, in the first 8 MB. That `cwd` is the folder. The
  line says `, folder from its transcript` after the folder, as in
  `claude 0b5e7c1a (main) in /w, folder from its transcript`. When a later check fails the
  pane, the note ends its line, after the bracket that names what the pane ran. A saved `dir`
  always wins, and the transcript is not read for it.
- **A Claude pane's flags.** Its line names the ones the restore passes again, the save's
  `args`, after the account, a JSON value as `{...}` (#2008). When it is to be resumed, the
  line also says `without <note> and <note>` for what the save left out of the launch, its
  `left_out`.
- **One line for each pane**, here, in the restore's report, in `last-restore.txt` and in the
  picker, and one for each note on a window, whatever the save holds. Each word of a Claude
  pane's flags and of an ssh pane's argv, and each session name, folder, account and session id,
  is escaped as Rust's `str::escape_debug` does, but for `'`. It is quoted when it is empty, or
  holds a space or a character that is escaped: `"/a b"` is one word, and `--tools ""` can be
  seen. A refusal that names a session of the save shows it so too. An empty account, Claude
  Code's default `~/.claude`, shows as `main`, its name in the accounts list. In the brackets
  after the session id, a saved config dir that reads `main` is quoted, so it cannot look like that
  account there. A reason shows it bare, as in `account gone: main`. A role, a window's name, a
  saved layout, tmux's answer when it names no window or pane, and the names in the line on
  the session to attach to are escaped the same way and always quoted. A
  combining mark that Unicode lists as Grapheme_Extend, such as a separate accent or a Hebrew
  point, is escaped only where it starts the text. Any other mark, such as U+093E, stays as it is.
  In the notes and the reasons, tmux's words included, and in tmux's words after `tmux did not
  list its sessions:`, a control character, a line or paragraph separator (U+2028, U+2029) or a
  character that reorders text is escaped the same way, with no quotes. The save holds all of
  them as they are.
- **Each pane of an added window** is checked for what its fate uses, and the first check that
  fails names why it is not made. Claude Code: `no session id saved`, or the
  `args_fault` when it has one, then whether the
  conversation runs already, which needs only its id. A conversation to resume with no start
  folder saved is checked for its account first, as below, then `no start folder for <id8>:
  no transcript under <config dir>/projects`, `...: its projects folder cannot be read: <why>`,
  `...: its transcript cannot be read: <why>` or `...: its transcript names no folder in its
  first 8 MB` (#2406). Every pane: the folder it starts in, `no folder was saved, and HOME is not
  set to a full path` (no folder saved, `null` or an empty folder, and a `HOME` that is unset,
  empty or not a full path, #2689), `folder gone: <dir>` (missing, or not a folder,
  after links are followed) and `folder can't be entered: <dir>` (no permission to enter it,
  or to reach it through its parents, #1796).
  Read permission is not needed. A conversation to resume: `account unknown` (the hooks
  recorded none), `account gone: <dir>` (the saved config dir, or `~/.claude` for an empty one),
  `<file> sets apiKeyHelper, whose key outranks the account's sign-in` or `cannot tell whether
  <file> sets apiKeyHelper: <why>` (the account's `settings.json` or the managed settings in
  `/etc/claude-code/`, #2606)
  and `no transcript of <id8> for <dir>` or `more than one project folder holds a transcript of
  <id8>, and cockpit cannot tell which one claude --resume takes` (`claude --resume` looks in the
  folder's own project folder under the account, then in the account's others, and there takes a
  session only one of them holds. Cockpit knows the folder's own one only by the name it can
  build, #2903, #2907), then its flags, as "The flags of a conversation to resume" says. ssh:
  `no ssh command saved`. Nothing else takes its place, but your home folder for a pane with no
  folder saved (#2689, above).
- **What the folder check can't see** (#1796). The folder can still go away before tmux enters
  it. tmux then starts the pane in another folder and reports no error. In tmux 3.8, when the
  folder the tmux server was started in has been deleted, tmux ignores even a good folder, and
  the new pane starts in the deleted one. #1796 measured this on 3.8. Restarting the tmux
  server from a folder that is there clears it: it lasts until the server restarts. tmux
  master has the fix and 3.8 does not: commit a8523db8, from GitHub pull request 5658, closed
  unmerged. A server that `tm` starts runs from `/`, which is always there, so it does
  not have this bug ([tm and layout saves](#tm-and-layout-saves)). A server started another way
  can still have it. So a Claude pane, an ssh pane and an account's window (`accounts start`)
  now enter their folder themselves before their program starts ("What a pane runs" below).
  When they can't, the
  program does not start and the pane closes, saying why: a restore in its report, an
  account's window in a message. A plain shell can still start in another folder when its
  folder goes away first, and on a server started another way whose folder was deleted.
- **The flags of a conversation to resume** (`check_flags`) are checked in this order:
  - A saved `args_fault` is the reason.
  - `its saved flags are not ones a save keeps`: the save's own parser, `layout::pass_again`,
    must keep the saved `args` just as they are. A save edited by hand can then not add another
    option, a bypass or a prompt that the parser refuses. Two values after one flag word fail
    here too, as a save writes the flag again before the second (#1980).
  - `<flag> <path>: no folder there` for `--add-dir`, `: no file there` for `--mcp-config` and
    `--settings`, or `: nothing there` for `--plugin-dir`. Each use of a flag is checked. A link
    counts as what it leads to, here and in the next check.
  - `--settings <path>: it turns on bypassPermissions`, when `permissions.defaultMode` in that
    file says so. There is no opt-in. Any other mode but `default` and `manual` is `its
    defaultMode is not default or manual`, and a value that is no string, `null` included, is
    `its defaultMode is no mode name`. The reason never shows the mode. A file that sets no
    `defaultMode` passes, and so does JSON that is not an object, which cannot set one. Claude
    Code can start in the mode that a settings file sets
    (<https://code.claude.com/docs/en/permission-modes.md>, "Which mode a session starts in"). A
    session that ended in Manual resumes in the `defaultMode` of a settings file that takes
    effect (<https://code.claude.com/docs/en/sessions.md>, "Permission mode on resume"), so the
    file could undo a Shift+Tab to Manual. The docs name `--settings` as a source of
    bypassPermissions, but not for a session that ended in Manual.
  - `--settings <path>: cannot tell which mode it sets: <why>`, for a file
    that cannot be read, is not JSON (comments or a byte order mark included), or is over
    2 MiB, the most Claude Code takes (<https://code.claude.com/docs/en/cli-reference.md>).
  - `--settings <path>: it sets apiKeyHelper, whose key outranks the account's sign-in`, and
    `--settings: it sets apiKeyHelper, ...` for JSON typed as the value
    (<https://code.claude.com/docs/en/authentication>, "Authentication precedence", #2606).
  - `--settings: <why>`, after every path, for JSON typed as the value of `--settings`: the
    same test as a file's (`layout::restore::settings_mode`), with the same reasons, and `cannot
    tell which mode it sets: not JSON: <why>` for JSON that does not parse. The reason never
    shows the JSON (#2008).

  They are checked once, as the plan is made. A path or a settings file can still change
  before its Claude Code starts.
- **A conversation runs once.** One that runs in a pane now (`cockpit-tui resume running`, which
  reads a claude's argv while its pane holds no session id, #2859, #2860), or that an earlier
  pane of the same restore starts, is not started again: that pane is a shell in
  its own folder, `already running in <pane>`. The save's `dir`, account, transcript and flags are
  not needed for it, so a session with no `@cockpit_resume_dir` still gets its shell. A window
  that is there uses none of them either. When whether it runs cannot be told, the plan is
  refused, and the line names the pane and its claude first: `<session>:<window>.<pane>, claude
  <id>: whether it runs cannot be told: <why>` (#2718).
- **A pane's name** (`@cockpit_role`) a live pane of the same project holds already is left off, so
  a name keeps one owner there (#3110). The project is that of the folder the pane starts in. The two are compared as Name this pane does, without regard to
  case, spaces, `-` and `_`.
- **A server must run.** With none, the plan is refused (`no tmux server running`, from
  tmux's `no server running on` or `error connecting to … (No such file or directory)`):
  starting one loads the user's tmux.conf first, which can make sessions of its own.
- **Every live pane is read.** A row the read left out (a `\037` tmux printed raw shifted its
  fields) could be any window, so what is there cannot be told, and the plan is refused. So is
  a live listing tmux cut at each of three reads: `the live read: tmux cut the pane listing three
  times` (#2718).
- **Exit codes.** 0 the plan printed, whatever its lines say; 1 refused, with one line on
  stderr: no server, no such save, a save that cannot be read, a live row left out or cut,
  tmux or the agent list unread, an empty agent list; 2 usage.

### The restore

`cockpit-tui layout restore <save>` makes that plan's windows and panes, then prints the same
lines in the past tense: `restored`, `failed`, `added at`, `failed: no pane restored`, and
`restored 3 of 7 panes, 1 failed, 3 already there or running`, which ends
`, 1 in your home folder` when one pane started in your home folder. A count of failed panes that is
not 0 comes first, then the missing ones, as a phone cuts the end of that line.

- **Its steps, per window it adds.** `new-session -d -s <session>` for a session that is not
  live, sized to the saved layout (`<w>x<h>` of a classic one, `"w"`/`"h"` of a JSON one), and
  `move-window` to the saved index when `base-index` put the window elsewhere. Else
  `new-window -d -t =<session>:<index>`. Then `split-window` for each further pane, in the
  saved order, each followed by `select-layout tiled` (#2406) unless its program closed first:
  a split halves the pane made last, so without it many panes run out of room (tmux's "no space
  for new pane"). Then `select-layout` with the saved layout gives the window its saved shape
  and size; `set -p @cockpit_role` for each pane's name. `-n <name>` only for a name set by
  hand: a window tmux names gets its name from its program again. `-c` is the folder the pane
  starts in, as in the plan. Every session target
  is exact (`=<name>:`). tmux reads `-s`, `-n` and `-c` as formats, so the session name, the
  window name and every folder go through `fesc`: a window named `#Sales` would come back as
  `ales`, and a `#(…)` in a name would run. `fesc` also escapes a trailing `;`, which tmux
  would read as the end of the command (#1795). None of the three asks tmux to print what it
  made (`-P`): tmux cuts that answer by its format time limit and still makes the pane (#2746).
  The restore finds the pane instead, by the listing of the panes of the session it writes to
  (`list-panes -s -t =<name>:`, cockpit's popups left out) just before and just after each,
  each row ending in the server's pid and read again while a row comes back cut: the one pane
  that only the second has, at the planned index for a `new-window` (tmux refuses an index in
  use), in the window for a split. A `new-session` has no listing before it: the session is not
  there yet. The listing is that session's alone, so a window another client opens in another
  session is never taken, and a window of a session group, which `list-panes -a` lists once per
  session of the group, is listed once. Its rows hold tmux's ids alone, never a name. Two such
  panes, as when another client made one too, fail the pane with both ids, none taken by a
  guess; none means it closed at once, and it fails as a pane that closed does: a Claude or ssh
  pane as one that ended before it started. tmux refuses to list a session that closed with its
  only pane, so a refused listing after the write means the same when the server's
  `list-sessions`, read then as below, lacks the session. A listing before that fails or is cut
  at all three reads makes nothing; after a window is made, its first pane stays and the rest
  fail with the listing's words, as they do when that `list-sessions` holds the session or
  cannot be read. A `new-session` or `new-window` tmux refuses
  is followed by a read of the server (#2429, #2431): when the session is there then, as when
  tmux-continuum made it, or a window at the planned index, during the restore, its windows are
  matched as a live session's are, each window this restore made at the index it was made at.
  The refused window is tried again once, and only when the read changed its fate: it is there
  now, or is added at another index or into the session that is there now. Else its panes fail
  with tmux's words. When that read fails or leaves rows out, a pane's line adds the read's error
  to tmux's words. A `new-window` or split tmux does not answer in 2 s is listed after as well
  (#2695): the one new pane found where the restore looks is taken as made, as for an answered
  write. When it finds none, or the listing fails, its panes fail with `tmux did not answer
  new-window in 2 s; it may still do it, so the window may be there: look before you restore
  again` (`the pane` for a split), and nothing reads the server or makes it again: a window that
  lands later would be placed at another index there, and its Claude resumed a second time. A
  `new-session` tmux does not answer is not listed, as with no listing before it every pane of
  the session would count as new, another client's too. Its window and every other window of
  that session fail with `..., so the session may be there: look before you restore again`, and
  no second `new-session` is sent; a restore run after it finds the session and matches its
  windows. Three cases are left, each inside such a 2 s stall. A window another client makes at
  that very index is taken as the new window, and the restore splits into it. A pane another
  client splits into the window is taken as a split's pane, and so is a pane of an earlier late
  split of the restore's own that lands then.
- **What a pane runs.** Claude Code: the words that resume its session (`resume::words_under`),
  run under the saved account as `accounts start` runs claude (`data::accounts::run_under`, one
  rule for both): `env -u <name>... 'CLAUDE_CONFIG_DIR=<dir>' 'ANTHROPIC_CONFIG_DIR=<none>'
  '<claude>' --resume '<id>'`, or `env -u <name>... -u CLAUDE_CONFIG_DIR
  'ANTHROPIC_CONFIG_DIR=<none>' '<claude>' --resume '<id>'` for an empty one, each `<name>` a
  login variable `env` removes (#1958), `<none>` the state folder's empty
  `tmux-cockpit/anthropic-none`, so no Anthropic profile answers for the account (#2612),
  `<claude>` being `COCKPIT_CLAUDE` when set, else `claude`. A `COCKPIT_CLAUDE` that
  `run_under` refuses (one that holds `=` or starts with `-`) fails each Claude pane, and so
  does an `anthropic-none` that cannot be made, is not a private folder or holds anything. The
  save's `args` go before `--resume`, each one quoted word, JSON and an empty one too. ssh: its
  saved argv, each quoted. Either goes through `resume::in_folder` (#1796), and for Claude Code
  the whole line is `resume::resume_line`:
  `exec /bin/sh -c '<guard>' sh '<dir>' '' <words>`, the guard being
  `cd -- "$1" 2>/dev/null || { [ -z "$2" ] || tmux display-message -d 0 -l "$2"; exit 1; }; shift 2; exec "$@"`.
  `/bin/sh` enters the folder the pane starts in,
  then execs the program, so the pane's process is the program. When the `cd` fails, the
  program does not start and the pane closes. The restore gives no message, as its report says
  why. A shell, and a pane standing in for a conversation that runs already: nothing, so the
  default shell. When the program exits, the pane closes. The board's `o` keeps a pane whose
  program fails, until a key closes it (#1737). `restored` means the pane was made with its
  program started. tmux gives a new session's panes
  the environment of the client that makes it, so `claude` and `ssh` are looked up on the PATH
  of whatever runs the restore, the user's shell for `tm`.
- **A failed step fails its own pane**, with tmux's words (`tmux: create window failed: index 2
  in use`, `tmux: can't find pane: %4` for a pane whose program ended at once), and the
  restore goes on with the next pane and window. A window made with fewer panes says `layout
  from the save, 2 of 3 panes`: tmux master fits a JSON layout to fewer panes, and a classic
  layout tmux refuses is `layout not applied: tmux: …`. A step after its window is made says
  so on the window: `left at <index>: tmux: …`, `not rebalanced after pane <place>: tmux: …`
  (the splits go on), `role "<name>" not set on %N: tmux: …`, or `: the name <name> is taken by <that pane>` for one taken since the restore looked (#3064), and a new session whose saved
  layout gives no size is `made at tmux's default size`. When tmux does not answer a step in
  2 s, its note is `tmux did not answer <command> in 2 s; it may still do it` in place of tmux's
  words, as tmux may still make it (#2695), and a pane's line says what may be there, as above.
  The role note keeps its role and pane before it: `role "<name>" on %N: tmux did not answer
  set ...`.
- **One Claude or ssh at a time.** Before each pane that resumes a conversation, a line on
  stderr, `starting Claude 4 of 12: s:0.1` (stdout is the report). The restore then waits until
  that pane's SessionStart hook marks it with its session (`@cockpit_session`, cockpit-tui's
  `hook session`): one read, then up to 120 more after 250 ms waits (counted, not timed by the
  clock, which may step at boot), so the next Claude starts once this one has loaded. One not
  marked by then (Claude Code's hooks not installed, or a slow start) is a window note, `claude
  <id8> in %N did not start in 30 s`, and the restore goes on. An ssh pane is waited for the same
  way, with no progress line, until tmux names its command ssh (`#{pane_current_command}`, by
  `data::is_ssh`, the rule `layout save` reads it by). Its notes say `ssh in %N` (#1796). A
  pane that closes first fails. When its folder is gone by then or can't be entered, its own `cd`
  stopped it, and the reason is the plan's: `folder gone: <dir>` or `folder can't be entered:
  <dir>`. Otherwise it ended: `claude <id8> ended before it started: its pane closed`, or `ssh
  ended before it started: its pane closed`. tmux answers `display-message -t` for a pane that
  is not there with its fields empty and exit 0, so the read asks for the pane's own `#{pane_id}`
  with its session or its command, then the server's pid as its end. A first pane is alone in its
  window while it is waited for, so its window (and a new session) closes with it: the window is
  made again from its next pane, and the failure stays on that one pane. A later pane that ends
  leaves the split chain, which goes on from the last pane that is there. A read tmux refuses is a
  note, `claude <id8> in %N: its start could not be read: …`. A read with no end was cut by tmux's
  format time limit and is made again, up to three reads in all (#2701); a third cut is that note,
  ending `tmux cut the read of pane %N three times`, and the pane is kept.
- **The report is kept** in the saves folder as `last-restore.txt` (0600), after a first line
  `restore of <save>`, for `tm` and the picker (tasks 4-5). A restore refused before any step
  keeps none. One that cannot keep it says so on its last line, `the report was not kept: <path>:
  <why>`, and its exit code stays what the panes make it.
- **The session to attach to.** With `$COCKPIT_ACTION` set, the restore writes `switch $N` there,
  the sessions picker's line, created new with `O_NOFOLLOW`, mode 0600: the save's first session,
  in the save's order, that the server has after the restore, for `tm` to attach to (task 4).
  When that is not the save's first session, the report says so, `the save's first session "g"
  is not there: the session to attach to is "s"`. With none of them there it writes nothing. One
  it cannot pass on is a line of the report, `the session to attach to was not passed on: <why>`,
  with tmux's words for a read it refused, and the exit code stays what the panes make it. Each
  row of its `list-sessions` ends in the server's pid, and a listing with a row cut short is read
  again (#2746): one cut at all three reads is `tmux cut the session listing three times`. With
  `COCKPIT_ACTION` unset it writes nothing: stdout is the report.
- **No save during a restore.** It holds the saves folder's exclusive lock from its plan to its
  last step, up to 30 s per Claude it starts. A save, `layout list` or `layout plan` meanwhile
  waits 2 s for the folder, then refuses: `another layout command held <dir> for 2 s`.
- **Exit codes.** 0 when no pane failed, nothing to do included (a pane started in your home
  folder did not fail); 3 when some panes failed and some were restored; 4 when every pane to
  restore failed; 1 refused before any step, with one line on stderr: `COCKPIT_READONLY is set:
  nothing restored`, or the plan's refusals; 2 usage.

### The saves picker

`cockpit-tui layouts [--resurrect continuum|resurrect]` lists the saves, newest first, on
`pick`'s screen, with no filter. Bare `tm -r` opens it at a terminal, and the ≡ menu's
`Layouts…` row (`prefix + a l`) in a popup (see [tm and layout saves](#tm-and-layout-saves)), and
the board's `L` in the board's own popup.

```
 4 saves
▎10m you     9 panes  12 panes fewer │ saved by you · 10m ago
  1h you     21 panes                │ 2 sessions, 5 windows, 9 panes (3
  2h you     cannot be read          │   claude, 1 ssh)
  4h you     21 panes                │ 12 panes fewer than the save before
                                     │
                                     │ work:0.0  restore: shell in ~/src
                                     │ ops:0.0  fail: folder ~/gone is not
                                     │   there (shell)
                                     │ restore 2 of 4 panes, 1 fail, 1
                                     │   already there or running
 Enter restore  s save now  ↑↓ move  ? keys  esc close           1 of 4
```

- **A row** is the save's age (`layout list`'s `age`), why there is a save, its panes and its change
  from the save before it: the panes, else the windows, else the sessions, or `same size`. A
  save that cannot be read says so and has no change. The word for why stands for the trigger in the save's file name:
  `you` for `manual`, `change` for `event`, `timer` for `timer` and `closed` for `exit`. `?` lists the four.
- **The preview is what Enter would do.** It shows what made the save, its age, counts and change,
  then `layout plan`'s lines for it on the live server. One thread does the screen's layout work in
  turn, off the key thread, since a plan and a save both fork tmux and take the saves' lock: a
  save waits for the plan being read, never for a lock the screen holds. It reads each save's
  plan once, and of the plans asked for while it was busy only the newest, so scrolling past a
  row reads none for it. Until a plan is read the preview says
  `reading what a restore would do…`. With no tmux server running, or one with no session, the
  plan is against none, so every pane is one the restore makes, as it would be after `tm`
  starts the server. A plan
  the restore refuses shows its reason. When `last-restore.txt` was of this save, its report
  follows, under `–– last restore, <age> ago ––`. A report whose time cannot be read is a note
  in the header. Each line wraps to the preview's width, its continued parts indented, so a
  failed pane's reason is never cut.
- **Keys.** Enter, or a second click on the selected row (`Pick::tap`, the sessions
  picker's rule), prints `restore <save>` (to `$COCKPIT_ACTION`, the sessions picker's way,
  else stdout). `s` saves the layout now (`layout save`): `saving…` shows until it is done,
  then the save is selected, its line in the header until the next key. ↑ ↓, `j` `k`, ^N ^P,
  PgUp PgDn, Home End and the wheel move. Esc, `q` and ^C close it. `?` lists the keys. The
  screen goes only once each save `s` asked for is done: the process exits next, which would
  end the layout thread with a save still queued, or half written.
- **The warning.** `--resurrect continuum` or `--resurrect resurrect`, what
  `scripts/lib/resurrect.sh`'s `resurrect_state` found, puts a line over the list:
  `continuum restores first · drop it and tmux-resurrect from tmux.conf`, or
  `tmux-resurrect is loaded · drop it and tmux-continuum from tmux.conf`. That is the short
  form of the advice the doctor and `tm -r` give in full, the script's `RESURRECT_FIX`: the
  header is one row, and each line fits it whole at 80 columns. The rule stays in the script;
  the launcher passes its answer. A window named by hand that tmux-continuum makes at another
  index during a restore is made twice: no write of the restore fails, so it does not read the
  server again (#2431).
- **Exit codes.** 0 with the action written, 1 cancelled, 2 a bad argument, no terminal or
  saves that cannot be listed, 3 an action that could not be written.

## Resume rules

`cockpit-tui resume running <id>` and
`cockpit-tui resume command <id> <folder> <pane> [--yes=sandbox]` are the
rules of resuming a Claude Code session in a new pane. The board's `o` calls both.
`scripts/lib/writes.sh`'s `writes_elsewhere` reads the live sessions from `cockpit-tui panes
id,session,runs`. That and `running` ask `data::session_runs`, so a codex in a dead claude's
pane runs no session for a pane's `◆` or for the `o` key (#1719, #2718). They can still differ on
a claude tmux names by its wrapper: `running` reads the process tree and finds it, `panes` does
not, and the `◆` then shows.

`cockpit-tui resume restart %N` resumes a pane's session in that same pane (#2671). It builds
the line as a restore does (`resume::resume_line`), from what a save reads of the pane: the
account its hooks recorded, the session's start folder, and the flags a save keeps
(`layout::resume_flags`, which a save's `run_of` calls too). It checks them as a restore
checks a pane, by `folder_reason`, the transcript under the account and `check_flags`, and it
refuses a session that runs in another pane too. See the
[command reference](reference/cli.md) for its refusals and exits.

- **running** prints the pane that runs session `<id>` now, or nothing. That is the first
  pane whose conversation is the id (`layout::conversation`), off a layout save's read of the
  panes (`data::layout_panes`). A pane that holds the id in `@cockpit_session` runs it while its
  command is Claude Code's by `data::session_runs` (#2039): `claude` while
  `@cockpit_agents_glob` names it, its hooks mark its pane (`@panestate`, #2050) or the pane's
  process tree holds an agent, a version-shaped name, Claude Code's process title, or a claude
  behind a wrapper that tmux names the pane by, or under a foreground editor (#2169). A pane
  whose claude ended keeps the id, as SessionEnd leaves it, so one where another agent, such as
  codex, runs now runs no session.
  A pane that holds no session id runs the conversation its claude's argv resumes,
  `--resume <id>` or `--resume=<id>`, as a claude a layout restore just started does before its
  SessionStart hook marks the pane (#2860). A claude whose argv cannot be read runs none.
  When tmux or the agent list cannot be read, or the list is empty (#2066), it refuses, exit 1
  with one line on stderr: no answer is no "not running". The listing is `data::slot_listing`'s,
  which reads a listing tmux's format time limit cut again, up to three times (#2718). Cut at each
  read, it refuses with `tmux cut the pane listing three times: run it again`. A listing that
  left out a pane whose row did not parse, one a `\037` in a field shifted, refuses too, as that
  pane may run the session: `the pane listing left out 1 pane whose row did not parse: what runs
  cannot be told` (#2860).
- **command** (#1796) prints the line that resumes the session in `<folder>`,
  through `resume::in_folder`, as a layout restore's panes run: `exec /bin/sh -c '<guard>' sh
  '<folder>' '<message>' env -u <name>... 'CLAUDE_CONFIG_DIR=<dir>' 'ANTHROPIC_CONFIG_DIR=<none>'
  '<claude>' --resume '<id>'`, each value quoted by `msg::sh_quote`, `<none>` the state folder's
  empty `tmux-cockpit/anthropic-none` (#2612).
  `/bin/sh` enters the folder first. When it
  can't, claude does not start, and each attached client shows `cockpit: not resumed, its folder is
  gone: <folder>. Make it again, then resume` until a key is pressed. That needs `tmux` on the pane's PATH.
  The line then exits 1, and the board's `o` keeps its pane until a key closes it (#1737).
  The message doubles each `#` for tmux's draw and drops control characters.
  `<folder>` must be absolute: `cd` finds a relative one from where tmux started the shell, and
  dash enters `.` for an empty one. It runs `exec` twice, so a default shell that forks (dash)
  does not stay the pane's process (#895). This line passes no flags. A layout restore's line
  has the saved ones before `--resume`, quoted the same way. The forms with no folder and
  with no pane, `resume command <id>` and `resume command <id> <folder>`, are usage (#1796,
  #1746).
- **The sandbox** (#3043): unless the pane's `@cockpit_sandboxed` reads `0`, `command` prints no
  line without `--yes=sandbox`: `It ran in a sandbox, or in one cockpit cannot rule out. The resume
  would start it outside one: pass --yes=sandbox to resume it anyway`, or, with the option unset,
  `Cockpit cannot tell whether it ran in a sandbox. The resume ...`.
- **The account** (#1746): `command` reads `<pane>`'s `pane_id`, `@cockpit_session`,
  `@cockpit_cfg_unseen`, `@cockpit_sandboxed` and `@cockpit_cfg` in one tmux read, so the account is that of the session
  it checks, and resumes under the dir the hooks recorded, as a layout restore does
  (`resume::account`, `resume::run_as`): `env -u <name>... 'CLAUDE_CONFIG_DIR=<dir>'
  'ANTHROPIC_CONFIG_DIR=<none>' '<claude>'`, or `-u CLAUDE_CONFIG_DIR` for an empty one, Claude
  Code's default, `~/.claude`. Each `<name>` is one of the variables that log claude in from the
  environment (#1958), and `<none>` the state folder's empty `tmux-cockpit/anthropic-none`
  (#2612). `<claude>` is `COCKPIT_CLAUDE` when set, else `claude`, as `accounts start` and a
  restore run it. It does not read `@panestate`, which the session's end clears. It refuses, exit
  1 with one line on stderr: a pane that no longer holds the id (`the pane no longer holds session
  <id>`), one whose hooks did not see its dir (`account unknown`), a dir that is not there
  (`account gone: <dir>`), an account whose `settings.json` or managed settings set `apiKeyHelper`
  (`<file> sets apiKeyHelper, whose key outranks the account's sign-in`, or `cannot tell whether
  <file> sets apiKeyHelper: <why>`, #2606), an `anthropic-none` that cannot be made, is not a
  private folder or holds anything (its reason, #2612), a claude program `env` cannot run, a pane
  that is gone (`<pane> is gone`: `display-message` reads a gone pane's fields empty and does not
  fail), a tmux that gives no answer (`cannot read <pane>: <tmux's words>`), and one that cuts each
  of three reads (`cannot read <pane>: tmux cut the read of pane <pane> three times`).
- Exit 2 for usage, for an id that is not a session id (`board::is_session_id`), for a
  folder that is not absolute, and for a pane that is no pane id (`%N`).

The split starts in the target's `@cockpit_resume_dir`, the folder its session started in
([Session identity](reference/states.md#session-identity)).
The pane's cwd and `@cockpit_dir` are not read for it. A pane with no
`@cockpit_resume_dir` is refused: `✕ cockpit: not resumed, its folder isn't known. Go to it, then run claude
--resume`. One whose folder is gone: `✕ cockpit: not resumed, its folder is gone: <folder>. Make it again, then
resume`. One whose folder can't be entered (`folder_fault` in `scripts/lib/fmt.sh`, #1796):
`✕ cockpit: nothing done, you can't open <folder>. Allow it with chmod, then try again`.

The split runs the line that `command` prints for that folder, so the new pane enters the
folder itself before claude starts (#1796). That covers what the check can't see: a folder
that goes away after it, and a tmux 3.8 server whose own folder was deleted, which starts the
pane there whatever `-c` says. Then claude does not start, and the line's message shows:
`cockpit: not resumed, its folder is gone: <folder>. Make it again, then resume`. `o` writes no note of its own
for it.

The split keeps a pane whose program fails (#1737): claude's exit, or the line's own when it
can't enter the folder. `-m` draws `cockpit: the resume of <first 8 of the id> ended with
status <N>. A key closes this pane.` at the pane's bottom, under its words, with `signal <N>`
for a signal, and sets its `remain-on-exit` to `key`. A `set-option -p remain-on-exit
failed-key` in the same command sequence narrows that, so status 0, a normal `/exit`, closes
the pane. The plugin's `after-split-window` hook (`cockpit.tmux`) runs `run-shell -C` between
the two, without `-b`, so the queue waits there for a turn of the server loop. A pane that
ends in that turn keeps `key` whatever its status, and closes on a key: tmux 3.8 has no hook
that acts on a dead pane when `remain-on-exit` changes.

The split prints nothing (#2746): tmux's format time limit could cut a `-P -F` answer while the
pane was made, and the board said not resumed while claude ran. A `set-option -pq` in the same
command sequence sets the new pane's `@cockpit_made` to a token of the board's pid and a count
of its splits, and the board takes the pane from `cockpit-tui panes id,made`: the pane that
holds the token. That set and the one of `remain-on-exit` are each written twice with `-q`: tmux
expands an option's name as a format, and a cut name lands nothing, so one cut takes one copy,
`-q` keeps the sequence going and the other copy lands.
Before the split the board asks the same listing once, and when it fails the note is
`✕ cockpit: not resumed, tmux didn't answer. Try again` and nothing is split. After the split it lists whatever the
split's exit: tmux exits non-zero when a user's `after-split-window` hook fails while the pane
runs. The board unsets `@cockpit_made` on the pane it found, then switches the client to it. No
pane with the token after a split tmux refused gives `✕ cockpit: not resumed, there is no room beside <label>.
Make the window larger`, or tmux's own reason when it is another, and after a split that worked, as for a claude that exited 0 at once,
`✕ cockpit: not resumed, Claude closed at once. Try claude --resume in a pane`. A listing that fails
after the split gives `✕ cockpit: it may have resumed. Look for a new pane beside <label>, then try again`, and the pane, if tmux made one, keeps its `@cockpit_made`. The board's log says the
split's exit for each of the last three.

`scripts/cockpit-board`'s `resume)` reads the pane's session and start folder first, again when
tmux cuts the answer. After three cuts, and when the call fails, the note is `✕ cockpit: not resumed, tmux didn't
answer. Try again`, and the log says which (#2933). It asks `running` at the key, so a stale board cannot skip
it. When the session runs in some pane, the note is `✕ cockpit: not resumed, this
conversation runs in <label> already. Go there`. When that refuses, the note is `✕ cockpit: not resumed, it may still
run somewhere. Why: <log>`. It asks `command <id> <folder> <pane>` for the split. When
that refuses, the note is the last line it wrote, such as `✕ cockpit: not resumed, its account isn't known. Run
claude --resume under the right one` (#1746), and the log has the exact reason. With usage from an older cockpit-tui it
splits nothing: `✕ cockpit: not resumed. Run make tui in <cockpit's folder>`.
`running` needs a cockpit-tui that has `resume`, 0.8.0 or newer, and `command` with a folder
and a pane needs 0.8.4 or newer. `TUI_MIN` requires both. `panes id,made` comes after 0.8.4: until a
release moves `TUI_MIN` past it (`docs/releasing.md`, step 5), a fetched 0.8.4 board has no
`made`, and `o` refuses with the listing's line before it splits.
The wrapper's own glob test
and version-title test are gone. Two things differ from that
test:
- An agent-list entry matches literally, as the board matches (#880), where tmux's `m/i`
  read a `*` in a command as a pattern.
- A leading dash is cut off a command's name before the list is read, as the board cuts it.
