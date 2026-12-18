# cockpit-tui: screens

`prefix w` opens a list of every agent pane, grouped by tmux session, the
sessions that need you first. Each row carries the pane's state glyph, what the
agent is doing and how long it has been doing it; a group folds to one header
that still shows every agent waiting on you. `v` swaps to the tiles, one live
`capture-pane` per agent. `↵` jumps to the selected agent and closes the board.

It is a small Rust binary, `bin/cockpit-tui`. It is **required**: the board and
the panel run on it, and the follow-up #199 PRs move the shell scripts'
transcript, diff-count and git-safety readers onto its `transcript`, `diffstat`
and `git-flags`. Install fetches it with your own `gh` login or builds it from
source (Rust ≥ 1.88), and stops with a message when it can do neither
([install.md](install.md#the-binary)).

## The screens

The board, the right pane, the tiles, the return trip, the help, the triage overlay, the info
screen and the board as the review queue are in [docs/board.md](board.md).
The panel's text boxes, asking about code, code in the panel, explore first, batched
questions, the flow renderer, what changed since you last looked, the panel on a small screen,
the panel in tablet mode, hiding the panel and the markdown viewer are in
[docs/panel.md](panel.md).
`tm` and its sessions picker, layout saves, the plan of a restore, the restore, the saves
picker and the resume rules are in [docs/layouts.md](layouts.md).

### The picker

`cockpit-tui pick` is the one list-and-filter component (#228, decision 6). It
replaces fzf wherever cockpit asked a person to choose a row.

```
printf 'main\tmain\nfeat/x\tfeat/x  Add x\n' | cockpit-tui pick --prompt branch --header 'switch to' --preview notes.txt
```

Rows come on stdin as `<key>TAB<display>`; a line with no tab is its own key and
display, and a line with no key is skipped. The chosen key is the only thing on
stdout. The screen is drawn on `/dev/tty` and keys are read from it, since stdin
is the rows and stdout is the answer.

| exit | meaning |
|------|---------|
| 0 | a row was chosen; its key is on stdout |
| 1 | `esc` or ctrl-c, or no rows; stdout is empty |
| 2 | a bad argument, an unreadable `--preview` file, no terminal, or a stdout that cannot be written |
| 10 | `alt-c` on a row, only with `--copy`; its key is on stdout |

A screen built on `pick` whose letters are commands sets `Pick.filter` off: its prompt row then
shows the prompt with no cursor, and letters, ⌫ and ^U type nothing (the saves picker, `s` saves).

`--copy` (open-at-line, #228) adds `alt-c` and its footer hint; without it `alt-c`
does nothing. A `cockpit-tui` that predates the flag exits 2 with `pick: unknown
argument --copy`, which `tui_stale` (`scripts/lib/tui.sh`) reads as a stale binary.

`--preview <file>` is static text shown right of the list when the screen is 60
columns or wider (the first 64 KiB, no scrolling). Nothing mutates: the caller
acts on the key. Row, header and preview text have control characters stripped
before they are drawn, and every text is drawn in `value` (D17). Under 28x12 the
screen is the floor card.

The filter is a case-insensitive substring over the display text, never the key.
The picker is a text-entry screen: every printable key, `j` `k` `q` `g` `G` `?`
included, is a letter of the query, so the first letter of a name is never a
command. Ctrl and Alt chords are not letters.

| key | does |
|-----|------|
| letters | add to the filter |
| `⌫` `^U` | delete a letter / clear the filter |
| `↑` `↓` `^P` `^N` `PgUp` `PgDn` | move the selection (`chrome::scroll`) |
| `Home` `End` | first / last row |
| `↵` | print the selected row's key, exit 0 |
| click | select the row under the pointer; `↵` chooses |
| wheel | scroll the window three rows, the selection stays inside it |
| `F1` | the keys; any key but a scroll key closes it |
| `esc` `^C` | cancel |

The key is bytes: rows are split on `\n` and the first tab as bytes and the key is
printed exactly as sent (a path need not be UTF-8); only the display is decoded.
Input is read up to 8 MiB and cut at a line boundary; the header then ends with
`(first N rows)`. Bidi and zero-width controls are stripped with the other
controls, so a row cannot show one name and print another. If stdout cannot be
written the exit is 2. At the narrowest popup the footer keeps `↵ choose` and
`esc cancel`.

Mouse capture is on for the picker, unlike the board: a list you click is the
point of it.

**stderr.** A line with a tab but nothing before it has no key and is skipped.
When that happens, `cockpit-tui pick` says so once on stderr, whatever else
happens: `cockpit-tui: pick: skipped 3 rows with no key` (`1 row` when it is
one). If every row was skipped there is nothing to choose, so no screen opens,
stdout is empty and the exit is 1.

**Reusing it.** `sessions` (and the branch picker) build on the same `Pick`:
`Pick::set_rows` swaps the rows of an open list and keeps the query and the
selection on the row with the same key; `Look` swaps the floor card's title, the
footer's hints, the `F1` help, each row's line and the empty-list text without
redrawing the screen; `Pick::entry` borrows the prompt line to ask for something
else; `Pick::list_pct` moves the divider when a preview sits beside the list;
`open_screen` and `screen` are the tty setup both pickers share.

## `cockpit-tui branch` (#246)

The branch popup behind `prefix b` and the status-bar branch click, built on the
shared picker (`pick.rs`). `scripts/tmux-branch` runs `cockpit-tui branch -C <dir>`.
The popup runs switch, track, create and the goto to another worktree itself, and
exits 0 with nothing printed (#228). The script hands goto the pane the popup came
from and the client that pressed the key in `COCKPIT_BRANCH_PANE` and
`COCKPIT_BRANCH_CLIENT`.

| key | does |
|---|---|
| type | filters the list (case-insensitive substring) |
| `↵` | `git switch <branch>`, `git switch --track <remote>/<branch>` on a remote-only row, or a goto to the worktree that holds the branch (#303) |
| `alt-↵` | `git switch -c <name>` from the filter text, after `git check-ref-format --branch` accepts it |
| `esc` `^C` | cancels, prints nothing, exit 1 |

Rows are local branches by most recent commit, then remote-only branches. `●` marks
the current branch. `⑂` marks a branch checked out in another worktree: git refuses
to switch to it, so `↵` selects the pane working in that tree, or opens a window there
beside the pane the popup came from, and never `cd`s a pane. A pane's tree is the
deepest worktree holding its work dir: `@cockpit_dir` when it is a directory, else,
for an agent's pane, its transcript's cwd as `workdir` reads it, else its cwd. An
agent's pane comes before a shell, by the board's own test: `@panestate`, the agent glob,
a version-shaped command, or an agent in its process tree (#2159). Each tree is read from
/proc; where that read fails, one `ps` serves the rest of the list. So a wrapper with no
`@panestate` whose tree holds claude is an agent's. A path with a newline in it gives a
`✕` note and does nothing. That needs git 2.36 or later, for `worktree list -z`. Older
git (2.7 to 2.35) prints a newline path across two lines.
A tree with one is usually left out, since its second line is no worktree attribute,
but a crafted name can print lines that read like git's own and pair its branch with
some other path. That path must be this repository's: its `.git` is the common dir
(the main checkout), or a `.git` file naming an entry in the common dir's `worktrees/`
that names that file back (a linked tree). A `.git` that is a symlink or hard link to
one of these counts, as it does for git, so a directory need not be a real checkout to
pass. Another repository's checkout, or a directory with no `.git`, is no worktree. The
board also wants the branch to be the one that tree's `HEAD` names, so a forged line
pairing a real tree with another branch gives that branch no `⑂`. A `HEAD` that is a
symlink to `refs/heads/<branch>` (written under `core.preferSymlinkRefs`) names that
branch too. A path that is gone is kept only when some `worktrees/*/gitdir` in the
common dir names `<path>/.git`, the test git uses to call a tree prunable: its branch
shows `⑂`, and `↵` says it is gone and suggests `git worktree prune`. A forged line
naming a missing path names no such entry, so it is no worktree. When the main
checkout's `.git` is a file (`git init --separate-git-dir`, or a submodule), git lists
the git dir as the main checkout's path, on any version. That dir is no tree, so its
branch gets no `⑂`, and `↵` reaches `git switch`, which refuses it. The preview is
`git log --graph --oneline -30` of the selection, read on a worker thread and cached
per branch; it shows `loading…` until it arrives, and below 60 columns it is hidden.

Every git read uses the `gitsafe` flags. A branch name is untrusted text: control and
bidi characters are dropped from what is drawn, and the action line carries the exact
ref. Before it runs, the line is checked as untrusted text (`branch::parse`): a verb
from `switch track create`, one line, a name `git check-ref-format --branch` accepts,
and for `switch`/`track` a ref that exists under `refs/heads` or `refs/remotes`. The
switch runs through `gitsafe::git_write`: the `gitsafe` flags but the protocol pins (a
switch may lazy-fetch a partial clone's blobs), every filter driver the repo names
blanked, a repo whose driver name holds `=` refused
(#331), no submodule checked out (`-c submodule.recurse=false`: a submodule's own
config names drivers no blanking reads, #1272), the inherited `GIT_DIR` and its kin
unset, and no prompt on the popup's terminal. Git's own refusal (a dirty tree) is the
`✕` note, its first line, with the whole message in the preview until the next key;
the picker stays. goto checks its path the same way before it acts: a path that `git
worktree list` names, else `not a worktree of this repository`, and still a directory,
else `is gone`. A tree that can't be entered gets no new window, and the note is
`<path> can't be entered` (#1796). A pane already in it is still selected. A line the
binary prints on stdout is from one older than the plugin: the script acts on none, and
refuses it with the stale-binary message (#1271).

A branch name cannot contain a space, so the filter text `my branch` is refused with a
note on `alt-↵`.

## `cockpit-tui files` (#363)

The file browser behind the cockpit table's `o`, the menu's Browse folder row and a tap on the
pane-border path, built on the shared picker (`pick.rs`) and `files.rs`.
`scripts/tmux-open-path --folder` opens it in a popup on the pane's folder and
acts on the one line it prints; the binary never mutates.

| key | does |
|---|---|
| type | filters the folder (case-insensitive substring) |
| `↵` | on a folder, goes into it and clears the filter; on a file, prints `view <path>` (the viewer) |
| `alt-e` | on a file, prints `open <path>` (the editor); on a folder, nothing |
| `←`, `⌫` on an empty filter | goes up, landing on the folder it left; stops at `/` |
| `.` on an empty filter | shows or hides dotfiles; elsewhere it is a letter of the filter |
| `alt-i` | shows or hides what `.gitignore`, `.ignore` and git's global excludes hide (the `ignore` crate, one level); shown entries are dim; `.git` is never listed |
| `alt-c` | prints `copy <path>` for the row, a folder included |
| `alt-a` | on a file, prints `add <path>`: the pane's prompt basket (#365 child 5, [The prompt basket](panel.md#the-prompt-basket)). On a folder, a `✕` note and nothing |
| `esc` `^C` | cancels, prints nothing, exit 1 |

Folders come first, then names without regard to case; a symlink to a folder is a
folder, a broken one a file. A folder over 20000 entries lists the first 20000 and
says so in the header. The path printed is the folder as `realpath` sees it joined to
the row's own bytes, so a name that is not UTF-8 still prints exactly. A name with a
newline cannot ride one line: `↵`, `alt-c` and `alt-a` give a `✕` note and print nothing.
Exit 2 is a bad argument, a folder that cannot be read or no terminal.

On a touch client the script opens a file in a terminal editor window instead of
VS Code. See [pickers-and-menus.md](pickers-and-menus.md#the-path-picker).

`cockpit-tui files <dir> --select <name>` starts on the entry `name` of the
folder: the dotfiles on when it is a dotfile, the ignored entries on when the
ignore files hide it, the first row when the folder does not hold it. The name is
one entry, never a path: an empty name, a `/` or a control character is exit 2.
The script passes it when the viewer it opened closes with nothing printed, and
runs that viewer with `COCKPIT_VIEW_BACK=1`, which makes its `q` hint and help
say `back` instead of `close`.

The browser keeps its state across a view and back (#574). `--hidden` turns the
dotfiles on, `--ignored` the ignored entries, and `--filter <text>` types the
filter in; the selection stays on `--select`'s entry when the filter shows it.
Each flag comes at most once, in any order after the folder. The filter is one
line of up to 200 characters with no control, bidi, line separator or paragraph
separator character (#1872), else exit 2 naming `--filter`. With
`COCKPIT_FILES_STATE=1` the browser prints a second line
after its answer, `state <dotfiles 0|1> <ignored 0|1> <filter>`, and leaves out a
filter the flag would refuse. Without the variable the answer stays one line.
`tmux-open-path`'s browse loop sets the variable, turns the state line back into
the flags when it reopens the browser, and drops a filter with a control, bidi,
line separator or paragraph separator character or over 200 characters, counted
as characters in any locale.
A second line that is not a state line is
refused with the answer. A binary that refuses the flags reopens the folder
fresh, as one without `--select` does.

## The agents cache (#492)

`claude agents --json` maps an agent's pid to its session id, for panes whose
hooks never set `@cockpit_session`. It takes 170-210 ms, so the board's fetch
never waits on it. A pane with no session asks the cache; the fetch's end starts
the call on a thread of its own, one at a time, under the 2.5 s deadline (#294)
that kills its process group. A session the cache holds is served whatever its
age, and asked about again once the answer is 60 s old, so an id that changed
under its pid shows within a minute. The one-shot `--json` and `--rows` have no
later fetch: they ask and wait, under the same deadline and kill. A board that
quits, or is hung up on or signalled, mid-call kills the call's process group.
Until the first answer lands that pane shows what it
shows when the call fails, no session; the next fetch has it. A pid the call
did not list is cached as a negative for 60 s, so it is not asked again; the
call runs only for an agent pid that is neither a known positive nor a fresh
negative.

The answer is kept in memory and in
`${XDG_CACHE_HOME:-~/.cache}/tmux-cockpit/agents.json`, mode 600 in a mode 700
directory, written to a temp file in that directory and renamed over. With no
cache folder (`HOME` and `XDG_CACHE_HOME` both unset or relative) it is kept in
memory only (#1597). The file:

```json
{"v":1,"at":1790000000,
 "by_pid":{"4242:81234567":{"session":"<id>","cwd":"/abs/launch/dir","kind":"interactive"}},
 "none":["4300:81234999"]}
```

- `at` is the epoch second of the write. `kind` is `interactive` or `background`.
- A key is `<pid>:<start>`, `start` being field 22 of `/proc/<pid>/stat`, in
  clock ticks. A reused pid has another start, so it never matches.
- `none` holds the negatives, keyed the same way.
- `cwd` is the session's LAUNCH dir, not where it works now (#448). A reader
  prefers the transcript's newest main-thread cwd, as the board does, and uses
  this only when it finds no transcript.
- `at` is when a `claude agents --json` call answered with a JSON array, and
  nothing else moves it: a failed or empty-handed call writes nothing.
- A reader treats the file as absent when `at` is more than 90 s old, `v` is not
  1, it does not parse, it is not a regular file (a FIFO, a symlink) or it is over
  1 MiB. It drops an entry whose session is not 1 to 64 letters, digits and
  dashes. It drops a key whose pid's start differs from the key's.
- While any agent pane lacks `@cockpit_session` the board asks at most once a
  minute, so the file is under 90 s old for as long as it matters. A second board
  starts from a fresh file.

`data::agents::cached(pid)` is the read-only reader (`read_file` takes the path,
proc root and clock, for a test).
