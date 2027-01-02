# Status bar, borders and tabs

tmux-cockpit draws its own status line and pane borders (tmux 3.8). It uses
native formats only: on a redraw, no shell runs except for an ssh pane's path.
The formats live in `scripts/lib/statusbar.conf`, and `cockpit.tmux` sources
that file when the plugin loads. Nothing is drawn for a state when nothing is
happening.

## What is where

```
── ≡ ─ cockpit  ! elsewhere ─────~/src/api ⎇ feat/jwt   [z]  ┬── ! Allow Bash: rm -rf .next? ───
⋮
 1 Rotate the JWT signing key !  2 docs  3 Terraform plan ✕  4 Weekly notes ✓ ◆  5 logs
```

- **The bottom line holds only the window tabs.** Each tab shows the
  window's worst agent state: `!` waiting for you, `✕` failed, a green `●` works, a yellow circle when the turn ended and something it started still runs, `✓` done, `·` idle.
  The circle goes by the time since the turn ended, or since the newest of that work began where that is later: `●`, `◑` from 3 hours on, `○` from 5.
  The `!` blinks, and so does an empty circle, here and in the border, until you open that pane. This is the terminal's own blinking: one that
  does not show it, as some on a phone, keeps the signs steady. A tab with an unread review also shows `◆`. The current tab's
  number is in the accent colour.
- **`NN%` on a tab, in orange,** once the window's agent has filled 80% of its context
  (`@panestate_ctx`, written by `scripts/agent-context` as Claude Code's
  `statusLine`). It goes on top of the label, and the tab budget takes every
  gauge's cells off the room the tabs share. A compact tab shows it too. With a panel in
  front, the tab has the gauge of the pane under it, up to 30 s late.
  A cut label never leaves a space before its `…`.
