# tm

The `tm` command stays; its picker is `cockpit-tui sessions` (#245, #228), not fzf. See "Sessions" in [tui.md](tui.md) for the keys and the action contract.

## tm — session launcher

`prefix + s` opens it in a popup sized to its sessions: no empty half-screen.

```sh
tm <name>     attach to <name>, creating it if missing
tm            pick a session; a name nothing matches + ↵ creates it
tm --needs    the picker, only the sessions waiting on you or in error
tm -k [name]  kill sessions (no name = pick one: ^X twice)
tm -l         list sessions
tm -r         pick a layout save to restore: ↵ restores it, s saves now
tm -r <save>  restore a layout save (latest: the newest), then attach to its first session
tm -r --dry-run <save>   what a restore would do, changing nothing
tm --save     save the layout now
tm --saves    the saves, newest first
```

Each row reads `1 ▲ api-gateway  2 agents  2 wins  ◉  5m12s`: a jump number, the
worst agent state in the session (`▲` needs you, `✕` error, `●` running, `✓`
done, `○` idle, blank for no agent), the name, counts, `◉` when another client
is on it, and when you last used it. Sessions that need you come first, the
rest by last use, and your own session last with `(here)`, so `prefix + s ↵`
goes back to the session you just left. The order holds still while the
picker is open; the glyphs refresh every 2 s.

In the picker: typing **filters**. `↵` switches, or creates the typed name when
nothing matches; `alt-↵` creates it even when something does. `^X` arms a kill
and names what you would lose (agents, windows, attached elsewhere); `^X` again
kills, any other key cancels. Your own session refuses (`tm -k <name>` still
kills anything, by name). `F2` renames. `1`-`9` jump while the filter is empty.
The preview, when the popup is 60 columns or wider, shows the session's windows
with their states and the question a waiting agent asks. After a kill or a rename
the picker comes back. `tm` uses `switch-client` inside tmux and `attach-session`
outside, and checks `session_attached` rather than `$TMUX` to tell the
difference — anything launched from a pane inherits `$TMUX`, so a terminal
opened inside tmux still carries it after the session is detached.

`tm` acts on what the picker wrote only after checking it again: the target must
be a session id, and the name the picker showed must still be the session's live
name, so a kill never lands on a session renamed or replaced since the screen was
drawn. A refusal says why with a `✕`.

**Touch.** A click selects a row and a click on the selected row switches; there
is no separate touch layout. Below 100 client columns the popup is full width
(`set -g @cockpit_touch auto|on|off`, default `auto`). `set -g @cockpit_glyphs
ascii` swaps the glyphs for `! x * + .` where a terminal draws them at the wrong
width.

A client under 14 lines high has no room for a popup and its border, so `prefix + s` opens `tm` in a window of the client's session instead; the window closes when `tm` is done. Under 13 lines even that is too short and the screen asks for a larger terminal.

Without a terminal, `tm` lists the sessions and reads a name. At a terminal the
picker needs `cockpit-tui`: without one that runs, or with one older than `TUI_MIN`,
`tm` refuses with a line that names `make tui` and `scripts/tui-fetch` (#1899).

## Layout saves

`tm --save`, `tm --saves`, `tm -r --dry-run <save>` and `tm -r <save>` run `cockpit-tui layout
save`, `list`, `plan` and `restore` (see [Layout saves](tui.md#layout-saves-1691) in tui.md). A
save is a name from `tm --saves`, or `latest`. A `cockpit-tui` older than `TUI_MIN`
(`scripts/lib/tui.sh`) runs none of them: `tm` checks the board before its first verb,
and refuses with the line that names `make tui` and `scripts/tui-fetch` (#1899).

**Bare `tm -r`** opens the saves picker, `cockpit-tui layouts` (see [The saves
picker](tui.md#the-saves-picker) in tui.md). `↵` on a save restores it as `tm -r <save>` does,
and esc leaves it: tm then exits 1, as the picker does, and exits 0 only once a restore has
attached. The board's `L` reads that to end the board or come back to it. The picker needs a
terminal: without one, `tm -r` names `tm -r latest` and `tm --saves` instead. A `cockpit-tui`
older than `TUI_MIN` is refused before the picker opens, as `tm -r <save>` is.
`tm` tells the picker what of tmux-resurrect's the server has, and the picker warns as `tm -r`
does. With no server there is nothing to tell it yet, and the restore says so once it has
started one. The menu's `Layouts…` row (`prefix + a l`) opens the same picker in a popup, and
the board's `L` in the board's popup. There a refusal waits for a key, so its line is not lost
as the popup closes. A stale binary's line goes to the client's status line, as in the sessions
popup.

`tm -r` prints the restore's report, then attaches to the session the restore names, the save's
first session that is there (`attach-session` outside tmux, `switch-client` inside). The client
then shows the report's counts line until a key, and the key to the saves picker, where the
restored save's preview shows that report:

```
restored 48 of 51 panes, 0 already there or running, 3 failed · prefix a l
```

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
saves](tui.md#layout-saves-1691)):

```
Restore 1795951160000-manual.json (2h ago: 2 sessions, 5 windows, 9 panes (3 claude, 1 ssh)) [Y/n]
```

`↵` or `y` restores it as `tm -r` does; any other answer goes on to the name prompt. Without
`cockpit-tui`, a terminal or a save, there is no offer. A refused `layout pinned` shows the
binary's line and offers nothing. An answer that is not a save line offers nothing too, and `tm`
says why (below). A `cockpit-tui` older than `TUI_MIN` gets no offer and no line (#1899). The
offer is a passive path, as the first-start line below is, and the owner ruled on #1785 that an
old `cockpit-tui` shows no line there: the plugin's load shows its stale hint to the first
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
running server). A `cockpit-tui` that cannot say (missing, stale, or refusing it) leaves the
decision to a later load: a reload decides at once, since a client is
on a session then, and otherwise it is the next server's start. The automatic saves wait for
the decision: until it is made, each one writes no save and records `skipped: the restore is
not decided yet` ([Layout saves](tui.md#layout-saves-1691) in tui.md).

A refused `layout pinned` shows the binary's line in its place, such as `tmux-cockpit:
cockpit-tui: layout: the save to restore, <name>, cannot be read: <why>` for a save 0.8.0 wrote
in schema 1, which `tm -r` would refuse too. An answer with exit 0 that is not a save line, one
line of `layout list`'s four tab-separated fields with none empty, is refused the same way, by
`tmux-cockpit: cockpit-tui layout pinned's answer is not a save line: <answer>`, its control
characters shown as spaces (#1827). `tm` prints the same words after `cockpit:`.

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
still goes to a session that is there, whatever the folder.
`tm` makes a new session from `/`, so a tmux server that `tm` starts runs in `/`. In
tmux 3.8, when the folder a server runs in has been deleted, every later pane starts
in that folder, whatever `-c` says. `/` is always there, so a server that `tm`
starts does not have this bug (#1796). A server started another way can still have
it, and a plain shell then still starts in the wrong folder ("What the folder check
can't see" in [The plan of a restore](tui.md#the-plan-of-a-restore) in tui.md).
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
screen sessions` (#276). `tm` then says "cockpit-tui is older than the plugin"
and names `make tui` alone: `tm` refuses a board below `TUI_MIN` before any
verb, and tui-fetch keeps one that meets it (#1987). Exit 2 without that line
keeps the plain "exited 2".
