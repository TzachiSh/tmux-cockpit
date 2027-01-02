# Options and environment

Every setting of cockpit in one table, the options that need more words, and the environment
variables cockpit-tui reads. Then the keys and the options that rebind them, the review options, the
popup size, agent names, the hook trace and the plugin switches. The account options are on [accounts.md](../accounts.md).

## Options

Set these before the plugin's `run-shell` line, like every other cockpit option. `cockpit-tui settings`
lists every setting with its value now, its default and what it allows ([cli.md](cli.md#cockpit-tui-verbs)).
The menu's `Settings…` row (`prefix + a s`) shows the same in groups, searches them as you
type, and changes and resets them.

### Saved settings

A value in `$XDG_CONFIG_HOME/tmux-cockpit/settings.json`, else under `~/.config`, comes back after a tmux
restart and wins over `tmux.conf` (#3129). Every tmux server of yours reads the same file.

`cockpit-tui settings set <option> <value>` saves a value, and it counts at once or as the answer says.
`settings reset <option>` takes it out again ([cli.md](cli.md#cockpit-tui-verbs)). The file can also be written by
hand:

```json
{"schema": 1, "set": {"@cockpit_panel_key": "g"}}
```

- Each load of the plugin reads it before any option, so a change in the file counts after `prefix R`. A line
  below `run-shell` in `tmux.conf` still wins.
- A colour set by tmux alone, as with `tmux set -g @thm_bg`, reaches the bar and the borders at the next `prefix R`.
  Only the current tab takes its `@thm_surface` at once.
- A `set` or `reset` also gives every other saved value its place again, as a load does. A second tmux server
  gets the change at its next load.
- Take a value out, and the next load gives the option what `tmux.conf` had, or its default. Two limits: a line
  deleted from `tmux.conf` is known until tmux restarts, and when `tmux.conf` gets the very value that is
  saved, the older one comes back until the next `prefix R`.
- A value that `cockpit-tui settings check` would call wrong, one over 1000 bytes, an empty one for a setting that
  has a default, a name that is no setting, and the two download settings are left out. The load names them, and the others count.
- `set` and `reset` refuse a change that puts two settings on one key. Written by hand, both are set, and only one
  of them works: `cockpit-tui settings check` names them.
- The file is the one of the tmux server's own environment, also when a shell in a pane has another
  `XDG_CONFIG_HOME`.
- Nothing in the file counts, and the load says why, when it is no JSON, has a newer schema, is a link, belongs to
  another user or can be written by others (`chmod 600`), or its folder is so (`chmod go-w`). The options stay as they are, and cockpit never
  overwrites it.
- An `XDG_CONFIG_HOME` that is no full path does not count. `~/.config` is read, and the load says so.
- With `cockpit-tui` missing, or silent for 2 seconds, `tmux.conf` counts and the load says so.

### Export and import

`cockpit-tui settings export <file>` writes the changed settings to a file, and `cockpit-tui settings import
<file>` takes them from one, on another computer or after a reset (#3166). On the settings
screen both are under `More`. The file has the form above.

- The export has each setting whose value is not its default, also one from `tmux.conf`, and each saved one. It
  never replaces a file that is there.
- The import lists each old and new value and asks. Nothing is written before the yes, and what was listed is
  what is written. It needs a terminal to ask on.
- It adds to the saved settings: one that the file does not name stays as it is.
- `@cockpit_editor` is a command that cockpit runs, so it is shown whole and has its own question.
- The two download settings, a value that looks like a secret, a wrong value, an unknown name and a key that
  another setting has are left out, each with the reason. The rest can still be imported.
- Of a file from a newer cockpit, it offers what this one knows.
- `@cockpit_pool` holds the names of accounts. The same name can be another login on another computer.

## Every setting

A test keeps this part the same as the table in the code. Change a row in `tui/src/settings.rs`, then write
the page with `COCKPIT_WRITE_DOCS=1 cargo test --manifest-path tui/Cargo.toml the_options_page`.

<!-- settings -->

### Keys

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_menu_key` | `a` | **Menu.** Opens cockpit's menu. | a tmux key name, or off | after a reload |
| `@cockpit_board_key` | `w` | **Board.** Opens the board. | a tmux key name, or off | after a reload |
| `@cockpit_panel_key` | `f` | **Panel.** Opens the panel on the pane. | a tmux key name, or off | after a reload |
| `@cockpit_sessions_key` | `s` | **Sessions.** Opens the list of sessions. | a tmux key name, or off | after a reload |
| `@cockpit_go_key` | `0` | **Open by number.** Opens a session by its number, then a window by its number. Unset, it is 0 when base-index is not 0. | a tmux key name, or off | after a reload |
| `@cockpit_jump_key` | `u` | **Next that waits.** Opens the next pane that waits for you, or that has a review to send or to read. | a tmux key name, or off | after a reload |
| `@cockpit_review_key` | `r` | **Board, second key.** Opens the board too. There r reviews an agent's changes. | a tmux key name, or off | after a reload |
| `@cockpit_info_key` | `i` | **Info.** Opens the info screen of the pane. | a tmux key name, or off | after a reload |
| `@cockpit_branch_key` | `b` | **Branches.** Opens the branches of the pane's repo, where you switch to one. | a tmux key name, or off | after a reload |
| `@cockpit_start_key` | `q` | **Accounts.** Opens the accounts, where you start Claude on one of them. | a tmux key name, or off | after a reload |
| `@cockpit_move_key` | `M` | **Move the window.** Moves the window to another session, or to a new one. | a tmux key name, or off | after a reload |
| `@cockpit_fullscreen_key` | `e` | **Full screen.** Hides the bar and the borders of the session, and shows them again. | a tmux key name, or off | after a reload |
| `@cockpit_reload_key` | `R` | **Reload.** Loads the tmux config and cockpit again. | a tmux key name, or off | after a reload |

### Bar and look

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_statusbar` | `on` | **Cockpit's bar.** Cockpit's status bar, borders and window names. Off gives you back your own. | on or off | after a reload |
| `@cockpit_touch` | `auto` | **Touch.** Bigger places to tap on the bar and the borders, and the panel's big buttons. Auto is on a terminal under 100 columns. | on, off or auto | at once |
| `@cockpit_icons` | `unicode` | **Icons.** The signs and borders of the board, the panel and the popups, and the signs of the menu and the branch on a pane's border. The Claude toolbar takes them with its next line. | unicode, ascii or nerd | at once where tmux draws it, and on a screen when it opens again |
| `@cockpit_agents` | `^(claude\|codex\|aider\|cursor\|opencode\|gemini\|crush)$` | **Agents.** The commands that count as an agent. | ^(a\|b\|c)$, each a command's name | after a reload |

### Popups and files

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_popup_width` | unset | **Popup width.** The most columns a popup takes. Each fits its screen, and none is made too small to use. | columns or rows from 3, as 100, or a share from 3% to 100% | at the next popup |
| `@cockpit_popup_height` | unset | **Popup height.** The most rows a popup takes. Each fits its screen, and none is made too small to use. | columns or rows from 3, as 100, or a share from 3% to 100% | at the next popup |
| `@cockpit_popup_corners` | `round` | **Corners.** The corners of popups and menus. Square is for a font without the round signs. Lines you set in tmux stay. | round or square | after a reload |
| `@cockpit_board_window` | `off` | **Board in a window.** Opens the board of the board key in a window, not in a popup. | on or off | after a reload |
| `@cockpit_board_return` | `on` | **Back to the board.** Brings the board back after an action that left it. Off, only a refused action does. | on or off | at the next action |
| `@cockpit_board_github` | `on` | **GitHub on the board.** An open board asks GitHub every 2 minutes, with your gh login, for the state of the pull requests and issues it shows. Off, it asks nothing. | on or off | at once |
| `@cockpit_review_window` | `off` | **Window, second key.** Opens the board of the second key in a window, not in a popup. | on or off | after a reload |
| `@cockpit_md_view` | `on` | **Cockpit's viewer.** Shows a clicked markdown file, and any file you view in the file browser, in cockpit's viewer. Off opens it in the editor. | on or off | at the next click |
| `@cockpit_editor` | unset | **Editor.** The command that opens a file. Unset, it is VS Code when it is installed, else $VISUAL, else $EDITOR. | a shell command, run as it is written | at the next file |

### Panel

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_panel_mode` | `auto` | **Panel layout.** Tablet has bigger buttons, for a finger. Auto is tablet where the bar has its touch buttons, and under Termux. | auto, pc or tablet | at the next panel |
| `@cockpit_panel_effort` | `medium` | **Panel effort.** How hard the panel's Claude thinks. More costs more. | low (an explanation reads no files), medium, high, xhigh or max | at the next panel |
| `@cockpit_panel_model` | `auto` | **Panel model.** The model the panel starts on. More in the panel picks another. | auto (haiku or sonnet, by the kind of call), haiku, sonnet or opus | at the next panel |
| `@cockpit_panel_timeout` | `120` | **Panel time limit.** The seconds a panel call may take. A call that reads files, a question about code and "Reuse it" have fixed limits of their own. | a whole number from 1 to 3600 | at the next panel |
| `@cockpit_panel_history_keep` | `50` | **Prompts kept.** How many of the newest written prompts the panel keeps. A lower number deletes the oldest. | a whole number from 1 | at the next panel |

### Accounts

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_switch` | `key` | **Switch accounts.** Who moves a pane to another account when its own is at its limit. Key is you, with m on the board. Auto is cockpit: a pane that works moves at the end of its turn, an idle one as soon as its account is at the limit. | key or auto | at the next limit or end of a turn |
| `@cockpit_pool` | unset | **Accounts to use.** The accounts a switch may use, the first one first. Unset, no pane is switched. | names of accounts, with spaces between | at the next switch |
| `@cockpit_warn_5h` | `10` | **Warn at, 5 hours.** The accounts, the toolbar and the board warn from this share used of the 5-hour limit. The option holds the share that is left: 10 left is 90% used. | a whole number from 0 to 100 | at the next line of the toolbar, or opening of the board or the accounts |
| `@cockpit_warn_7d` | `3` | **Warn at, week.** The accounts, the toolbar and the board warn from this share used of the weekly limit. The option holds the share that is left: 3 left is 97% used. | a whole number from 0 to 100 | at the next line of the toolbar, or opening of the board or the accounts |

### Saved layouts

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_layout_interval` | `15` | **Save every.** The minutes between two timed saves of the layout. | 1 to 999999, or off | at the next check of the poller |
| `@cockpit_layout_keep` | `50` | **Saves kept.** How many of the newest layout saves stay. Of the older ones, one an hour for a day and one a day for a week stay too. A lower number deletes the others. | a whole number from 1 | at the next save |

### tmux

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `mouse` | `on` | **Mouse.** Taps and clicks on cockpit's bar, on a pane's border and on a path. In a popup they work without it, and the keys always do. A session with a value of its own keeps it. | on or off | at once |
| `status` | `on` | **tmux's bar.** The status bar that cockpit draws in, with the count of agents waiting for you. A number is how many lines it has. A session with a value of its own keeps it, as one in full screen does. | on, off, 2, 3, 4 or 5 | at once |
| `automatic-rename` | `on` | **Windows named by their pane.** A window shows the name of its active pane. One that you named by hand keeps its name. | on or off | at once |
| `theme` | `detect` | **Light or dark.** Which of the two sets of colours cockpit and tmux use. Detect asks the terminal. Choose light for a light terminal that gets the dark colours, as tmux can't detect each one. | detect, light, dark or terminal (the terminal's own colours, and the dark set on the screens) | at once where tmux draws it, and on a screen when it opens again |

### Hooks and background

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_bg_poll` | `10` | **Background check.** The seconds between two looks at background agents. Off also stops the timed layout saves. After off, a number set on the settings screen counts at once. | a whole number from 1, or off | at the next check of the poller |
| `@cockpit_rewake_cap` | `10` | **Goal turns.** How many times in a row the end of a turn may send Claude on, as an active goal does. 0 is no limit. It needs the review hook. | a whole number of up to 9 digits | at the next end of a turn |
| `@cockpit_trace` | `errors` | **Hook trace.** Which hook calls leave a line in the trace. Errors is only the calls that went wrong. | on, off or errors | at the next hook call |
| `@cockpit_plugin_pane-state` | `on` | **Hook: state.** Writes what each agent does. Off, each pane keeps the state it has. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_session` | `on` | **Hook: session.** Keeps each pane's session, folder and transcript, and gives Claude cockpit's note at a start. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_subagent-log` | `on` | **Hook: subagents.** Keeps the list of a session's subagents, which the board shows. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_wake` | `on` | **Hook: wake.** Starts the next look at background agents at once when a session starts, takes a prompt or stops. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_review-gate` | `on` | **Hook: review.** Hands a waiting review to Claude at the end of a turn, marks changes to review with ◆, and holds the limit of goal turns. Off does none of these. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_writes` | `on` | **Hook: files.** Keeps the list of files a session wrote, so that ◆ leaves out the files of another session. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_used` | `on` | **Hook: skills.** Keeps the skills and MCP servers a session used, whose numbers the Claude toolbar shows. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_unseen` | `on` | **Hook: unseen.** Notes whose work an agent does and whether you looked at its answer, for the board to bring up an answer you have not seen. | on, off or observe (off, but the trace says what it would do) | at the next hook call |
| `@cockpit_plugin_ask` | `on` | **Hook: questions.** Waits up to an hour for your answer from the board, while the question or the finished plan stands in the agent's pane too. Off, you answer in the pane alone. | on, off or observe (off, but the trace says what it would do) | at the next hook call |

### Download

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@cockpit_tui_fetch` | `off` | **Download at a load.** At each load, downloads cockpit's program when it is missing, old or not the chosen version. When no download fits, it builds it. | on or off | after a reload |
| `@cockpit_tui_version` | unset | **Version to download.** The release to download. Unset, it is the one this cockpit needs. | a release tag, as cockpit-tui-v1.2.3 | at the next download |

### Colours

| option | default | does | allowed | a change counts |
|--------|---------|------|---------|-----------------|
| `@thm_bg` | `#16181d` | **Background.** Behind the bar. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_fg` | `#e6e4df` | **Text.** Text. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_surface` | `#2a2f3a` | **Raised.** The current tab, tmux's messages and prompts, and the bottom line of a review, which reads it as it opens and only as #rrggbb. The windows, which are menus, popups and the panel, take this colour too, until you give them one of their own. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_window` | unset | **Windows.** Behind menus, popups and the panel. Unset, they have your own colour of Raised, or #16181d when you set none. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_dim` | `#9097a3` | **Quiet text.** Other tabs, the path, idle, and quiet text on a screen. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_accent` | `#6cb6ff` | **Accent.** The session's name, the branch, the active border, the found word you are on in tmux's copy mode, and keys on a screen. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_needs` | `#ff5f6d` | **Waiting for you.** An agent that waits, or that failed, and any error. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_error` | `#ff9e3d` | **Warning.** A limit or a context that runs low, and a line that warns. What failed has the colour of Waiting for you. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_running` | `#5fd38d` | **Running.** An agent that works. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_behind` | `#e6c84f` | **Still runs.** Something still runs after the turn, or a turn is quiet. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_done` | `#9097a3` | **Done.** An agent that is done. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_review` | `#5fd3d3` | **Review.** Code inside a line of an answer in the panel, and the border of the pane you marked in tmux. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_sel` | `#2f5d8f` | **Marked text.** Behind the text you mark in the panel and in tmux's copy mode, the words a search finds there, the lines you select in the viewer and the lit row of tmux's lists. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_faint` | `#717885` | **Lines.** Frames, lines, ignored files and names not checked yet. | #rrggbb | at the next opening of a screen |
| `@thm_code_text` | `#cad3f5` | **Code: text.** What is none of the others, in code that the viewer and the panel show. | #rrggbb | at the next opening of a screen |
| `@thm_code_keyword` | `#c6a0f6` | **Code: keywords.** A word of the language, as if or return. | #rrggbb | at the next opening of a screen |
| `@thm_code_string` | `#a6da95` | **Code: strings.** Text in quotes. | #rrggbb | at the next opening of a screen |
| `@thm_code_number` | `#f5a97f` | **Code: numbers.** A number. | #rrggbb | at the next opening of a screen |
| `@thm_code_comment` | `#6e738d` | **Code: comments.** A comment. | #rrggbb | at the next opening of a screen |
| `@thm_bg_light` | `#f7f7f5` | **Background, light.** The same on a light terminal. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_fg_light` | `#1b1e24` | **Text, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_surface_light` | `#e1e5ec` | **Raised, light.** The same on a light terminal. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_window_light` | unset | **Windows, light.** The same on a light terminal. Unset, they have your own colour of Raised, light, or #f7f7f5 when you set none. | #rrggbb, or another colour of tmux, as red or default | at once |
| `@thm_dim_light` | `#5c626c` | **Quiet text, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_accent_light` | `#0a5fc2` | **Accent, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_needs_light` | `#c4122f` | **Waiting for you, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_error_light` | `#9a4c00` | **Warning, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_running_light` | `#1d7439` | **Running, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_behind_light` | `#806200` | **Still runs, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_done_light` | `#5c626c` | **Done, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_review_light` | `#00737a` | **Review, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_sel_light` | `#98b8e0` | **Marked text, light.** The same on a light terminal. | #rrggbb | at once where tmux draws it, and on a screen when it opens again |
| `@thm_faint_light` | `#7c828c` | **Lines, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |
| `@thm_code_text_light` | `#4c4f69` | **Code: text, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |
| `@thm_code_keyword_light` | `#8839ef` | **Code: keywords, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |
| `@thm_code_string_light` | `#40a02b` | **Code: strings, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |
| `@thm_code_number_light` | `#fe640b` | **Code: numbers, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |
| `@thm_code_comment_light` | `#6c6f85` | **Code: comments, light.** The same on a light terminal. | #rrggbb | at the next opening of a screen |

<!-- /settings -->

## Options in full

What some of these options do in every case. A row that says (state) is no setting: cockpit writes it.

| option | default | does |
|--------|---------|------|
| `@cockpit_board_key` | `w` | rebinds the board. `off` leaves stock tmux alone, and takes the board's row out of the menu |
| `@cockpit_board_window` | `off` | `on` parks the board in a window instead of a popup, mirroring `@cockpit_review_window` |
| `@cockpit_board_return` | `on` | `off` makes every action that comes back one-way (review, kill, resume, switch, restart and a cancelled `L`): the board closes and stays closed, except that a refusal (a `✕` note) brings it back once to show the note (#2583). Read by `scripts/cockpit-board` after each action |
| `@cockpit_board_github` | `on` | `off` has the board ask GitHub nothing: no state of a pull request or an issue, and no number for a branch that no status line names ([board.md](../board.md)). An open board sees the change by itself. The panel's list of changes has its own calls, which this leaves alone |
| `@cockpit_warn_5h`, `@cockpit_warn_7d` | `10`, `3` | the share that is LEFT, in whole percent, at or under which a 5-hour and a weekly window warn: 10 warns from 90% used (docs/accounts.md, Allowance warnings). The settings screen shows and takes the share used. Each is read at the first reading the fetch parses. A value that is not a whole number from 0 to 100 is refused: that window has no line, and the log (`COCKPIT_LOG`) says why. A value already read, a refused one too, stays until the board restarts. A read that fails gives that window no line. It is tried again at the next reading, and the log says so once |
| `@cockpit_tui_fetch` | `off` | `on` runs `scripts/tui-fetch` in the background on every config load (start, `prefix R`, tpm's `prefix U`). Off, nothing is ever fetched from the config load path, and `scripts/tui-fetch` by hand is the way in |
| `@cockpit_tui_version` | unset | pins the release tag `scripts/tui-fetch` fetches, read as written: `cockpit-tui-v<ver>`. The lowest pin it takes is `TUI_TAG`, `cockpit-tui-v` and `TUI_MIN` from `scripts/lib/tui.sh`. A pin below `TUI_MIN` is refused: tui-fetch says so, names `TUI_TAG`, and fetches nothing |
| `@cockpit_bg_poll` | `10` | the seconds between two looks at background agents, or `off`. After `off`, a number set on the settings screen or with `cockpit-tui settings set` counts at once. One set with a plain `tmux set -g` counts once a window opens or a pane closes. A reload starts the check too, but it brings back an `off` that was saved on the screen |
| `@cockpit_trace` | `errors` | which hook calls leave a line in `trace/<session_id>.jsonl` under the state folder's `tmux-cockpit/`: `errors` a call whose plugin failed, panicked or planned a write beyond its grant, `on` every call, `off` none ([Hook trace](#hook-trace)) |
| `@cockpit_plugin_<name>` | `on` | switches one hook plugin, `subagent-log`, `session`, `wake`, `pane-state`, `review-gate`, `writes`, `used`, `unseen` or `ask`: `on` runs it, `off` does not run it, `observe` runs it and drops each write it plans, its pane writes, its wake and its state ([Plugin switches](#plugin-switches)) |
| `@cockpit_board_wake` | (state) | read-only: one `wait-for -S cockpit-board-<pid> ; ` per running board, the command that wakes it. Appended at start, removed on `q`. An entry a signal or a crash leaves is dropped by the next board's start |
| `@cockpit_panel_key` | `f` | binds the panel (`cockpit-tui panel %N` through `scripts/cockpit-panel`) to a prefix key. `off` leaves stock `find-window` on `f` |
| `@cockpit_panel_mode` | `auto` | `pc`, `tablet` or `auto`: how the panel is shown. `auto` is tablet where the bar has its touch buttons (under 100 columns, or as `@cockpit_touch` says) and under Termux (`TERMUX_VERSION` set, or `PREFIX` under `com.termux`), pc elsewhere. So a narrow window on a computer gets the big buttons too, unless this is `pc`. Read when the panel opens, for the client that opens it, and handed to the panel as `COCKPIT_PANEL_MODE`. Any other word counts as `auto`, and the check of the settings names it |
| `@cockpit_panel_effort` | `medium` | the panel's `claude -p --effort`: `low`, `medium`, `high`, `xhigh` or `max`. Read by `scripts/cockpit-panel` at each open, so setting it needs no reload, and handed to the binary as `COCKPIT_PANEL_EFFORT`. It also picks how much a local Explain reads. Which levels a model takes depends on the model |
| `@cockpit_panel_model` | `auto` | the model the panel starts on: `auto`, `haiku`, `sonnet` or `opus`. `auto` is the panel's own rule by the kind of call, and "Model" in Compose's More picks another. Read when the panel opens. With any other value the panel makes no call and names the option |
| `@cockpit_panel_timeout` | `120` | seconds before the panel kills its `claude -p` call, from 1 to 3600. Read when the panel opens. With any other value the panel makes no call and names the option. It does not change the calls with a time of their own: a question about code (300 s), a write that explores the folder first (90 s), an Explain that reads the folder (90 s at medium effort, 300 s above it) and "Reuse it" (60 s) |
| `@cockpit_panel_history_keep` | `50` | how many of the newest [written prompts](../panel.md#earlier-prompts) the panel keeps. Read when the panel opens. A value that is not a whole number of 1 or more deletes nothing, and the panel says so |
| `@cockpit_md_view` | `on` | `cockpit-tui view` shows markdown rendered, and code and other text files numbered, and highlighted when the language is known. With `off`, a clicked file and the file browser's `Enter` go to the editor instead, for every file. Read by `scripts/tmux-open-path` at the click |
| `@cockpit_panel_bound` | (state) | the key the last load bound the panel to. Every cockpit key keeps one (`@cockpit_<name>_bound`, `<name>` as in its `@cockpit_<name>_key`), so a reload that turns a key off or moves it gives the old one back to stock |
| `@cockpit_layout_keep` | `50` | how many of the newest layout saves `cockpit-tui layout save` keeps. Of the older ones it keeps one an hour for 24 h and one a day for 7 days ([Layout saves](../layouts.md#layout-saves)). Read at each save. A value that is not a whole number of 1 or more refuses the save, and the line says why |
| `@cockpit_layout_interval` | `15` | minutes between the default poller's timed layout saves ([Layout saves](../layouts.md#layout-saves)), from 1 to 999999; `off` stops them, and the window and pane changes still save. Read at each poller tick. Any other value runs no timed save, and the doctor's `layout-save` row warns |
| `@cockpit_links` | (state) | `on` while a click on the Claude toolbar's links is cockpit's, so the toolbar draws them (#3238) |
| `@cockpit_link_press` | (state) | who took the last press on such a link: `taken` by cockpit, or `late`, when tmux made it a drag end (#3238) |
| `@cockpit_press` | (state) | the border button that was pressed last, `8` for `[z]` and `[u]` or `9` for `[x]`, with its client and its pane: a release elsewhere does nothing. `lost` comes before it when tmux took the press for a drag's end (#3359) |
| `@cockpit_drag_end` | (state) | the column on the bar where a drag ended with the panel in front, for the tab click that tmux took for one (#21) |
| `@cockpit_giveback` | (state) | `<name>:<key>` words joined by spaces, or one per line each after a newline when a key holds a space or a tab: old keys, still bound with cockpit's note, that a reload could not give back to stock (tmux's own binding could not be read), retried on the next load |

`@cockpit_board_wake` is how the state hooks wake the board: after a
transition `agent-state` runs it with `run-shell -C`, in the tmux call it
already makes, and each board pulls its next tick forward. See "Push wakeups" in
[tui-code.md](../contributing/tui-code.md#push-wakeups).

Read-only, and owned by bash: `@cockpit_session`, `@panestate`,
`@panestate_msg`, `@cockpit_review`, `@cockpit_review_queued`, `@cockpit_title`,
`@cockpit_role` (a pane's own name, which `cockpit-tui name` writes),
`@cockpit_role_by` (the claude that set it, unset for a name the user set, #3064),
`@cockpit_desc` (what the pane's claude says it does now), `@cockpit_desc_by` (the claude that set
it), `@cockpit_desc_branch` (a sum of the branch's name then, #3064) and `@cockpit_desc_at` (the second it was written or last asked after),
`@cockpit_numbers` (the PR and issue numbers the claude named with it, #3439: its session's id, the project's repo on github.com or `-`, then the numbers),
`@cockpit_role_auto` and `@cockpit_desc_auto` (`1` beside a name or a description cockpit gave, #3112),
`@cockpit_titled` (the session, and its title inside Claude Code as cockpit left it last, #3151),
`@panestate_rl` (the allowance `scripts/agent-context` writes),
`@cockpit_pr` (the open pull request its status line named last, #3439: `pr` or `mr`, the number, the repo on github.com or `-`, or `none - -`,
then a sum of the folder and one of the branch, and the second it first said so),
`@cockpit_rl_from` (whether an answer came on the pane's login since its bill last changed, #3254, and the last one it showed),
`@cockpit_panel` (what the pane's open panel does, `open`, `running`, `done`, `asks` or `error`, which the
panel writes, and `cockpit.tmux` again from each panel's own `@cockpit_panel_is` as a pane closes),
`@cockpit_cfg` and `@cockpit_cfg_unseen` (the config dir the hooks saw, and their mark that they
could not record it: `1` when the env scrub hid it, `bad` when it holds a control character, or `key`, that the claude
has a key or token of its own and the dir is not the account that pays),
`@cockpit_resume_dir` (the folder the session started in, which a layout save keeps),
`@cockpit_claude_pid` (the claude process the session hook named at its `SessionStart`),
`@cockpit_agent_cmd` (the command tmux named the pane by then, or at the last prompt, #3009),
`@cockpit_made` (the mark the board's resume sets on the pane it splits, and unsets once
`cockpit-tui panes` finds it, #2746),
`@cockpit_started` (the process a restart or an account switch started in the pane, set in the
respawn's own call: while it is the pane's process, tmux refuses every write of a hook, of the status
line or of the account mod whose claude does not run under it, #3070),
`@cockpit_restarted` (the process `cockpit-tui resume restart` started in the pane, which the
next `SessionStart` reads for its start note and unsets, #2671; until then a name still means the pane's
session, #3064),
`@thm_*`.

Read-only to the board, and written by other cockpit-tui verbs: `@cockpit_dir` and
`@cockpit_folder`. The session hook verb (`hook session`) sets both from the payload's folder,
and `workdir --set` from a folder set by hand, which `agent-state dir` gives it. The hook
verb `sub-end` unsets them at `SessionEnd` and puts a recorded folder back by the same write
(`data::set_workdir`), as [states.md](states.md#working-tree)
describes.

## Environment

| variable | does |
|----------|------|
| `COCKPIT_ACTION` | file the one action line is written to. Unset sends it to stdout, except `layout restore`'s, which then goes nowhere |
| `COCKPIT_TMUX` | overrides the tmux argv. The value is split on whitespace, so `tmux -L sock` works, but a tmux path holding a space can't be named here: reach it through a wrapper script or a symlink. Unset follows `$TMUX` to whatever socket the pane is on. `-u` follows the words: tmux prints a client's answer with each control character and non-ASCII byte as `_` unless TMUX is set or the locale names UTF-8, and the reads split on `\037`. Each call waits up to 2 s (`TMUX_WAIT`): past that the client is killed with its process group and the call fails as for a server that is gone, and `COCKPIT_LOG` gets `tmux did not answer <command> in 2 s, killed`, the command's first word and no more of its argv. A write tmux took before the kill still lands, though its caller sees it fail |
| `COCKPIT_TEST_TMUX_GUARD` | the test guard on tmux, on in any debug build and wherever this is set to anything but `0` (`.cargo/config.toml` sets it for whatever cargo starts, `cargo run` included). The basket then runs tmux only on a `-L`/`-S` server or a stub. Every other tmux call, through `data::tmux` (the agent list, the theme, the pane reads, `tmux_set`), push's `wait-for` and the board's tile previews, runs a plain `tmux` only with `TMUX` unset and `TMUX_TMPDIR` an existing folder, as cargo's runner starts a test binary, and reads anything else as tmux giving no value: a test binary started by hand reads nothing of the caller's server, in whatever test. `COCKPIT_TEST_TMUX_GUARD=0 cargo run` lifts it from inside tmux. The board's footer says so once per run, until a key. A release build run outside cargo, as the plugin runs it, has it off |
| `COCKPIT_LOG` | append target. `scripts/cockpit-board`, `scripts/cockpit-panel`, `scripts/tm`'s accounts picker and the poller's start (its `run-shell -b` job, from the tmux server's environment) set it by `tui_log` (`scripts/lib/xdg.sh`), and the hooks' `hook_run` (`scripts/lib/tui.sh`, #2699) by `hook_log` (`scripts/lib/hook.sh`), which under the env scrub names none unless `scrub_state` took the tmux server's folder: to the one they were started with, else to `$XDG_STATE_HOME/tmux-cockpit/tui.log` (`~/.local/state` if not absolute), and cockpit-tui makes its folder when it has a line to write, cockpit-board and cockpit-panel before they append to it (`log_dir`, #2699). With neither, each refuses to start the binary, the poller's start in `@cockpit_poll_err` (docs/reference/states.md, #2544), but `hook_run`, which runs the hook with no log |
| `COCKPIT_PROC_DIR` | the proc root the pane-tree walk reads (default `/proc`), a test seam. A root without `self/task` or without `children` files sends the lookup to `ps` |
| `COCKPIT_TUI_BOUND` | the seconds the scripts give the board's `--version`, `hook --abi` and `accounts dirs` (default `2`), a test seam. `tests/run.sh` sets `30`, so a stub board's start on a loaded runner never meets it. Any value but a whole number above 0, empty included, stops the scripts with a line that names it, except where a script loads `lib/tui.sh`, itself or through another lib, with its stderr dropped: agent-state, agent-context and review-gate then say only that `lib/tui.sh` did not load, tmux-move that `lib/workdir.sh` did not, and tmux-branch's `--title` says nothing (#2804) |
| `COCKPIT_MANAGED_DIR` | the folder of Claude Code's managed settings that the `apiKeyHelper` check reads (default `/etc/claude-code`, where Claude Code reads them on Linux), a test seam. The check reads `managed-settings.json` and the `*.json` drop-ins in `managed-settings.d/` there (#2606) |
| `COCKPIT_READONLY` | any non-empty value: never write to a tmux server, the pid included. The panel wrapper then pastes and sends nothing and logs what it would have done |
| `COCKPIT_BRANCH_PANE` | set by `scripts/tmux-branch` for `branch`: the pane the popup came from, beside which goto opens its new window. Anything but `%<digits>` is none |
| `COCKPIT_BRANCH_CLIENT` | set by `scripts/tmux-branch` for `branch`: the client that pressed `prefix b`, the one goto's `switch-client -c` moves. Empty, or holding a control character, is none, and then a goto to a pane in another worktree moves nothing and says so in the popup (#2590) |
| `COCKPIT_TMUX_REVIEW` | set by `scripts/agent-state` for its hook verbs: the `tmux-review` beside the script's real file, which the review-gate plugin runs at a `Stop` for the ◆. Unset or empty, the plugin keeps the mark, and its reason reads `tmux-review cannot run: COCKPIT_TMUX_REVIEW is not set` |
| `COCKPIT_MSG` | set by `scripts/agent-state` for its hook verbs: the `cockpit-msg` beside the script's file, which a prompt's reminder names as the command that describes the pane (#3064). Unset or empty, that reminder is not printed and the session verb fails with `COCKPIT_MSG is not set, so the reminder of the description cannot name cockpit-msg` |
| `COCKPIT_GLYPHS` | `ascii` swaps the glyphs *and* the borders for the ambiguous-width fallback tier. The panel then prints nothing but ASCII, its key names included (`enter`, `tab`, `bksp`, `left`, `up/dn`). `nerd` draws the default. The wrappers, `prefix i`'s `scripts/cockpit-info` among them, set it from `@cockpit_icons`: `scripts/lib/tui.sh`'s `tui_glyphs` reads the option, and `tui_glyphs_export` sets it |
| `COCKPIT_CLAUDE` | the `claude` binary cockpit runs: the panel's call, the accounts and restart commands, the agents lookup of the board and the info screen, and the poller's read. Unset or empty is `claude` on `PATH`. The poller reads it from the tmux server's environment |
| `COCKPIT_PANEL_MODE` | `auto`, `pc` or `tablet`, from `@cockpit_panel_mode` and the client that opens the panel. Unset or empty is `auto`, which is tablet under Termux. Any other value: the panel exits 2 before it draws |
| `COCKPIT_PANEL_EFFORT` | the `--effort` of every panel call, from `@cockpit_panel_effort`, and what an Explain may cost and take. One that reads files, at `medium` 0.15 USD and 90 s, at `high` and up 0.50 USD and 300 s. One that reads none, at `low` or on a pane over ssh, 0.15 USD and `@cockpit_panel_timeout`. `request::Effort::from_env` is its one reader. One of `low`, `medium`, `high`, `xhigh`, `max`. Unset, empty or any other value is `medium`, so the text itself never reaches claude's argv. The call goes without `CLAUDE_CODE_EFFORT_LEVEL`, which claude ranks over `--effort` |
| `COCKPIT_PANEL_DROPPED` | set by `scripts/cockpit-panel` for the binary: the panes, space-separated, whose kept work no panel can open, as the pane is gone or the old files make no whole: `%N=<buffer>`, the tmux buffer that has the text now. The panel's note names the buffers. Any other word is ignored. A text that tmux did not take stays in the kept file for the next open, and the log says so |
| `COCKPIT_PANEL_WD` | set by `scripts/cockpit-panel` for the binary: the work folder of the pane the panel is for, kept with an answer or a filled template. Unset is empty |
| `COCKPIT_PANEL_CLAUDE` | set by `scripts/cockpit-panel` for the binary: the line `panel-claude` printed for that pane, kept with an answer or a filled template. Unset or empty: no claude that its hooks named |
| `COCKPIT_PANEL_KEPT` | set by `scripts/cockpit-panel` for the binary: the pane's kept file, which the panel writes while it is open and as it closes (#3428). Unset or empty: the panel keeps no file, and its work goes to a tmux buffer |
| `COCKPIT_CLIENT` | set by `scripts/cockpit-panel` and `scripts/tmux-open-path` for the binary: the tmux client the panel or the viewer was opened from. A copy goes to its terminal. Unset or empty, tmux picks the client |
| `COCKPIT_PANEL_CALL` | set to `1` in the panel's `claude -p` child, never read by the binary: a hook can skip the call by it |
| `COCKPIT_TUI_BIN` | the full path of the `cockpit-tui` the scripts run. Unset, it is `bin/cockpit-tui` in the plugin's folder |
| `COCKPIT_TUI_REPO` | the GitHub repo that `scripts/tui-fetch` gives `gh` for a download. Unset, it is the project's own |
| `COCKPIT_TUI_RELEASES` | the address that `scripts/tui-fetch` downloads a release from, with `curl` alone. Unset, it is this repo's releases |
| `COCKPIT_TUI_OFFLINE` | any non-empty value: `scripts/tui-fetch` downloads and builds nothing |
| `COCKPIT_GITHUB` | the host that `bootstrap.sh` downloads tmux, libevent and revdiff from. Unset or empty is `https://github.com` |
| `NO_COLOR` | any non-empty value: no colours, on the screens and the bar |
| `VISUAL`, `EDITOR` | the editor for a file when `@cockpit_editor` names none and VS Code is not installed, `VISUAL` first |
| `REVDIFF_CONFIG`, `REVDIFF_EXCLUDE` | revdiff's config file, and the files it leaves out of a review ([review.md](../review.md)) |

Each wrapper execs the binary by its path, never as `env`'s command: env reads a
path that holds `=` as a setting. A launch whose verb can start a Claude
Code process starts it with none of one Claude session's variables: the board, the
panel, prefix i's info popup and tm's accounts picker
([tm and layout saves](../layouts.md#tm-and-layout-saves) in layouts.md says which and why). tm's
sessions and saves pickers and its
accounts start and add start none and leave them as they find them.

Use `COCKPIT_READONLY=1` for screenshots and benchmarks.

## Keys and the options that rebind them

| key | does |
|-----|------|
| tap the branch on the border | the branch popup, `cockpit-tui branch` |
| `prefix + b` | the same popup, without the mouse. `@cockpit_branch_key` rebinds, `off` disables. The tap and the menu's Switch branch row work either way |
| `prefix + a` | the menu: every cockpit and window action, one letter each, no Shift; `≡` on the border opens it too. `@cockpit_menu_key` rebinds, `off` disables |
| `prefix + u` | open the pane that is waiting for you (again: next one). Blocked agents first, then reviews not sent, then reviews not read, each in the order of the sessions' numbers, then windows and panes. tmux makes the list itself from the bar's own formats. When that takes it more than 0.1 s the list is cut, so the key moves nothing and says so. `@cockpit_jump_key` rebinds, `off` disables. Like every key option it is global (`set -g`) and read at load, so a change needs a reload |
| `prefix + 0` | open by number: the session's, which opens at once, then the window's, which may be left out ([Session numbers](../status-bar.md#session-numbers)). It replaces stock window 0, so with `@cockpit_go_key` unset it is bound only where `base-index` is not 0 and the key is still tmux's own. `@cockpit_go_key` rebinds, `off` restores stock |
| `prefix + s` | the sessions screen (`cockpit-tui sessions`, what `tm` shows), replacing stock `choose-tree`. `@cockpit_sessions_key` rebinds, `off` keeps stock |
| `prefix + r` | the board, the same one `prefix + w` opens; `r` on a row reviews that agent's uncommitted diff (replaces stock `refresh-client`). `@cockpit_review_key` rebinds, `off` restores stock; `@cockpit_review_window on` opens a window instead of the popup |
| `prefix + i` | one screen for the pane you are on: cwd, the git root the review diffs, state, review mark, review base, session id and review dir. It replaces stock window info, `@cockpit_info_key` rebinds, `off` restores stock. The board's `i` draws the same screen |
| `prefix + f` | the panel: ask a text-only `claude -p` about this pane and paste the answer back into it ([docs/panel.md](../panel.md)). It needs the `cockpit-tui` binary and replaces stock `find-window`. `@cockpit_panel_key` rebinds, `off` restores stock |
| `prefix + w` | the board: a list of every agent pane, who waits for you first, and `v` shows them as live tiles. It needs the `cockpit-tui` binary, `@cockpit_board_key` rebinds, `off` keeps stock; `@cockpit_board_window on` opens a window instead of the popup. After `r`, `f`, `x`, `m`, `R`, a refused `o` or a cancelled `L` (the layout saves) the board comes back on the same pane, with a note when the action left one; `r` leaves none. `i` never leaves the board. `@cockpit_board_return off` makes them one-way, but a `✕` note still brings the board back once |
| `prefix + R` | reload the tmux config, the file tmux actually loaded, XDG included. `@cockpit_reload_key` rebinds, `off` disables |
| `prefix + M` | move this window to another session, or a new one, picked from a menu. The client follows it, and moving your last window out will not detach you (replaces stock `select-pane -M`). `@cockpit_move_key` rebinds, `off` restores stock. Also `prefix + a M` |
| `prefix + q` | the accounts picker: a row per account with its login's email and what is used of its 5-hour and weekly limit, a closed one too; `1` to `9` or Enter opens a new window beside this one, in this pane's folder, running `claude` with `CLAUDE_CONFIG_DIR` set to that account's folder; `a` asks for a name and logs a new `~/.claude-<name>` in. The menu's `Accounts…` row opens it too. It replaces stock `display-panes`, the pane numbers, which `bind-key <key> display-panes` in your tmux.conf puts on another key. `@cockpit_start_key` rebinds, `off` restores stock. See [Accounts](../accounts.md#accounts) |

A `;` key is written `';'` or `'\;'` in tmux.conf. A bare `;` ends the `set`
command there, and tmux refuses it.

Every key on one page, a line each: [KEYS.md](../../KEYS.md).

## Review options

The options the review and its keys read, with their defaults, in one block.
None of them has to be set. As with the rest, set them before the `run-shell`
line.

```sh
set -g @cockpit_review_key     r       # the board; off restores stock refresh-client
set -g @cockpit_review_window  off     # on: the board in a window instead of the popup
set -g @cockpit_info_key       i       # off restores stock window info
set -g @cockpit_jump_key       u
set -g @cockpit_go_key         0       # unset, only where base-index is not 0; off keeps stock window 0
set -g @cockpit_sessions_key   s       # off keeps stock choose-tree
set -g @cockpit_move_key       M       # off restores stock select-pane -M
set -g @cockpit_menu_key       a       # the menu; n if you never use next-window
set -g @cockpit_branch_key     b       # the branch popup; off disables
set -g @cockpit_start_key      q       # the accounts picker; off restores stock display-panes
set -g @cockpit_popup_corners  square  # round unless set
set -g @cockpit_popup_width    80%     # the most a popup takes; unset, each fits its screen
set -g @cockpit_popup_height   80%
```

## Popup size

Each popup fits its screen and is centred, by one rule (`tui/src/fit.rs`, #3238). Its rows are those
of the terminal without the status bar. On a terminal under 100
columns each has the whole width. From 100 columns:

| popup | columns | rows |
|---|---|---|
| board | 8 fewer than the terminal | as many as it lists |
| review an agent asks for | 92, or 70% when that is more | 70%, at least 20 |
| files, and the viewer in it | 92, or 70% when that is more | 26 |
| settings | 92, or 152 where 160 are free | 34, or 24 at 152 columns |
| branches, layout saves, the files of a clicked line | 92 | 26 |
| info | 92 | 20 |
| sessions | 92 | one for each session and 5 more, at least 14 |
| accounts | 92, or more for the longest email and every column | one for each account and 6 more, 7 with two accounts, 8 when the account of an agent is unknown, and one fewer without a header |

A popup leaves 4 of those rows free, or none when there are under 30. The viewer over a pane covers that pane.

Two options are the **most** that a popup takes, unset at first:

```tmux
set -g @cockpit_popup_width  60%
set -g @cockpit_popup_height 50%
```

Each is columns or rows from 3, or a share from 3% to 100%, in digits read as decimal, so `010` is 10. No
popup gets smaller by them than its screen works in, so with 70% on a phone the board still shows its rows. With
any other value no popup opens, and the status line says why. They are read each time a popup opens, so changing
them needs no reload (#3114). The size comes from `cockpit-tui`: without one that runs no popup opens, and the status
line says how to get it.

## Agent names

An entry in `@cockpit_agents` matches the pane's command in any case: `Cursor` marks a
`cursor` pane as an agent, and `claude` marks a `CLAUDE` one.

The name compared is the last part of the command's path, as tmux's `#{b:}` gives it:
`./claude`, `bin/claude` and `/opt/x/claude` are all `claude`, as on the board (#840).
So an entry that holds a `/`, such as `x/claude`, never matches.

Entries are command names, not patterns. An entry with any character other than
letters, digits, `_`, `-` and `.` (a `*` or `[0-9]`) makes the plugin show a message
and use the default list instead of yours. A `.` is a plain dot, as in `python3.12`.
Some places count a version-shaped command such as `2.1.318`, which
some installs of Claude Code show, as an agent on their own, among them the board
(and its resume key), the info screen, the panel, the background-job poller and the
work dir. Others, such as the status bar, review delivery and the sessions screen,
follow only the names. `prefix + u` finds a waiting agent as the status bar does, by
the names or by the claude its hooks named there. Otherwise it counts such a command
only for a pane with a review.

A process name that holds glob characters (`*`, `?`, `[...]`) is a pattern to the
shell places and plain text to the board's own list, so such names are unsupported.
A process titled `*` or `c*` counts as an agent at every shell place, among them the
status bar, jump, review delivery, the background-job poller, the work dir and the
board's resume key, but not in the board's own list (#880).

## Hook trace

`@cockpit_trace` says which calls of the subagent hooks (`agent-state sub-*`) and the session hook
(`agent-state session`, #2112) leave a line in
`$XDG_STATE_HOME/tmux-cockpit/trace/<session_id>.jsonl` (`~/.local/state` if not absolute): one
JSON object a line, by `contracts/trace-line.schema.json` (#2119).

- `errors`, the default: a call whose plugin failed, panicked or planned a write beyond its grant.
- `on`: every call.
- `off`: none. A plugin's fault then leaves no sign: the hook exits 0 and prints nothing.

```tmux
set -g @cockpit_trace on
```

A line holds ids, names, counts and times: never a prompt, a tool's input or response, or an
error's text. The session and the prompt are written as 32 hex, every MCP tool as `mcp`, and a
panic's place only when it is under the crate's `src/`. `tmux_calls` counts each try of the read of
`@cockpit_trace` and the switches with the plugins' pane reads, the one call for pane writes
and states, each state sent alone in a call of its own after it (a changed ◆'s recount), a
SessionEnd put-back's read and write, a poller start's slot read, and review-gate's drain, the one
write a plugin makes itself (#2112). A plugin's own reads, as review-gate's label read for a line
it says, are not counted, and neither is a state write sent again after a cut (#2719), as the
line is written before the states are sent. A call with no
state folder, or whose session id is no UUID, writes no line in any
mode, and its fault is lost. So is the fault of a call whose `trace/` the store refuses, which
the board's footer names as `✕ hooks:`. A hook in a tmux pane reads the option and the plugin
switches below at each call, with one tmux call, so a change counts from the next call. When
tmux cuts that read's answer, the hook reads again, up to three tries, and each try is a tmux call. A hook outside tmux does not read the option and keeps the default. A value
other than the three, or a server that does not answer the read, fails the call with exit 1: no plugin runs and
nothing is written, and `hook_run` shows why on the hook's client while the server answers. A clock
before 1970 fails the call the same way, with exit 1, since a line's time could not be written.

A trace file past 1 MiB moves to its name with `.1` added, so one older file is kept beside it.
When a session ends, the hook deletes the trace files nobody wrote for 7 days, whatever the mode.

`cockpit-tui trace` prints a session's lines, the `.1` file first, one call a line: its time, pane,
event, tool, whether the payload was cut, its microseconds and tmux calls, then each plugin with
its time, switch, folders and fault. `--json` prints the lines as the file holds them. It takes a
session id, a pane id, whose `@cockpit_session` names the session, or nothing for the pane it runs
in. It reads its own environment's `XDG_STATE_HOME`. A hook under the env scrub writes to the tmux
server's `XDG_STATE_HOME`, so run trace with that `XDG_STATE_HOME`. A line that is no trace line
of this version (`schema_version` 6) is skipped and counted on stderr.
A session with no trace file prints nothing and
says so on stderr. It writes nothing.

`--otlp` prints the same lines as one line of OTLP JSON `TracesData`, the file exporter's format,
with one span per call. It sends nothing anywhere and opens no port. The trace id is the session's
UUID without its dashes. The span ids are derived from the line, not random: FNV-1a 64 over the line
as the file holds it and how many earlier lines hold the same text. So two reads print the same ids,
and so does a read after the file moves to `.1`, unless an identical line was in the `.1` that move
dropped. No span sets the W3C Random trace flag. An OTel SDK generates random ids by default
([ID Generators](https://opentelemetry.io/docs/specs/otel/trace/sdk/#id-generators)), and the API
asks only that an id has a non-zero byte
([SpanContext](https://opentelemetry.io/docs/specs/otel/trace/api/#spancontext)). A span starts at
the line's second, so its start is to the second, and ends its microseconds later. Each plugin is a
span event. A panic's place goes in the `code.*` keys. A place outside the schema's form writes no
`code.*` key, the fault's kind is still written, and one stderr line counts those places. A fault,
or a drop by a plugin that is not observed, makes the span's status an error. A line whose time OTLP
cannot hold, a plugin's time past the int64 range included, or whose id hashes to zero, makes no
span and is counted on stderr. A session of all zeros is refused, as OTLP has no such trace id.

```sh
"$TMUX_COCKPIT_DIR"/bin/cockpit-tui trace %3
```

## Plugin switches

`@cockpit_plugin_<name>` switches one plugin of the hooks (#2119). There are nine: `subagent-log`,
which writes the subagent log (docs/reference/states.md, "Subagent event log"), `session`, which
keeps a pane's session id, folder and transcript as its options (#2112, docs/reference/states.md,
"Session identity"), `wake`, which wakes the board's poller when a session starts, takes a prompt or
stops (#2255, #2112, docs/reference/states.md, "Agent view and background jobs"), `pane-state`,
which lifts a finished lead to running when a teammate idles and writes running at a prompt, a
subagent's start or a tool call's start or end (#2112, docs/reference/states.md, "Deliberately
unwired" and "Hooks"), `review-gate`, which ends a turn on a /goal concession or at the rewake cap,
hands over a queued review, and flags a finished turn's unreviewed diff with the ◆ (#52, #2112,
docs/review.md, "Review the agent's changes"), `writes`, which lists the file a file tool wrote
in its session's list (#1658, the same section), `used`, which notes the skills and MCP servers a
session used (#3238, docs/reference/states.md, "Context fill and usage: the statusLine"), `unseen`, which notes an answer that the person has not looked at (#3482, docs/reference/states.md, "What still runs"), and `ask`, which waits for the board's answer to an agent's question while its dialog stays open (#1507, docs/ask.md, "The flow").

- `on`, the default: the plugin runs.
- `off`: the plugin does not run. `subagent-log` off gives the board no subagent rows. At a
  session's end it deletes nothing either: the session's log stays, and so do the logs and lists
  nobody wrote for 7 days, as that sweep is the plugin's. The trace's own sweep still runs.
  `session` off saves no session id, folder or transcript on the pane, and makes no /clear link in
  `msg/` (#2676). `pane-state` off leaves a
  finished lead on done when a teammate idles, and a pane's state as it is at a prompt, a
  subagent's start or a tool call's start or end. `review-gate` off leaves the ◆ and its reason
  as they are at each `Stop`, keeps no rewake count, ends no turn and hands over no queued review,
  and observed it makes no drain call either. `writes` off lists no file, so a file it
  wrote is in no list and flags every pane on its tree with the ◆. `used` off keeps the toolbar's numbers as they are. `unseen` off keeps each pane's note as it is, which opening the pane still takes off. `ask` off or observed waits for no answer, so a question is answered in its pane alone. With `@cockpit_trace` `on`, each call's line names
  the plugin as `off`.
- `observe`: the plugin runs and none of its writes is made, and no wake. Under the default
  `@cockpit_trace` each call where it planned one leaves a trace line that names the plugin as
  `observe`, the dropped folders, `pane` for the pane's options, `fleet` for a state's sums, and
  `board` for the wake. A state is dropped whole, as `pane`, `fleet` and `board` (#2112).

```tmux
set -g @cockpit_plugin_subagent-log observe
```

A hook in a tmux pane reads the switches in the same tmux call as `@cockpit_trace`, so a change
counts from the next call. Outside tmux every plugin is `on`. A value other than the three fails
the call as an unknown `@cockpit_trace` does: no plugin runs and nothing is written. An option
for a name not listed here is never read.
