# Keys

Every key tmux-cockpit binds, and the ones `examples/full.tmux.conf` adds,
one line each. `prefix` is `C-Space` in the example config, `C-b` in stock
tmux. All plugin keys are lowercase on purpose: tmux binds the character the
terminal sends, so a Shift-letter chord dies under Caps Lock or a non-Latin
layout. Inside the board, `G` (the last row), `L` (the layout saves, #1691) and `R` (restart, #2671) are Shift letters.
`L` is the owner's choice, to pair with the menu's `l`: with Caps Lock on, the board's `l` arrives
as `L` and opens the saves picker, and esc comes back to the board. With Caps Lock on, the board's `r`
(review) arrives as `R` and opens R's question instead: `n` or esc goes back with nothing restarted.

## The plugin

| key | does |
|-----|------|
| `prefix a` | the menu below. Every row has its letter on screen. |
| `prefix u` | open the pane that is waiting for you; again for the next one. |
| `prefix 0` | then a session's number, then a window's number: `prefix 0 2 5` is window 5 of session 2. The window's number may be left out. Only where `base-index` is not 0. |
| `prefix r` | the board: every agent, blocked ones first; `r` on a row reviews its diff. |
| `prefix i` | one screen about this pane: cwd, git root, state, review. |
| `prefix f` | the panel: Claude writes, fixes or explains for this pane and pastes the answer in. `prefix f` on the same pane brings it back. Needs `cockpit-tui`. |
| `prefix e` | hide the status line, and the pane borders of every window, for this session; a message names the key that brings them back. Again restores them. |
| `prefix b` | the branch popup (`cockpit-tui branch`) for this pane's repo. |
| `prefix s` | the sessions screen (`cockpit-tui sessions`, what `tm` shows), with each session's agents previewed. Replaces stock `choose-tree`. |
| `prefix w` | the board: every agent pane in a list, who waits for you first, then who runs, then who is done; `v` shows them as live tiles, `/` filters the list as you type (`Enter` keeps the filter, `esc` clears it). `r`, `f`, `x`, `m`, `R` and an `o` that is refused or fails come back to it (`@cockpit_board_return off` makes them one-way, except that a `✕` note brings the board back once to show it); `L` opens the layout saves in its popup, and a cancel comes back to it too; `i` shows the pane's info over it; `x` kills the agent's pane after a confirm. An agent whose process is gone shows dimmed as `ended`; `o` on it runs `claude --resume` on its session in a new pane, under the account it ran under. `m` on a claude with no turn running or waiting for an answer moves it to the next open account of `@cockpit_pool` (`cockpit-tui accounts switch`), through the account mod, or by a restart in the same pane when the mod is not loaded or cannot switch it, and a refusal stays on the footer. Before a restart of a claude whose hooks set no state, as after Esc, or `error`, it asks first, as a background command may still be running. `R` on a claude with a session id and no turn running restarts it in the same pane and resumes its conversation (`cockpit-tui resume restart`), after a question that says unsent text in its prompt is lost and names what the resume starts it without. Where its session holds another idle claude, the question has a row that restarts all of them, one at a time, after one question that counts the ones it skips. `d` shows the done agents, which are one line at first, and hides them again. `w` shows the selected agent's live screen beside the list, in a window of 96 columns or more, and hides it again. `^L` sorts the list again. Needs the `cockpit-tui` binary. |
| `prefix M` | move this window to another session, or a new one. The client follows. |
| `prefix y` | the accounts picker, a popup with a row per account, the config folders `~/.claude` and each `~/.claude-<name>`: its login's email, what is used of its 5-hour and weekly limit, and for one that is low when it resets or runs out, or `not logged in` when its folder's claude says so. `1` to `9`, or `Enter` on a row, runs `claude` under that account in a new window here, after giving an account other than `main` each folder `main` trusts that it does not trust yet. `a` logs a new `~/.claude-<N>` in and gives it the folders `main` trusts, and `?` shows the keys. tmux-yank loaded after cockpit takes it: see [tmux-yank and prefix + y](docs/reference/options.md#tmux-yank-and-prefix--y). |
| `prefix R` | reload every config file tmux loaded. |

`M` and `R` are the two Shift keys left: both are rare, and both have a
Shift-free path: the `Move window to a session…` and `Reload config` rows of `prefix a`.

## The menu, `prefix a`

The same menu opens from `≡` at the top left of the border. A row is there
only when nothing on screen does its job: Browse folder and Switch branch appear when the border has no room for
the path or the branch, and the two splits are left out on a touch client.

| row | letter |
|-----|--------|
| Board of every agent | `w` |
| Panel for this pane | `f` |
| What is each agent doing? (the board too) | `t` |
| Browse folder | `o` |
| Switch branch | `b` |
| New window | `c` |
| Split right (left out on a touch client and under 26 rows, as Split down is) | `\` |
| Split down | `-` |
| Move window to a session… | `M` |
| Rename window | `,` |
| Name this pane (its `@cockpit_role`, found by `cockpit-tui pane <name>`) | `n` |
| Kill pane… (Kill window… on a single pane), with a confirm | `x` |
| Full screen (hide the bar) | `e` |
| Pane info | `i` |
| Skills and MCP servers… (what this pane's session used) | `u` |
| Rename session | `$` |
| Layouts… (the saves picker: restore a layout save, or save now) | `l` |
| Accounts… (the `prefix y` picker) | `y` |
| Detach | `d` |
| Settings… (every setting, its value, its default and where the value comes from) | `s` |
| Reload config | `R` |
| Kill session…, with a confirm | `Q` |

The rows for plugin keys press the key they name, so rebinding a key moves its
row and `off` drops it. `Skills and MCP servers…`, `Accounts…` and `Settings…`
press `u`, `y` and `s` in cockpit's own key table, so they stay whatever `prefix u`,
`prefix y` and `prefix s` are.

## Mouse and touch

Taps on the bar act on release.

| gesture | does |
|---------|------|
| tap `≡` (top left of the border) | the menu; a tap on a row does what its letter does |
| tap the session name, or `▲ elsewhere` beside it | sessions screen, waiting sessions first |
| tap the path on the border | browse the pane's working directory (`Enter` views a file, `alt-e` edits it, `alt-a` adds it to the pane's prompt basket) |
| tap the branch on the border | the branch popup |
| tap `[z]` / `[u]` (split windows) | zoom / unzoom the pane |
| tap `[x]` (floating panes) | close the pane: an idle shell, or an ended program, at once, else after a confirm |
| tap a window tab | that window |
| tap `‹` / `›` (touch) | previous / next window |
| `Ctrl`+double-click a line | path picker for the paths on that line |
| `Ctrl`+right-click a line | the same picker |
| `Alt`+click a line | the same picker, where the terminal forwards Alt |

A markdown file the picker opens shows in the viewer, and so does any file the
file browser's `Enter` picks (`@cockpit_md_view off` sends both to the editor).
`cockpit-tui view` shows a markdown file rendered, and any other text file whole
as numbered code highlighted by its extension or `#!` line; the keys are the
same for both: `/` finds, `n` `N` move between matches, `e` opens the editor at
the selection's end, or at the top line when there is none. `v` selects lines (a
tap drops an anchor, a second tap or a drag ends it); the move keys and `n` `N`
move its end. `c` asks Claude about the selection, or the top line: the launcher opens
the panel on the pane with the question box, and the viewer comes back after;
the answer's `c` makes it a draft for the pane's agent. `a` adds the selection,
or the whole file, to the pane's prompt basket, and `y` copies its reference
(`src/x.rs:40-72`). In the panel's text box, the line under "Write prompt" says
how many refs go with it, and `F1` names them. "More" has "File references", which lists them, and "Put my words in
as they are", which sends your text with its refs after a confirm. `esc` clears
the selection, then the matches, and `?` or `F1` lists the rest. See
[docs/panel.md](docs/panel.md#the-markdown-viewer) and [a code
file](docs/panel.md#a-code-file).

The wheel is never touched, and neither is a single `Ctrl`+click: tmux 3.8
binds nothing to it. A plain click's release on a pane or a border selects
that pane and is handed on to it: when a popup ate an earlier release, tmux
turns the next press into a drag end and the click would select nothing (#21,
#53). A root `MouseUp1Pane` or `MouseUp1Border` of your own is replaced.

A click on an underlined part of the Claude toolbar opens what it is about: a limit
the accounts, `skills` and `mcp` the list of what the session used. The menu's `y` and `u` open the
same. For this cockpit takes the root `MouseDown1Pane`, `SecondClick1Pane`, `DoubleClick1Pane` and
`TripleClick1Pane`, each only while it does what tmux's own does, and hands on every other click as
tmux would. A binding of your own stays. With your own `MouseDown1Pane`, or with `mouse` off, nothing
in the toolbar is underlined and no click opens anything. A load of cockpit sees only the bindings
before it, so with yours after cockpit in `tmux.conf` the underline shows until the next reload.

A drag that selects text in a floating pane and ends outside it still copies
(#3013). tmux hands a drag's end to what is under the mouse, so the root
`MouseDragEnd1` key of every place tmux 3.8 names, from `Pane` and `Border` to
`Status`, `Scrollbar...`, `Empty` and `Control0` to `Control9`, runs the floating
pane's own copy-mode `MouseDragEnd1Pane`, yours if you bound it. Root bindings
of your own for them are replaced. Over a pane that is in copy mode itself, tmux
runs that pane's binding instead and nothing is copied.
The panel takes the mouse itself, so these keys write it the release
(`ESC [ < 0 ; 1 ; 1 m`), as tmux 3.8 sends a pane nothing of a drag that left it.
With the panel in front, a drag let go on a tab stays in its window. A tab click that
tmux took for a drag's end (#21) opens the tab at its release, which a real drag has not.
The press of any other tab click ends what an earlier drag left for that. For it cockpit takes the root
`MouseDown1Status` while it does what tmux's own does. A binding of your own stays. Then the first click
on the bar at the column where a drag ended also opens the tab that is there at its release.
A selection made with the keyboard is copied too, and copy mode ends, at the end
of any drag with button 1 that leaves the floating pane active: one that moves it
by its border, on its scrollbar or along the status bar.

Only a plain left click is caught that way. The drag end and the release take
the next press's own button and modifiers (tmux 3.8 server-client.c, lines 926
to 928 and 1234 to 1265), so these presses after an eaten release are still
lost once. Each was measured on a private tmux 3.8 server (#1320):

- A middle click selects nothing and pastes nothing.
- A right click on a pane opens no menu. On an app with mouse mode on it
  reaches the app, but the pane is not selected.
- An Alt click or a `Ctrl`+right click picks no path and selects nothing.
- A press you then drag still drags and copies, but the pane is not selected.
- A click on a pane in copy mode selects the pane but ends copy mode.

No release binding fixes the first three. The release key comes after every
plain click too, and no tmux 3.8 format says whether the press was lost
(format.c, lines 3768 to 3807). Bound to its press's command, `MouseUp2Pane`
pasted twice on each middle click, and `M-MouseUp1Pane` and `C-MouseUp3Pane`
picked twice. `MouseUp3Pane` did work, since a plain right click's menu takes
its own release (server-client.c, line 1824). It stays unbound anyway. It needs
a copy of tmux's pane menu kept in step with tmux, and it would open that menu
for you if you unbound `MouseDown3Pane`.

A press you then drag gets no release key. Its release is a drag end, as any
drag's is (server-client.c, lines 1158 to 1180). In copy mode the press runs copy mode's own `MouseDragEnd1Pane`,
`copy-pipe-and-cancel`, which always leaves copy mode (window-copy.c, lines
2697 to 2704). Only rebinding that key in the copy-mode tables kept copy mode,
and the same key ends a real drag-to-select, so those tables stay stock. A
`Ctrl` double click still picks, because its first press still counts toward
the double click.

## The example config, `examples/full.tmux.conf`

| key | does |
|-----|------|
| `prefix \|` or `prefix \` | split right, same directory |
| `prefix -` | split down, same directory |
| `prefix c` | new window, same directory |
| `prefix h j k l` | move between panes (repeat) |
| `prefix H J K L` | resize the pane by 5 (repeat) |
| `prefix v` | toggle stacked / side-by-side |
| `Alt`+arrows | move between panes, no prefix |
| copy mode `v` `y` `C-v` | select, copy, rectangle, like vim |
| `prefix y` | the accounts picker again, after tmux-yank took it: the last line, after tpm's |

`H J K L` are the vim resize convention (tmux-pain-control does the same) and
stay Shift; the mouse drag does the same job.

## Changing a key

Set the option before the plugin's `run-shell` line. `off` disables the key
(and restores stock tmux where the plugin replaced one).
A reload (`prefix R`) that turns a key off or moves it gives the old key back
to what tmux binds there with no config; a key you bound yourself since stays
yours. Each cockpit key carries a `cockpit: <name>` note in `prefix ?`.
The keys are global and read when the plugin loads: set them with `set -g`, and
reload after a change; a session's own value is not read.

```sh
set -g @cockpit_menu_key      a    # n if you never use next-window
set -g @cockpit_jump_key      u
set -g @cockpit_go_key        0    # then a session's and a window's number; unset, only where base-index is not 0
set -g @cockpit_sessions_key  s    # off keeps stock choose-tree
set -g @cockpit_board_key     w    # the board; off keeps stock tmux
set -g @cockpit_review_key    r
set -g @cockpit_info_key      i
set -g @cockpit_panel_key     f    # the panel; off restores stock find-window
set -g @cockpit_fullscreen_key e    # hide the chrome; off keeps stock tmux
set -g @cockpit_move_key      M
set -g @cockpit_reload_key    R
set -g @cockpit_branch_key    b    # the branch popup; off disables
set -g @cockpit_start_key     y    # the accounts picker
```