- **`<` or `>` at an end of the row** where it is wider than the screen. A red `!` beside it says that an
  agent in a window on that side is waiting for you, and if none does, `✕` says that one has failed (#3101). On
  touch the mark stands beside `‹` or `›`. It can stand beside a tab that shows the same mark.
- **The top border, at the top-left pane (or the zoomed pane), shows the
  corner:**
  - `≡`, which opens the menu. While the tmux prefix is held it turns into a
    reversed accent block of the same width, so you can see the prefix is on;
  - the session's [number](#session-numbers) and its name, which opens the sessions screen;
  - `! elsewhere` while an agent in another session is waiting for you. If none does
    but one has failed, it shows `✕ elsewhere`.
- **The active pane's border shows, on the right:**
  - the path;
  - the branch;
  - on a split window, `[z]` (`[u]` while zoomed).
- **On its left, after the corner, it shows the pane's name and description** when it has one of
  them (#3064), in what the path and the branch leave, and nothing under 8 columns.
- **A floating pane's border ends in `[x]`,** active or not, and a click on it closes that pane
  (#3011). An idle shell, or a pane whose program has ended, closes at once. Anything else asks
  first, as the menu's [Kill pane](pickers-and-menus.md#prefix--a-the-menu) does. On a narrow pane
  the `[z]`, then the words and then the state's mark make room for it. A pane under 6 columns has
  none.
- **A pane that waits shows `! <question>`.** The question comes first: the
  branch, and then the path, get only the room it leaves.
- **Other panes show their state glyph and title, dimmed,** after the pane's
  name when it has one.
- **`▣ panel` says that the pane's panel is open,** with what its call does
  ([the panel](panel.md)).
- **Kill pane and Kill window are menu rows,** each with a confirm that names every
  agent it ends ([The menu](pickers-and-menus.md#prefix--a-the-menu)).

The layout is the same on every device. A touch client
(`@cockpit_touch on`, or unset and under 100 columns) adds:

- `‹` and `›` at the ends of the window line;
- tabs at least 5 cells wide;
- a padded corner on a pane at least 40 columns wide.

The panel opens with its big buttons there too ([On a tablet](panel.md#on-a-tablet)).

## Session numbers

Each session has a number from 1 to 9 (#3287). It stands before the session's name on the border and in the
[sessions screen](layouts.md#tm-and-layout-saves). A new session gets the lowest number that is free and keeps it
until it closes. The first load numbers the sessions that are open, the oldest first. While nine sessions have the
nine numbers, a tenth has none and shows none. A reload gives it one that is free by then.

`prefix 0`, a session's number and a window's number open that window: `prefix 0 2 5` is window 5 of session 2. While
`prefix 0` waits, the bar lists the sessions with their numbers. The session's number opens it at once, so the
window's may be left out. That wait ends after 2 seconds, and the one for the session's number after 5, so a digit
typed later is text again. Any other key ends it too: after a session's number it goes to the pane, or does what you
bound it to in the root table before cockpit loaded, and before one it is dropped, as after `prefix`. A click on the
bar only ends the wait. A number that is not there moves nothing, and the bar says so.

`prefix 0` is tmux's own key for window 0. So cockpit takes it only where `base-index` is not 0 when it loads,
where you have not bound it yourself, and where no other key of cockpit's is on it. When you take another key of
cockpit's off `0`, the second reload gives it to the numbers. `@cockpit_go_key` sets another key, or this one anyway,
and `off` leaves it to tmux. `prefix 1` to `9` are tmux's, as before.

A bar or a script of your own reads the number from the session's option `@cockpit_num`.

## Options

Set these before the plugin's `run-shell` line. `@cockpit_statusbar` and
`@cockpit_menu_key` are read when the plugin loads. `@cockpit_touch` and
`@cockpit_icons` are read on every redraw, so a change shows at once. A screen
reads the icons when it opens.

| option | values |
|---|---|
| `@cockpit_statusbar` | `off` leaves your status line, borders and window names alone. After a change, a reload puts back what each option held before cockpit set it, but for one you set since (#3114). When an older cockpit drew the bar, or a first load was killed midway, there is no record of the old values, and `off` needs a tmux restart |
| `@cockpit_touch` | `on`, `off`, or unset (auto: under 100 columns) |
| `@cockpit_icons` | the menu and branch icons: unset `≡` `⎇`, `ascii` `=` `git:`, `nerd` U+F0C9 U+E0A0. It sets the signs and borders of the board, the panel and the popups too. The state signs have letters and marks of their own under `ascii`: `!` `x` `@` `o` `.` `+` `-`, and `*` for a review |
| `@cockpit_menu_key` | the menu's key, `a` by default. `off` binds none |

## Colours

The palette is a set of roles. Each role is a hex option with a dark and a
light value. Set any of them before the `run-shell` line to override it.

| role | dark | light | used for |
|---|---|---|---|
| `@thm_bg` | `#16181d` | `#f7f7f5` | the status background |
| `@thm_fg` | `#e6e4df` | `#1b1e24` | text |
| `@thm_surface` | `#2a2f3a` | `#e1e5ec` | the current tab, tmux's messages and prompts, and the bottom line of a review. The windows take this colour too, until you give them one of their own |
| `@thm_window` | unset | unset | menus, popups, the panel. Unset, they have your own `@thm_surface`, or `#16181d` when you set none. In light it is the same with your own `@thm_surface_light`, or `#f7f7f5`. A raised colour set to exactly its default counts as not set |
| `@thm_dim` | `#9097a3` | `#5c626c` | other tabs, the path, idle |
| `@thm_accent` | `#6cb6ff` | `#0a5fc2` | the session name, the branch, the active border, `◆`, the held-prefix ≡, and in tmux's copy mode the found word you are on and the mark |
| `@thm_needs` | `#ff5f6d` | `#c4122f` | `!` and `✕`: who waits for you, and what failed |
| `@thm_error` | `#ff9e3d` | `#9a4c00` | `⚠`: a limit or a context that runs low, on the screens and the Claude toolbar, a tab's `NN%`, and a line that warns |
| `@thm_running` | `#5fd38d` | `#1d7439` | the green `●`, the used part of a limit's bar, and what was added or went well |
| `@thm_behind` | `#e6c84f` | `#806200` | the circles of what still runs, and `quiet 14m` |
| `@thm_done` | `#9097a3` | `#5c626c` | `✓` |
| `@thm_review` | `#5fd3d3` | `#00737a` | tmux's marked pane, and code inside a line of an answer in the panel |
| `@thm_sel` | `#2f5d8f` | `#98b8e0` | the text you mark in the panel and in tmux's copy mode, the words a search finds there, the lines you select in the viewer, the lit row of tmux's lists |
| `@thm_faint` | `#717885` | `#7c828c` | cockpit-tui's frames and separators. Of text only the file names git ignores, and an account's name until its login is checked: 4.0 / 3.6 on bg, the same on window |
| `@thm_code_text` | `#cad3f5` | `#4c4f69` | what is none of the others, in code that the viewer and the panel show |
| `@thm_code_keyword` | `#c6a0f6` | `#8839ef` | a word of the language, as if or return |
| `@thm_code_string` | `#a6da95` | `#40a02b` | text in quotes |
| `@thm_code_number` | `#f5a97f` | `#fe640b` | a number |
| `@thm_code_comment` | `#6e738d` | `#6c6f85` | a comment |

The five `@thm_code_*` colours are Catppuccin's, Macchiato in the dark and Latte in the light. The review
takes its colours from the same sets, but may give a word another one of them. Some stand out less from
the background than cockpit's other text does. A comment on a light terminal is darker here than in the
review, where it is too weak to read well. All text in the lines
you mark is in `@thm_fg`, as no other colour can be read on `@thm_sel`.

tmux's own messages, prompts and copy mode are yellow as tmux ships them, which is the colour of an agent that left something running. With
cockpit's bar on they have cockpit's colours (#3238): a message and a prompt are text on
`@thm_surface`, an error of cockpit's is `@thm_needs` there (what kept it from doing what you asked), marked text and what a search finds are on `@thm_sel`, and the match you are on and the mark are
`@thm_accent`. Without colours all of them are reversed, and the match you are on is underlined too. The options are
`message-style`, `message-command-style`, `mode-style` and four of copy mode, `copy-mode-match-style`,
`copy-mode-current-match-style`, `copy-mode-mark-style` and `copy-mode-current-line-number-style`. Each
is set only while it holds tmux's own value or the one that cockpit set last, so one that you set
stays, before or after cockpit loads. To have tmux's yellow, set it after
the plugin's `run-shell` line. tmux does not say which client a prompt or copy mode is drawn for, so with a light and a dark
terminal on one server both have the light pair there.

The light values are the same names with `_light` added, for example
`@thm_needs_light`.

tmux 3.8 has ten theme colour slots, and the plugin points each one at a role
(`dark-theme-red` reads `@thm_needs`, and so on). That gives each client its
own light or dark set:

- An unknown terminal background counts as dark.
- The current tab's fill, `@thm_surface`, has no slot, as the ten are taken. Its format picks the light or the dark
  value as tmux picks the set for that client. Where the slots hold no role, on 16 colours, with `theme terminal` and
  with `NO_COLOR`, the tab has the fill of the menus.
- tmux draws the track of a pane's scrollbar and the frame of its tree's preview on `@thm_window` too.
- tmux reads a slot again when cockpit's settings screen changes a colour, and at a reload. After a plain
  `tmux set -g` the tab's fill changes at once, and the other colours at the next reload.
- `set -g theme terminal` turns the slots off and uses the terminal's own
  colours.
- When the environment sets `NO_COLOR`, every slot is set to `default`. With the bar on, the
  lit row of cockpit's menus is then white on grey, as a menu can show it with nothing but a colour.
- With `@cockpit_statusbar off` the plugin leaves the slots alone, so tmux's
  own (or yours) stay.
- On a 16-colour client the slots fall back to ANSI: a warning is magenta, so it
  never shares yellow with the circles.
- The board and the pickers run in popups, which cannot ask the
  terminal. They take the set from the most recently active client (the one
  whose key or click opened the popup): the light one when tmux draws that
  client in it, by the terminal's own report (mode 2031 or DSR 996) or by its
  answer to a background query (OSC 11), and the dark one otherwise.
  A popup that a hook or a script opens while you type on another client
  follows that other client. A popup whose read of the theme options tmux does not
  answer draws the shipped colours, and the log (`COCKPIT_LOG`) says so.
- A light terminal that tmux cannot detect needs `set -g theme light`, or
  `Light or dark` on the settings screen under `tmux` (#3183), and
  `theme light` or `theme dark` forces that set on the popups too. Under
  `theme terminal` they keep the dark set.

## A bar of your own

With `@cockpit_statusbar off`, the plugin still publishes these options:

| format | gives |
|---|---|
| `#{E:@cockpit_where_path}` | the pane's path with `~` for home, or the ssh destination |
| `#{E:@cockpit_where_branch}` | the pane's branch, blank in an ssh pane |
| `#{E:@cockpit_fleet}` | `!N ✕N ◆N ✦N`: agents waiting, failed, and unreviewed, and background subagents running (hidden in touch mode), across every session. It is empty when none |

A format that tmux expands without time, such as `list-panes -F`, shows a HOME that holds `%` as its full path.

Some ranges you can mark with `#[range=control|N]…#[norange]`:

- `control|2` opens the pane's folder in the editor;
- `control|3` opens the branch popup;
- `control|1` opens the menu;
- `control|0` opens the sessions screen.

`4` to `6` are free for you. tmux uses `7`. `8` is `[z]`: cockpit takes it from tmux, and it acts
when you let go, on the pane you pressed. If you bind the root `MouseDown1Control8` or
`MouseUp1Control8` yourself, your binding stays. `9` is `[x]`: cockpit takes it from tmux on any pane's border, replaces a root
`MouseDown1Control9` of your own, and asks as above. Only a floating pane with an idle shell, or
whose program has ended, closes with no question.

```tmux
set -g @cockpit_statusbar off
set -g status-right "#{E:@cockpit_fleet}#[range=control|2]#{E:@cockpit_where_path}#[norange] #[range=control|3]#{E:@cockpit_where_branch}#[norange]"
run-shell '~/.tmux/plugins/tmux-cockpit/cockpit.tmux'
```

The branch is a pane option the hooks write (see below), so `status-interval`
can stay at the default.

`#{E:@cockpit_fleet}` counts **window slots**, not distinct panes. A session
made with `tmux new-session -t` is a second *view* of one set of windows, and
`link-window` puts a single window in two sessions. Either way a shared blocked
pane is counted once per view. So the count can read high on a grouped setup,
never low. The board and `prefix u` take each pane once. The board shows a shared pane
under the first of its sessions that tmux lists, and `where` in `cockpit-tui --json`
names that one.

The counts are written by `scripts/agent-state` at each state transition, and
by hooks when a window moves, a pane is killed or exits, or a session closes,
never on a redraw.

### Moving from the `#{agent_*}` tokens

Nothing rewrites these tokens, so they print as literal text.

| old | new |
|---|---|
| `#{agent_where_path}` | `#{E:@cockpit_where_path}` |
| `#{agent_where_branch}` | `#{E:@cockpit_where_branch}` |
| `#{agent_fleet}` | `#{E:@cockpit_fleet}` |

If you used the plugin's catppuccin setup, delete all of it:

- the `source -F …catppuccin*.conf` lines;
- every `@catppuccin_*` option;
- the `@thm_*` overrides (catppuccin names such as `@thm_red`, `@thm_peach`
  and `@thm_overlay_0` are not read);
- `status-left` and `status-right`;
- `status-interval 2` and the `refresh-client -S` hooks;
- the `pane-border-*` block;
- `window-style` and `@cockpit_blocked_bg`;
- the example's `bind m display-menu`. The plugin leaves stock `prefix m`
  (mark pane) alone, and `prefix a` is the menu.

## Tab labels

A pane with a name of its own (`@cockpit_role`), from its Claude or from the menu's Name this pane, shows that
name alone on its window's tab, a shell's pane too: `2 PanelBuilder ●`. What it does now is always on
the board, and on its border, at the top, when that is not hidden and has room. With the panel in front, the tab
keeps the name of the pane under it. The rest of this part is about a pane with no name.

For an agent pane the tab shows the **session's name**, not the window name: the
`@cockpit_title` cockpit's status line writes from Claude Code's `session_name`
([reference/states.md](reference/states.md#context-fill-and-usage-the-statusline)).
So with several agents running you see what each is working on instead of three
tabs all reading `claude`:

```text
 Color scheme for code … ●     Openvpn setup with voi… ·     build
```

A Claude that described its work with `cockpit-msg name` (#3064) shows that text, `@cockpit_desc`, in
place of the session's name. The border and the board do so for a pane with a name too, after it
([reference/states.md](reference/states.md#a-pane-an-agent-named)).

An agent with neither shows its **folder's name**: `@cockpit_folder`,
which the session hook publishes from the folder `cockpit-tui workdir` names, else
the last part of the pane's current path. A linked worktree shows its own folder's
name, not its main checkout's. The hook publishes it when the agent moves or a
session starts, and `agent-state dir` when a folder is set by hand ([review.md](review.md)).
The border and the board show the same name: the board reads the
tab's own format, `@cockpit_agent_name`, which holds the order once. With another agent in
front of the claude the name speaks of, the tab and the border show the folder's name instead
(`@cockpit_front_name`). The tab counts a
pane as an agent's by `@cockpit_is_agent`, its command against the agent list, and
the board by its own test, which also counts `@panestate` and the process tree. So a
crashed agent whose pane keeps its state, or one behind a wrapper the list misses,
shows its window name on the tab and its agent name on the board.

With another agent in front than the claude whose hooks wrote the pane's state, as a codex started
after ^Z, the bar and the session picker show none of that state, its title or its
gauge (`@cockpit_lent`, #3009). A claude that waits for an answer still shows, as
`! claude: <its ask>`, also behind a shell or a pager (#3036). A tab's glyph and the counts follow at the next hook write or window event, as
tmux tells no hook that a pane's command changed. Behind a shell the bar shows nothing else of a claude.

A pane that runs no agent shows its window name on the tab and its command on
the border. `pane_title` never shows: a program sets it to anything, and most
agents but Claude leave it at the host name. A name too long for its tab is cut at
the end, so it keeps its start. Each tab but the current one gets an equal share of the row. The messages say the program of a pane beside
the active one, in a window tmux names after that one.

tmux names a window after the pane's own name (`@cockpit_role`), as `Builder`, and as
it did before when the pane has none (#3064). The plugin sets tmux's
`automatic-rename-format` for it. With a panel in front, the name is that of the pane under it.
tmux works a name out when the window's active pane prints, so a load shows in an idle window at its next output.

- A window you named, with `rename-window` or `new-window -n`, keeps its name, as tmux
  names no such window. `set -wu automatic-rename` gives it back to tmux.
- A format of your own is left alone.
- With `@cockpit_statusbar off` cockpit sets none, and a load puts back the one from before.

The border of a pane with a name shows it before the title, `name · title`, a shell's pane too. The name never
takes the title's place there, and the two are cut together. The tab and the border read it
as a tmux format, which also reads a window's or the server's `@cockpit_role`.
Cockpit sets neither.

The tab is drawn **inside tmux**, so it works regardless of the outer
terminal. `examples/full.tmux.conf` ships with `set-titles off`. An agent
retitles constantly, and forwarding each change out as an OSC title sequence
(they do not coalesce like cell redraws: measured 609 titles, 27KB/3s under a
storm) stalls Windows Terminal's draw loop until its tmux client freezes. The
in-tmux tab above is unaffected. To let the outer window title track the label
on a terminal that coalesces fine (Ghostty, kitty, iTerm2), uncomment the two
`set-titles` lines in that file.

## Path and branch: `tmux-where`

`scripts/tmux-where`: `pane_current_path` is tmux's **local** view, so a pane
sitting in ssh reports this machine's path and git branch. This prints the ssh
destination instead, and the bar's format blanks the branch. It exits early on
`#{pane_current_command}` so the common case costs nothing.

It also names a linked **git worktree**, since a branch alone is ambiguous when
you run several agents across worktrees of one repo:

```text
 main                    a normal checkout
 feat-api ⑂api-work      the same repo, linked worktree "api-work"
```

Branch and worktree come from reading `.git/HEAD` directly, with **no `git`
process at all**, since a repo's HEAD is a one-line file. The branch is not read on a
redraw: hooks run `cockpit-tui bar-branch` on a focus change, a new window or
split, and a shell prompt (OSC 133), and it writes the pane's `@cockpit_branch`
only when the branch changed (#2467). The branch is the one of the pane's work folder,
the folder `cockpit-tui workdir` names: for an agent whose tool calls reached another
git tree in the last 600 s, that tree's branch, not the launch folder's. The walk up
to `.git` stops at a `.git` file that names no repo, as git's does. A detached HEAD
shows `@` and 7 characters of its sha. A reftable repo's HEAD names no branch in its
file, so there alone git is asked. A folder outside a repo, or whose name is not
UTF-8, clears the branch. A pane gone before the read, a read tmux fails, or a pane
with no folder at all (a dead pane with no cwd) writes nothing. A missing board, or
one built before `bar-branch`, runs no push: the load clears every pane's branch and
says so once, so no label stays on to name the wrong branch. The path is a native
format. Only an ssh pane runs `tmux-where` on a redraw, to name its destination.

The one deliberate difference from `git rev-parse` is that this ignores
`safe.directory`: for a status bar, labelling the directory you are sitting in
is the wanted behaviour.
