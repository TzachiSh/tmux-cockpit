# Pickers and menus

This page is how to copy with the mouse, and how to use the path picker, the list picker, the branch
popup and the menus.

## Copying with the mouse

To copy something no key already copies from a popup, hold **shift** and drag. With `mouse on`,
the default of tmux 3.8, tmux has the mouse, and a popup has no copy mode, so your terminal's own
selection is the one that works. With `mouse off` a plain drag does it, unless the screen in the
popup takes the mouse itself.

With `mouse on`, a plain drag in a floating pane copies that pane's text and nothing behind it, as
in any pane (#3013). You may let go anywhere outside it, as on its border, another pane or the status bar. One
end is lost: over a pane that is in copy mode itself, nothing is copied and the floating pane stays
in copy mode, where `q` ends it. Over the unused area beside or below a window that a smaller second
device keeps small, as `window-size smallest` does, the text is copied once the mouse moves back over
the window. When the program in the pane takes the mouse itself, the drag goes
to that program. The [panel](panel.md) does, and copies whole lines, or letters in a box. **Shift** and drag is the terminal's own selection, which knows no panes and takes
the text beside them too.

## The path picker

### Ctrl+double-click a line to pick a path off it

**Ctrl+double-click** any line of pane output. Every whitespace-separated token
on that line that resolves to a real file becomes a candidate. So a path that
holds a space is never found whole, quoted or escaped alike: `my notes/todo.md`
is the tokens `my` and `notes/todo.md`, and only a piece that names a file of
its own is offered.

**One candidate opens at once**, a folder included: there is nothing to choose,
so no popup appears. **Several** open a `cockpit-tui pick` popup with the list:
`Enter` opens the highlighted row, `esc` closes it, and typing filters. When the line
yields nothing, the status line says so and no popup appears. When no popup opens,
as for a `@cockpit_popup_width` that is no size, the status line of the client that
clicked says why (#2629). So does the viewer popup a lone markdown file
opens in, which is the size of the pane.

It reads `file:12:3`, `file:12`, `file(12,3)` (tsc), `a/file` (git diff),
`~/file` and absolute paths, and strips the quotes, brackets and trailing commas
terminals wrap paths in. It also unwraps the `Name(path)` shape agents print
their tool calls in, such as `Write(docs/spec.md)` and `Read(src/app.ts:31)`,
where the path is real but the token around it is not. `file(12,3)` stays a
*location*, not a wrapper. Existence on disk is the filter, so a word that
merely looks like a path is dropped.

A relative path resolves against the pane's folder first. One that is not there
is tried again from the top of the pane's git repo, so `tui/src/main.rs:12`,
printed by a tool run at the top, opens from a subfolder too. A name found in
the pane's folder always wins. The retry needs a `/` in the token, so a plain
word that names a folder at the top is not a candidate. A pane with no folder,
such as a dead one, opens only absolute and `~` paths.

**`alt-c` copies the highlighted row's path** instead of opening it: the
absolute path goes to the tmux buffer and, as OSC 52, to the clipboard, for
pasting into an agent's prompt. It reaches the system clipboard only if your
terminal accepts clipboard writes. The key line names the key.

**The folder keys browse the pane's folder.** The menu's `o` row (Browse folder),
the cockpit table's `o` and a tap on the path on the pane border open `cockpit-tui files` in a
popup on the pane's current folder (#363). Type to filter; `Enter` on a folder goes
into it, `←` (or `⌫` on an empty filter) goes up, and `.` on an empty filter shows
or hides dotfiles, `alt-i` shows or hides what `.gitignore`,
`.ignore` and git's global excludes hide (shown entries are drawn dim, but for the lit one; `.git` is
never listed). The key line names both keys, and the header says `+dotfiles` and `+ignored` while they show. Folders sort first. `Enter` on a file shows it in the viewer, `alt-e` opens it in the editor, `alt-c` copies its
absolute path (a folder's too), `esc` leaves. The header shows the folder, cut in
the middle when it is long, and browsing above the repo root is allowed. A popup tmux refuses
is said on that client's status line, as the picker's is.

`Enter` sends any regular file to `cockpit-tui view` (a popup of its own, drawn in place from the
browser's popup), on a touch client too; `@cockpit_md_view off` sends it to the editor
routing below. When no client is attached to the pane's session, `tmux-open-path` opens
the editor instead, decided before it opens the popup, since the popup's status is then
the viewer's. The viewer's popup comes back through
`tmux-open-path --view <client> <pane> <file> <line>`, titled with the file name, control and bidi
characters dropped. With no board that runs, or one below `TUI_MIN`, no click opens
anything: tmux-open-path says
`tui_refusal`'s line before it reads the pane's folder (#2146). When the pane is gone by the
time tmux-open-path reads its window, as when it closes while a popup is still starting, it says
`that pane is closed. Pick another one` and opens nothing: no viewer, picker, browser or editor window,
so no editor lands on another device's screen (#2632). Four reads
decide where a file opens: that window, whether a client is on the pane, the touch check and
`@cockpit_editor`. When tmux fails one of them or cuts it three times, nothing opens, and the client
that clicked reads `cockpit: nothing opened, tmux didn't answer. Try again` (#3008).
Its popups, its notes and `alt-c`'s copy go to the client that clicked or pressed `o`, which the binding passes first: with two
devices on one session, none lands on the other (#2630). The touch check reads that client's
`@cockpit_is_touch` when the client is on the pane's own session. For a client on another
session of the same group, tmux reads it from the most recently active client of the pane's
session (tmux 3.8 cmd-display-message.c). `alt-e` opens a file the way a clicked path does (VS Code,
or `@cockpit_editor`), except
on a touch client (`@cockpit_is_touch`, see [status-bar.md](status-bar.md)): VS
Code would open on the PC's screen and show a phone nothing, so the file opens in
a terminal editor window next to the pane. The editor is `@cockpit_editor`, else
`$VISUAL`, else `$EDITOR`, else `nvim`, else `vim`. The window is named for the
file and starts in its folder. With none of them found the status line says so.

`q` or `esc` in a viewer opened from the browser goes back to the browser, in the
viewed file's folder with that file selected. Its key line says `esc back`. `esc` in
the browser then closes the popup. `e` in the viewer ends the popup as before,
with the editor open. `c` ends it too, and opens the ask panel over the pane. When the file's folder
is gone as the viewer closes, the
browser comes back in the folder it started in. A `cockpit-tui` without
`--select` still reopens the folder, on its first row.

The browser prints one line and `tmux-open-path --folder` checks it before acting:
one line, the verb `view`, `open` or `copy`, an absolute path that exists (a regular file for `view`). A file name
with a newline in it cannot be sent, so the browser says so and prints nothing.
Names are drawn without control and bidi characters. The printed path is exact.

**A markdown file opens in the viewer.** When the one path to open is a
`.md`, `.markdown`, `.mdown` or `.mkd` file (any case), it opens rendered and
read-only in `cockpit-tui view`, in a popup the size of the pane, or in the
picker's own popup when it was chosen there (tmux has one popup per client).
`e` closes the viewer and opens the file in the editor, at the source line of
the top row it showed. A clicked `README.md:40` opens the viewer at line 40.
`set -g @cockpit_md_view off` sends markdown to the editor directly, as before, and
the file browser's `Enter` stops viewing too: every file goes to the editor. On a touch client the
viewer's `e` opens the terminal editor (see above), at the line when the editor takes `+N`
(see the editor list below), instead of VS Code on the PC.
The viewer's keys are in [docs/panel.md](panel.md#the-markdown-viewer).

Rows keep their line numbers: a clicked `src/app.ts:31` reads as
`src/app.ts:31` in the list, not a bare filename.

A `cockpit-tui` older than the plugin does not know `alt-c`'s flag: the click says
so, naming `make tui`, instead of failing quietly. It names `scripts/tui-fetch`
too for a binary below `TUI_MIN`, the only one an unpinned tui-fetch replaces (#1987).

It reads the whole clicked **line**, not `#{mouse_word}`: tmux's
`word-separators` include `/ . : -`, so the word under `src/foo-bar.ts:31` is
`foo`.

#### Why Ctrl+double-click

Because it is the gesture that actually arrives. Measured against Ghostty 1.3,
tmux receives plain clicks, `Ctrl`+click, double-clicks and `Ctrl`+double-clicks,
but **never** `Alt`+click, which the terminal strips to a plain click, and
never `Shift`+click, which it keeps for its own selection. An `Alt`-only binding
cannot fire there at all.

Of the gestures that do arrive, plain double-click is tmux's
select-word-and-copy, which people use daily. `Ctrl`+double-click leaves it
alone.

`M-MouseDown1Pane` stays bound as well, for terminals that *do* forward
`Alt`+click (xterm, kitty, WezTerm, foot), where it is the lighter gesture.
Binding both costs nothing: whichever one your terminal delivers is the one
that fires.

The picker fires even when the application in the pane has mouse reporting on,
which Claude Code and most agent TUIs always do. A guard that yielded to the
app was tried, and it made the gesture dead in every agent pane: the primary
target. Plain clicks, wheel and drag still reach the application untouched;
only the two chorded gestures belong to the picker. It also works in copy-mode,
where `#{mouse_line}` reads the scrolled-back content: scroll up and click a
path in old output.

#### When the terminal opens the file itself

Claude Code wraps every path it prints, the one inside `Write(...)`,
`Read(...)` or `Edit(...)` too, in an **OSC 8 hyperlink** pointing at
`file:///abs/path`. Ghostty (and any terminal that follows those) treats that
as a link of its own, and a modified click on it is handed to `xdg-open`: a
graphical editor or file dialog opens and the picker never runs.

Read out of Ghostty 1.3.1's `Surface.zig`, this is not a race we can win from
tmux: the link is handled *first* and the event is swallowed:

```zig
// Handle link clicking. We want to do this before we do mouse
// reporting or any other mouse handling because a successfully
// clicked link will swallow the event.
```

It fires on the **release of the first click**, with no click-count test, so it
takes the opening half of a `Ctrl`+double-click too: tmux never accumulates
the second and `C-DoubleClick1Pane` cannot fire at all.

What decides whether Ghostty claims the click is whether it is tracking links
at that moment, and with `set -g mouse on` tmux owns the mouse, so it only
tracks them while **shift** is also held. In practice:

| gesture, over an agent's `Write(path)` line | what happens |
|---|---|
| **`Ctrl`+right-click** | **only the picker**: link opening is a left-button feature, so nothing races |
| `Ctrl`+double-click | the picker opens, **and** Ghostty opens the link's file in a GUI: the link fires on the first click's release, before the event is forwarded |
| `Ctrl`+`Shift`+click | Ghostty only: `xdg-open`, a GUI window |

`Ctrl`+right-click is the recommended gesture on lines that carry hyperlinks
(everything an agent prints). The others still work everywhere else.

So: no shift. If you want Ghostty to stop claiming those clicks entirely, one
line in `~/.config/ghostty/config` does it:

```
mouse-shift-capture = always
```

That sends shift-clicks to the application instead, at the cost of losing
shift-click-to-extend-selection while a mouse-tracking program is running.
`link-url = false` is *not* the option: it turns off Ghostty's regex URL
matcher, and OSC 8 hyperlinks are checked before that matcher and are not
affected by it. As of 1.3.1 nothing disables OSC 8 clicking on its own.

If neither gesture does anything, check what your terminal actually sends:

```sh
tmux bind -n C-DoubleClick1Pane run-shell -b "echo fired >> /tmp/probe"
: > /tmp/probe   # then Ctrl+double-click a pane and look at /tmp/probe
```

Opens in VS Code at the line. For a terminal editor instead:

```tmux
set -g @cockpit_editor nvim   # new window next to the one you clicked, at +LINE
```

Keep the value on one line: with a newline in it no editor opens (#3008). A value set on the pane, its
window or its session counts before the global one.

The line goes to the editor as `+LINE` only when the editor reads it as one:
vi, vim, gvim, view, rvim, nvim, nano, emacs, emacsclient, micro and kak, named
past any leading `NAME=value` words and one `env`. Every other editor gets the
file only, in every window the picker opens, so it never opens a file named
`+12`. The file only, too, when the command holds `;`, `&`, `|`, `<`, `>`, `(`,
`)` or, in `$VISUAL` or `$EDITOR`, a newline outside quotes, where sh may run another program: so
`nvim 2>/dev/null` opens at the top of the file. And when a `--` follows the
editor's name: vim, nvim and emacs read every argument after it as a file.

Keep it a **terminal** editor: it runs inside that new tmux window. On a touch
client (`@cockpit_is_touch`), two paths skip VS Code: `e` in the viewer and
opening a file from the file browser. They open `@cockpit_editor`,
else `$VISUAL` or `$EDITOR`, else nvim or vim, in a window of its own. A plain
click there follows the order below, VS Code included.

`@cockpit_editor` wins. After it comes VS Code, either as `code` on the `PATH`
or as the remote shim Remote-SSH and Coder install under `~/.vscode-server`,
and only where neither of those exists does the click fall back to `$VISUAL` or
`$EDITOR`. On a Remote-SSH or Coder host that is a change: with `EDITOR=nvim`
and no `@cockpit_editor` set, a click now lands in the VS Code window you are
already looking at, where it used to open nvim in a tmux window. Set
`@cockpit_editor nvim` to keep nvim. With no editor anywhere it says so plainly
rather than reporting a success that never happened.

## The list picker

`cockpit-tui pick` is the one list-and-filter component. It
replaces fzf wherever cockpit asked a person to choose a row.

```
printf 'main\tmain\nfeat/x\tfeat/x  Add x\n' |
    "$TMUX_COCKPIT_DIR"/bin/cockpit-tui pick --title Branches --fact api --header 'switch to' --preview notes.txt
```

`--fact` shows only in the border of a cockpit popup, dim after the title. In a plain window it is left out.

Rows come on stdin as `<key>TAB<display>`. A line with no tab is its own key and
display, and a line with no key is skipped. The chosen key is the only thing on
stdout. The screen is drawn on `/dev/tty` and keys are read from it, since stdin
is the rows and stdout is the answer.

| exit | meaning |
|------|---------|
| 0 | a row was chosen, and its key is on stdout |
| 1 | `esc` or ctrl-c, or no rows, and stdout is empty |
| 2 | a bad argument, an unreadable `--preview` file, no terminal, or a stdout that cannot be written |
| 10 | `alt-c` on a row, only with `--copy`, and its key is on stdout |

A screen built on `pick` whose letters are commands sets `Pick.filter` off: it then has
no search line, and letters, ⌫ and ^U type nothing, and `?` opens the keys (the saves picker, `s` saves).

`--copy` adds `alt-c` and its hint. Without it `alt-c`
does nothing. A `cockpit-tui` that predates the flag exits 2 with
`pick: unknown argument --copy`, which `tui_stale` (`scripts/lib/tui.sh`) reads as a stale binary.

`--preview <file>` is static text shown right of the list when the screen is 60
columns or wider (the first 64 KiB, no scrolling). Nothing mutates: the caller
acts on the key. Row, header and preview text have control characters stripped
before they are drawn, and drawn in `value`. Under 28x12 the
screen is the card "Make the window larger or rotate".

The screen is drawn in the shared frame (`chrome::Shell`). Its first row is `--title`. In one of cockpit's
popups the border says it, and there is no such row. The row lit and how many there are stand at the right end of the key line, as
`3 of 12`. A path too long for its row is cut in the middle.
On every screen the names of agents, sessions, accounts, templates, skills and MCP servers are cut at the
end, and branches, models and paths keep both ends. So does a setting's value, as it
may be a path. The dim part of a title goes by [what it is](#the-frame-of-popups-and-menus). There are two exceptions. The branch in a pane's border is cut at its end, and on the board sessions that would look the same when cut keep both ends.

The filter is a case-insensitive substring over the display text, never the key.
The picker is a text-entry screen: every printable key, `j` `k` `q` `g` `G` `?`
included, is a letter of the query, so the first letter of a name is never a
command. Ctrl and Alt chords are not letters.

| key | does |
|-----|------|
| letters | add to the search |
| `⌫` `^U` | delete a letter, clear the search |
| `↑` `↓` `^P` `^N` `PgUp` `PgDn` | move the selection (`chrome::scroll`) |
| `Home` `End` | first / last row |
| `Enter` | print the selected row's key, exit 0 |
| click | on a row: select it, and on the selected row: choose it. On a hint of the key line: that key |
| wheel | scroll the window three rows, the selection stays inside it |
| `F1` | the keys, and any key but a scroll key closes it. A text too long for the window goes on in the next line. `?` too where nothing is typed. A narrow key line shows four keys at most, and the others stand here |
| `esc` `^C` | close |

The key is bytes: rows are split on `\n` and the first tab as bytes and the key is
printed exactly as sent (a path need not be UTF-8). Only the display is decoded.
Input is read up to 8 MiB and cut at a line boundary, and the header then ends with
`(first N rows)`. Bidi and zero-width controls are stripped with the other
controls, so a row cannot show one name and print another. If stdout cannot be
written the exit is 2. A key line too short for `Enter open`, `F1 keys` and
`esc close` leaves out the last one first.

Mouse capture is on for the picker: a list you click is the
point of it. In each list, the board, the settings, the viewer and the info popup a click on a hint of the key line,
such as `esc close`, presses its key (#3238). A hint that names several keys, as `↑↓ move`, takes none. Hints that
just changed take no click for 300 ms, nor do the rows of a list that has just become another one. A click on a
hint, an answer or a button that takes two starts that wait too, and each further click in it starts it again,
so a burst of clicks counts as one. The panel and the question after a review keep the same rule
(`Wait::press`). A double click never answers the question that its first half brought up, and opens nothing in
a folder that it opened. The code that draws a hint or a row says where it is (`chrome::Drawn`), and a click is
looked up only there.

**stderr.** A line with a tab but nothing before it has no key and is skipped.
When that happens, `cockpit-tui pick` says so once on stderr, whatever else
happens: `cockpit-tui: pick: skipped 3 rows with no key` (`1 row` when it is
one). If every row was skipped there is nothing to choose, so no screen opens,
stdout is empty and the exit is 1.

**Reusing it.** `sessions` (and the branch picker) build on the same `Pick`:
`Pick::set_rows` swaps the rows of an open list and keeps the query and the
selection on the row with the same key; `Look` swaps the
key line's hints, each row's line and the empty-list text without
redrawing the screen; `Pick::keys` has the rows of the `F1` help; `Pick::entry` borrows the search line to ask for something
else; `Pick::list_pct` moves the divider when a preview sits beside the list;
`open_screen` and `screen` are the tty setup both pickers share.

## The branch popup

`prefix + b` (`@cockpit_branch_key`) and a tap on the branch on the border open a `cockpit-tui branch`
popup (#246). The keys, the preview and what the popup checks before it acts
are in [cli.md](reference/cli.md#cockpit-tui-branch).

If `cockpit-tui` is older than the plugin (it exits 2 with `unknown screen`),
the popup says so and names `make tui` (#276). It names `scripts/tui-fetch`
too for a binary below `TUI_MIN`, the only one an unpinned tui-fetch replaces (#1987).

### Click the branch to switch branch

Type to filter. `Enter` switches; `alt-Enter` creates a branch named by what you typed;
a remote-only branch becomes a local tracking branch. The list is most recent
first and writes `(here)` beside the branch you are on. A branch held by a linked
worktree carries `⑂`, and the worktree's name where the row has room: git would refuse it, so `Enter` opens that worktree
instead. It selects the pane already working there (the tree its board row
shows is inside it), an agent's pane before a shell, and opens a new window in
the tree when no pane is there. An agent pane with no session id counts by its
`@cockpit_dir`, else its launch dir, as in [review.md](review.md). The board's
row may show its transcript's tree. It never `cd`s a pane. The header says
`detached HEAD` when no branch is checked out. When git refuses a switch (a dirty
tree, say), or the worktree to open is gone, or needs a new window and can't be
entered (#1796), the popup stays open: the first line is the `✕` note above the
list, and the whole message takes the preview's place until the next key. With
`submodule.recurse` set, the popup's switch leaves each submodule where it was: run
`git submodule update` yourself (#1272).

The click target is the branch on the active pane's top border (a control
range, `control|3`, acting on release). When the border has no room for it, the
menu's Switch branch row stands in. The **path** beside it (`control|2`), the cockpit table's
`o` and the menu's Browse folder row open the pane's folder in the file browser (`Enter` views a file, `alt-e` edits it, see
[the path picker](#the-path-picker)).

With `@cockpit_statusbar off`, mark your own segments with the same ranges. See
[status-bar.md](status-bar.md#a-bar-of-your-own). A control range has a key of
its own, so it never takes over the click that selects a window.

## The frame of popups and menus

Cockpit's popups and menus have a blue border with round corners (#3238). It says the name of the open view in bold,
in the text's colour, and after it a dim fact, such as the folder. A name that is too long is cut at its end, and a window's number
or a program after it stays, as in `public-api-with-a-limit…:0` and `for build-of-the-sh… (zsh)`. A folder or a branch is cut in the middle. `@cockpit_popup_corners square` makes the corners square. On tmux
3.9 a popup is a pane of its window: tmux draws its corners square, and every client that shows the window sees the popup and can type into it.

What you set in tmux stays: a `popup-border-style`, `popup-border-lines`, `menu-border-style` or `menu-border-lines`
other than tmux's own counts for cockpit's windows too. A popup or menu of your own keeps its look. Cockpit reads
these when it loads. With `@cockpit_statusbar off` a popup still has cockpit's background, text and border colours, for
the light or the dark of your terminal, as the text in it is drawn for them (#3305). A `popup-style` of your own stays. A menu
keeps the colours of tmux's theme then, as tmux takes no format in a menu's style.

## The menus

### prefix + M: move a window between sessions

One row per other session, plus `New session…` which asks for a name. Stock
`prefix + .` moves the window but leaves you behind in the old session, and if
that window was the session's last, tmux destroys the session and detaches
you: you are out of tmux. This binding switches the client first, then moves,
so the emptied session is destroyed with nobody in it and you land on the
window you moved. A new session gets exactly the moved window, no placeholder
shell beside it. It starts in that window's work folder: the one the board
shows for its active pane, and the one `tm` would start a session in. When
that folder cannot be had (the pane is gone, tmux cannot read it, or the board
is refused), no session is made, nothing moves, and the status line of the client you
pressed the key on says `cockpit: session NAME wasn't made: <why>` until a key. `prefix + .`
is untouched for the "renumber to index N" case.

The Shift is optional: the menu's `Move window to a session…` row (`prefix +
a M`) opens it too. The row replays the key, so it follows `@cockpit_move_key`.

### prefix + a: the menu

One menu for the cockpit and the window: `prefix + a` opens it centred, and tapping `≡` at the
top left of the border opens it where you tapped. A tap or a click on a row of the tapped menu
does what the row says. The menu of `prefix + a` has its first row lit instead, for `Enter` and the
arrows, and takes no mouse: tmux gives a menu one or the other. The move menu does as the menu
it was opened from. Every row has its letter on screen: the board `w`, the panel `f`,
browse folder `o` (the pane's folder in the editor), switch branch `b`, new window `c`, split
right `\` and down `-`, move window `M`, rename window `,`, name this pane `n`, kill pane (kill
window on a single pane) `x`, full screen `e`, pane info `i`, the skills and MCP servers its
session used `u`, rename session `$`, the layout saves `l`, detach `d`, reload `R`, kill session
`Q`. The layout saves row opens the saves picker in a popup, as bare `tm -r` does at a terminal
(see [layouts.md](layouts.md#tm-and-layout-saves)). Kill pane, kill window and kill session ask
first.

The lit row of this menu and of the move menu has the accent colour, and with `NO_COLOR` and the
bar on it is white on grey. It comes with the menu, so
tmux's own `menu-selected-style` is not changed, and your other menus keep theirs.

The question says what closes, what still runs there and what is lost, the ones stopped with `^Z` or
running in the background too: `Kill server?` with what it does now, or `Kill session api?` with
`3 agents close, ! 1 waiting for you, ● 1 is running, 1 is stopped`
([What a kill ends](board.md#keys)). A popup asks it, with a row for each answer:
`No, go back`, which is lit, and `Kill server`. `y` kills, as `↓` and `Enter` do. `n`, `esc` and `Enter` on
the first row change nothing. A tap lights a row, and a second tap on it answers. A client too low for
the popup gets the question on its status line, with `(y/n)`. A window that another session has too
stays open there with its agents, and the question says so:
`No agent closes.` and `2 windows stay open in another session.` (#3050). A read that takes longer than a moment
says `checking what runs in the pane ...` first. At the `y` cockpit reads again, and asks again,
as `This changed meanwhile: ...`, when the kill would end something else by then. So over a loop in a shell,
whose program changes all the time, it can ask more than once. The kill goes to the pane or the
session the menu was opened on. The status line says as much of it as has room, `3 agents close.` or
`Any unsent text is lost.` at the least, and cuts a long name first. Where cockpit cannot read what runs there, or its binary is missing or older
than the plugin, the question says `It may hold other agents, cockpit cannot tell.`, and a `y`
still kills. When tmux itself does not answer, nothing is asked or killed, and a line says so.

A pane's question also names each other program in it, as `It runs top.`: the jobs of
its shell, running or stopped, or the program that the pane was started with.

The `[x]` on a pane's border asks the same question (#3011). It closes a floating pane at once when
its program has ended, or when it holds an idle shell: one that waits at its prompt, with no job
running or stopped. Cockpit tells the prompt by the terminal's line mode, which bash, zsh and fish
switch off there. dash and `bash --noediting` do not, so it always asks about them, and so it does
where no `/proc` lists a process's children, as on macOS. It also asks about a shell that was started
with an argument that is no option: a script, a command, or an option's value, as in
`bash --rcfile F`. These look like a prompt, so the pane closes at once: a command typed and not
sent, `read` in fish, and a builtin that reads single keys or edits a line, as `read -n 1` and
`read -e` in bash and `read -k` and `vared` in zsh. So does such a read in a script that the shell's
arguments do not show, as in `fish --command=...`.

Name this pane gives a pane a name of its own, its `@cockpit_role` (#1408): 1 to 32
ASCII letters, digits, `-`, `_` or `/`, starting with a letter or digit. `:` and `.` are
refused, since tmux reads them in a target. The status line of the client you opened the menu
on says a refusal, as it does for a session or a window. A name another pane of the same project holds is refused,
and the line names that pane: `API`, `a-pi` and `a_pi` are the same name as `api`. An empty name clears it. The name goes to
the pane that is current when you press Enter. No pane has a name by default, and none is
numbered. `cockpit-tui pane <name>` finds it again, and `cockpit-tui pane <project>/<name>` one of
another project (#3110).
The board and the pane's border then show the name before the title, and its window's tab the name alone.
A `/rename` inside Claude Code gives the pane a name the same way, at the next prompt (#3151,
[states.md](reference/states.md#a-session-has-its-panes-name)).

A pane you did not name has a name and a description from cockpit, from the session's title or the folder,
by the end of its Claude's first turn (#3112). No Claude is asked for them (#3230). A Claude can name its own pane with
`<plugin>/scripts/cockpit-msg name <Name> "<description>"` (#3064), and its own
replaces cockpit's. Such a name goes when that Claude ends. To have a Claude name its pane,
give it the command yourself. A name you typed is never replaced by one,
and an empty name typed here lets the agent name the pane again. The description says what it does
now, and the border and the board show it after the name, in place of the session's name. The
agent can describe a pane you named too. After the description it can name up to 4 PR or issue numbers, which
[the board](board.md) shows.

Cockpit asks a Claude for a new description when the one it wrote is 30 minutes old or the branch has changed, but only
at a prompt in auto mode or with permissions bypassed (#3404). In Claude Code's other modes the command would stop the
agent to ask you, or be refused, so there a description that a Claude wrote can go out of date. Cockpit does not see an
allow rule of yours, so that stays so with the rule `Bash(<plugin>/scripts/cockpit-msg name *)` in
`permissions.allow`, which ends the question when you tell a Claude to run the command. Cockpit does not change your
permission settings. Run `install.sh --hooks` once more to get the note with the pane's name after a compaction too.

A row is there only when nothing on screen does its job: Browse folder and
Switch branch appear when the border has no room for the path or the branch
(or `prefix + e` hid it), and the splits are left out on a touch client and on one under 25 rows, where
the menu's last rows would be cut off.

A row for a plugin key replays that key, so a rebound key moves its row and an
`off` key drops it. `@cockpit_menu_key` rebinds the menu, `off` disables it. Moving it
gives the old key its stock binding back. Stock `a` is unbound.
