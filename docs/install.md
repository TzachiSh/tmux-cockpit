# Install

## Install

```sh
git clone <this repo> ~/.tmux/plugins/tmux-cockpit
~/.tmux/plugins/tmux-cockpit/install.sh    # symlinks tm and the two tmux-* commands into ~/.local/bin
```

Add to `~/.tmux.conf` (see `examples/tmux.conf` for the full block):

```tmux
run-shell '~/.tmux/plugins/tmux-cockpit/cockpit.tmux'
```

That one line draws the status bar and borders and binds the keys. There is
nothing else to add for them. It must come **after** the cockpit options you
set, and before tpm.

Keep the single quotes. tmux hands what is between them to `sh` as it is, and
`sh` turns `~` into your home directory without splitting it, so the line also
loads when the path to your home holds a space. Without the quotes tmux expands
`~` itself and `sh` splits the result at the space: nothing loads. tmux says
nothing when it starts, and `'<path>' returned 127` when you reload the config.

If the plugin sits somewhere else and that path holds a space, put the path in
double quotes inside the single ones, with `$HOME` in place of `~` (`sh` leaves
a `~` inside quotes alone):

```tmux
run-shell '"$HOME/my plugins/tmux-cockpit/cockpit.tmux"'
```

A tmux server started with `HOME` unset or empty does not load the plugin with
either line: `sh` has no home directory to put in place of `~`. Give the full
path there, in single quotes inside double ones so that a space in it holds:
`run-shell "'/full/path/to/tmux-cockpit/cockpit.tmux'"`.

`bootstrap.sh` appends a line of that last shape to an existing config, with
the plugin folder's own path in it, escaped so that tmux and `sh` both read it
as one word whatever the path holds. Before #1046 it appended the path with no
quotes. That older line still loads the plugin from a folder whose path is
plain, and `bootstrap.sh` leaves it alone. From a folder whose path holds a
space, a quote, a `$` or another character `sh` reads, it might not load. There
`bootstrap.sh` names the line's number and prints the line to put in its place,
and `install.sh --check` gives the same as a warning on its config row. Neither
edits your config.

Both say the same about a line that holds the full path in single quotes
alone, or in double quotes alone, with or without `-b`. tmux takes those quotes
off, and `sh` reads the path unquoted, so a space in it splits it. In
`'~/<rest>'` only the rest counts: `sh` puts your home directory in for the `~`
and does not split it (#1303).

`install.sh` only ever creates symlinks, skips a name already taken by a real
file or by another tool's link, reports anything it could not create, and
`--uninstall` removes only links that point back into the plugin (and reports
anything it could not remove). `install.sh --help` prints usage and exits.

A link you make yourself works too, to any of the plugin's scripts: the commands
`install.sh` links (`tm`, `tmux-branch`, `tmux-open-path`), the rest of
`scripts/` with the hooks, and `cockpit.tmux`, `install.sh` and `bootstrap.sh`
themselves. It may have a relative target, as GNU stow makes, or be a link to a
link. Each script follows the chain to the real file, reads a relative target
from the folder of the link that holds it, and finds `lib/`, its sibling scripts
and the plugin folder beside the real file (#1283, #1290). Before that only one
step was followed, a relative target was read from the folder you ran the
command in, and a few scripts took the link's own folder for the plugin's. A
script run by a bare name from its own folder (`bash agent-state`) finds them
too (#1287).

`bootstrap.sh` fetches the pinned revdiff into `${XDG_BIN_HOME:-~/.local/bin}`
when none at the pinned version is on `PATH`, sha256 verified, with no sudo.
Each of its downloads, the tmux build's included, tries 3 times at most, 2 s apart, whatever
the error (#1836). Offline it skips the tool and carries on. A checksum it cannot fetch or cannot
match installs nothing.
bat is not used any more (the previews it coloured went in #228).

### Or with tpm

It is a normal tpm plugin, an executable `*.tmux` at the repo root, so:

```tmux
set -g @plugin '<owner>/tmux-cockpit'
run '~/.tmux/plugins/tpm/tpm'             # last
```

tpm is the better route, because it runs plugins from that last line, after
every `set -g` in your config, so the cockpit options you set are in place when
the plugin reads them. No theme plugin is needed: the plugin draws the bar and
its own palette ([status-bar.md](status-bar.md#colours)).

Debian's and Arch's packages install tpm as
`/usr/share/tmux-plugin-manager/tpm`, and `install.sh --check` takes a run
line for that path as tpm's too. A tpm anywhere else counts when its path ends
in `/tpm/tpm`, as a clone of tpm has it. When its config row fails on an
`@plugin` line, the fix column names each check that failed: the line sits in
a config tpm does not read, no line runs tpm, or tpm's plugin folder holds
another copy (#1302). That folder is tpm's default one, and a
`TMUX_PLUGIN_MANAGER_PATH` set in tmux's global environment moves it: the fix
column says so, as `install.sh --check` does not read it (#1323).

`bootstrap.sh` clones the plugins into tpm's plugin folder: the XDG tmux
folder's `plugins` when an XDG `tmux.conf` is there, else `~/.tmux/plugins`
(#1310). tpm itself goes where your config's tpm run line runs it, as tpm's
README runs `~/.tmux/plugins/tpm/tpm` from an XDG config too. A line that runs
`<folder>/tpm/tpm` gets tpm cloned into `<folder>/tpm`. A line that runs any
other file, such as the Debian package's, gets no clone of tpm (#1323).

tpm also reads `@plugin` lines from a file its config sources with
`source-file`, one level down, and tmux runs tpm's run line from such a file
too. `install.sh --check` and `bootstrap.sh` read both there, one level down,
by tpm's own rules: a `~` or `$HOME` at the start of the path is your home, a
glob is expanded, and a path that does not start with `/` is not read. A
`run-shell` line for `cockpit.tmux` in such a file stops `bootstrap.sh` from
appending one beside it. `install.sh --check` does not count it as a load, so
its config row fails (#1304).

## The binary

The `cockpit-tui` binary is required: `install.sh` fetches it with your `gh`
login or builds it from source, and stops with a message when it can do
neither. It draws the board (`prefix + w`) and the panel (`prefix + f`). See
[board.md](board.md) and [panel.md](panel.md).

The binary ships as a release asset. `install.sh` fetches it. With
`@cockpit_tui_fetch on`, every config load also runs `scripts/tui-fetch` in the
background: tmux starting, `prefix R`, and tpm's update key `prefix U`, which
reloads the config after updating. Otherwise run `scripts/tui-fetch` yourself,
or build it with `make tui`.

Each release, an rc too, lists the PRs merged since the final release before
it: a job after dist's own (`.github/workflows/release-notes.yml`) writes
GitHub's generated notes above the download table.
`.github/release-notes.sh <tag>` does it by hand for an older release.

Releases carry a Linux x86_64 asset only. On Linux aarch64, tui-fetch finds no
asset for the platform and takes the source path described below, where a build
needs Rust and a kept binary does not.
Either way: uname picks the asset, and the release's `sha256.sum` is fetched
first. The asset is verified against its line there, and only a verified
file is installed. The verified binary is then asked `--version`, within
`TUI_BOUND`: another version is refused, and one that is silent or gives no answer in time does
not run here, so tui-fetch marks the tag tried and takes that source path (#2166).
A system or CPU with no release target, such as Linux riscv64, takes it too, without
asking for a release (#2191). A download
through curl, not gh, tries 3 times at most,
2 s apart, whatever the error: github.com has answered one with HTTP 618 (#1836).
A checksum mismatch keeps the binary that is there, installs and builds nothing, and exits 1. It
leaves no mark, so the next run downloads and checks again. When tui-fetch cannot ask for the
release (no curl, no sha256sum or shasum, no temp dir, or a failed fetch of the checksums or the
asset), it keeps the binary too, and the next run asks again. Under `--required`, with no
working binary, it builds from source in the same run. Where no release build runs here (no
asset, no release target, or a release binary that gives no answer), tui-fetch marks the tag
tried and builds from source, unless the binary in place runs and answers the version
`tui/Cargo.toml` names, which is the version a source build would install: then it keeps that
binary and builds nothing (#2212). The check reads the version only, so a tree with new code under
the same version is not built again: `make tui` builds and installs it. On either path, a source
build that completes installs over the binary that was there. Only a build that stops before that
keeps it: no source tree, no cargo or
too old a Rust, no temp file for the build log, or a failed build. A later run that finds no
current binary reads the mark, says the tag has no release build that runs here, and takes the
same path without asking for a release.
The repository is private, so the fetch rides your own `gh` login when
`gh auth token` finds one (the plugin never carries a token). Without one the
release URL 404s and the fetch skips. `COCKPIT_TUI_REPO` overrides the
`owner/repo` gh downloads from.

By default (unless `@cockpit_tui_fetch on`) nothing is fetched when tmux loads its config.
The load path stays offline. Installing and updating stay gestures you make, the way tpm's own
are.

To build from source instead, from the plugin directory:

```sh
make tui
```

That needs **Rust >= 1.88** (ratatui 0.30's floor; Debian 13 ships 1.85 and
Ubuntu 24.04 ships 1.75). On an older toolchain the fetch path refuses by name
rather than dumping a compiler error, and keeps any binary you already have.

The binary lives in the plugin's own `bin/` and is gitignored. `install.sh`
runs `scripts/tui-fetch --required` and exits 1 when no working binary is
left. `install.sh --check` fails when it is missing, will not run, does not answer `--version`
or is older than `TUI_MIN`, or when there is no `timeout` on PATH to ask it with
(`scripts/lib/tui.sh`). `COCKPIT_TUI_BIN` points every script at
another binary. Loading the plugin runs one offline `--version` and says when the
binary is missing, will not run, does not answer or is too old, or when there is no `timeout`
on PATH, in `tui_refusal`'s words (#2102). `tui_check` gives `COCKPIT_TUI_BIN`'s `--version` 2 s
to answer, `TUI_BOUND` (#2152), and so does the load's `hook --abi`. The load's `layout
pinned`, asked with no client on a session yet, has 4 s, `TUI_LOCK_BOUND`: it takes the saves
folder's lock, which waits up to 2 s for another layout command, and a held lock is answered by
its own line. A call with no answer within its bound ends the load's wait. A silent
`--version` or `hook --abi` gets `cockpit: cockpit-tui didn't answer. Try again, or run make tui in
<the plugin's folder>`. A silent `layout pinned` gets `cockpit: layouts aren't saved now, their
folder doesn't answer. Later: tm -r restores` (#2666). The same board has just answered `--version` and `hook --abi`, so a rebuild would
change nothing: the saves folder is likely on a slow or stuck drive. The restore stays
undecided, as for a refused `layout pinned`, so each automatic save skips and writes nothing.
`tm -r` restores a save and decides the restore. On a drive that is still stuck it waits as
long as the drive does, as its read has no bound (#2688). A config reload with a client on a
session decides the restore at once, without a restore and without asking the drive, and the
automatic saves start. The save to restore stays in the folder for a later `tm -r <name>`: a
prune never removes the save `layout pinned` names for the running server. The line is short, as
tmux cuts a message at the client's width. `tmux show-messages` holds
the whole line. The bound ends the call with `timeout`'s SIGTERM. The board sets no handler for
it on these calls, so it kills the process, and a read in a killable wait ends with it, as an
NFS read does since Linux 2.6.25. A read that does not end on that signal holds the call:
`timeout` waits for its child, and the load waits with it. Three such cases are a local disk's
read of a directory or inode block stuck in the block layer (the wait for a file's own data
ends on the signal), a FUSE read that the daemon has taken and never answers, and a 9p request
whose server answers nothing: the 9p client clears the pending signal, sends a flush
and waits for its answer (`p9_client_rpc`). WSL mounts the Windows drives over 9p, so a state
folder there meets that case. `tm`'s offer has the same bound (#2688).
The plugin's scripts take the words for a board that is missing, silent on `--version` or too old
from one place, `tui_refusal` in `scripts/lib/tui.sh`, with the command to run (#1739). They are in
[the reference](reference/cli.md#cockpit-tui-verbs).
With no `timeout` on PATH `tui_check` asks the board nothing, and
the line is `the command timeout is missing. Install the package coreutils` (#2154). A binary that meets `TUI_MIN` but lacks a screen
or a flag the plugin uses gets `make tui` alone, since tui-fetch keeps it
(`stale_fix`, #1987).

When `cockpit-tui` is missing, will not run, does not answer `--version` within 2 s or is older
than the plugin needs, or there is no `timeout` on PATH to ask it with (#2154), the plugin says so
on the status line, and that hint waits for you: tmux loads its config before
the first client attaches, so the first client to attach is shown it, and it
stays until you press a key. A reload shows it in place of "config reloaded".
The save to restore and the Claude Code hooks hint below wait the same way. A
load shows one of these hints at most: the binary's first, then the save, then
the hooks, the config dir's before the account folders'. The plugin's other
messages, such as the one about the mouse, show only to a client
attached during the load, as on a reload.

### tui-fetch's pins and `COCKPIT_TUI_BIN`

- `@cockpit_tui_version` is read as written. No release was ever tagged in the
  pre-#79 `tui-v` form, so tui-fetch no longer reads `tui-v0.1.0` as 0.1.0: such
  a pin names a tag that does not exist, and tui-fetch installs nothing.
- `COCKPIT_TUI_BIN` must be an absolute path for tui-fetch. Anything else
  installs to the plugin's own `bin/cockpit-tui`.
- The same holds for every script, not only tui-fetch: `scripts/lib/tui.sh`
  replaces a `COCKPIT_TUI_BIN` that is not absolute with the plugin's own
  `bin/cockpit-tui` before anything runs it.

### Debug builds and the tests

A debug build, and anything cargo starts in the checkout (`cargo run` too, since
`.cargo/config.toml` sets `COCKPIT_TEST_TMUX_GUARD`), refuses the tmux reads and
writes that would reach your own server, and the board says so once in its
footer. It is the tests' guard: a test started by hand then reads and writes
none of your session (#1089). To run a debug board against your own session, run
`COCKPIT_TEST_TMUX_GUARD=0 cargo run -- board` in `tui/` from a pane inside it.
`make tui` builds the release binary, which has no guard.

`make tui-test` runs cargo's tests, clippy, fmt and a rustdoc pass that fails on a doc link
naming nothing, on the `rust-version` toolchain through rustup (CI's, so the
lints match). `make tui-test TUI_TOOLCHAIN=` skips that.
`make tui-test-clean` runs it in a private TMPDIR and TMUX_TMPDIR and fails,
naming them, on any file, dir or socket a test left there (#400).
The tests need a `TMPDIR` whose path holds no space, quote, glob character
(`*`, `?`, `[`, `]`, `{`, `}` or a backslash) or other character a shell reads
specially, such as `(` (#911). Many point `COCKPIT_TMUX` at a stub under it,
and that value is split on whitespace. They build their projects under it, and
the panel refuses a read dir whose path holds a glob character. Some stubs
write the path into a shell script unquoted. Under a `TMPDIR` with a space, a
quote or a glob character many unrelated tests fail.

Every test binary runs behind a guard against the developer's own `claude`
(#973). The repo's `.cargo/config.toml` gives cargo a runner,
`tui/tests/claude-guard/runner`, so a `cargo test` started anywhere inside the
checkout, `make tui-test` included, starts each test binary through that script
with a `claude` that refuses first on its `PATH`. A rig's own stub still comes
before it. The refusal exits 126, the product reads that as no answer and the
test may pass all the same, so the runner fails the binary once it has ended,
with one line that names it and one line for each start:

```
claude-guard: error: a test started claude, not its rig's own stub (docs/contributing/testing.md) binary=<the test binary>
claude-guard: error: refused to start claude for a test ppid=<pid> cwd=<dir> argv=claude [agents] [--json]
```

cargo then says how to rerun that binary: `cargo test --test <name>`, from
`tui/`. Add `-- --exact <test>` to find the test, since a filtered run is
checked the same way. The fix belongs in the rig: `fake::rig_path` and
`fake::assert_claude_is_the_rigs` (#972). `cargo run` and
`cargo run --example panel_eval` go through the same script, which starts them
with no guard, as cargo alone would but for one thing a shell cannot hand on.
The guard is absent from a run started outside the checkout with
`--manifest-path`, from a test binary started by hand or under a debugger
(`tui/tests/claude-guard/runner <binary>` starts one behind it), from a test
that builds its `PATH` from nothing, and on a target the config names no
runner for. There one test of `tui/tests/guard.rs` fails and says which
lines to add, in a run that includes that binary. A filtered run there, such as
`cargo test --test store`, has no guard and says nothing.
`docs/contributing/testing.md` has the targets, the switch that lifts the guard, what a
cargo runner of your own does to it, and what the script changes for
`cargo run`.

## Claude Code's hooks

Wire the hooks into Claude Code's `settings.json`. Like Claude Code itself,
`install.sh` takes its config dir from `$CLAUDE_CONFIG_DIR` when that is set,
else `~/.claude`. The skill links and `install.sh --check` use the same dir.

```sh
~/.tmux/plugins/tmux-cockpit/install.sh --hooks             # merge them in
~/.tmux/plugins/tmux-cockpit/install.sh --hooks --dry-run   # preview the diff first
~/.tmux/plugins/tmux-cockpit/install.sh --hooks --wrap-statusline   # and wrap your own statusLine
```

It merges additively: your own hooks are never touched, cockpit's are appended
per event only where missing, and re-running after an upgrade only adds what's
new (a reformatted settings.json, e.g. from `jq -S` or Claude Code rewriting
its own file, is still recognized and never re-appended). Re-run
`install.sh --hooks` after every plugin update: it also removes hooks a newer
version no longer ships. SessionEnd's `agent-state sub-end` has a `timeout` of 15 s, which
raises Claude Code's SessionEnd budget from 1.5 s, so a slow tmux does not cancel the hook
before it ends the pane's session (#2711). PermissionRequest's `agent-state needs-input` has one of 3600 s, as it waits
that long for your answer on the board (#1507). The run puts the timeout on such a line that has
none or a shorter one, and `install.sh --check` and the load's hooks hint name such a line
(`SessionEnd agent-state sub-end with no timeout`, or `with a timeout under 15 s`). The run
replaces such a line whole with the example's, so a field you added to it is not kept. A longer
timeout of yours stays. It also sets cockpit's `statusLine`, which writes the
context fill, the usage reading, the session's title and its branch's pull request
(`@cockpit_pr`), in a `settings.json` that has none. One that is there stays, and the run says so (#1813). Only
`scripts/agent-context` writes these, and cockpit reads your `statusLine`'s
command alone, so its row in `install.sh --check` is a skip, no fault: it cannot tell whether yours runs that
script (#2430). If it does not, `install.sh --hooks --wrap-statusline` wraps your own
(#2115). Its command becomes
`{ "${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}"/scripts/agent-context --pass 3>&4 | {`,
a line break, your command byte for byte, a line break and `}; } 4>&1`.
`agent-context --pass` reads the payload, hands it on to your command's stdin, and writes the
title and usage on the pane. In a background job's worker it writes the job marker to fd 3, the
status line's own stdout, ahead of your line (#2255). A wrap made by cockpit-tui-v0.8.5-rc.3 has
no fd 3 and reads as your own: put your command back and rerun `--wrap-statusline`. Your
command's output and exit status are the status line's, and the other keys of your `statusLine`,
such as `padding`, stay. A `statusLine` that is no object, has no command, has a `type` other
than `command`, or whose command ends in a backslash is refused, and the file stays as it was.
`--check`'s `statusline` row reads the config folder's `settings.json`: a `statusLine` set in
a project's settings is not read. Before each change the run copies the file to
`settings.json.bak-<date>` and names the copy. Every value of yours stays, but `jq` writes the
file, so one with other spacing is laid out anew. Where there was no `settings.json`, the run makes it once the merge has succeeded, with no backup
(#2104).
When `settings.json` is a link, as a dotfiles manager or a second config folder
makes, the write goes to the file it leads to and the link stays. The merged
line, and the removed line of either removal below, name that file after the
link: `(a link to <file>)` (#1819).
`--hooks --dry-run` names all that the run does, and writes, creates and downloads nothing, even
on a fresh install with no config dir yet: the links, the `cockpit-tui` it would download or
build, the diff of `hooks` and `statusLine`, and the `claude` calls for the mod. Requires `jq`. Without it, or
without Claude Code's settings.json at that path, merge the `hooks` object
and the `statusLine` from `examples/claude-hooks.json` by hand.

A load of the plugin reads the `settings.json` of the config dir the tmux
server has, its `CLAUDE_CONFIG_DIR` or else `~/.claude`, against
`examples/claude-hooks.json` as `install.sh --check` does. When hooks
are missing or retired, its hint says that agents won't show their state and
gives the command `install.sh --hooks`. For a file it cannot read it gives
`install.sh --check`, and with no `jq` it says to install it. Only
`install.sh --check` names the events. The hint shows only when no other load hint does, and not
at all when that config dir is not there. When that config dir gives no hint,
or is not there, the load reads each account folder the same way (#2062), as
the board lists them (`cockpit-tui accounts dirs`), in its order, leaving out
that config dir. That list reads no `@cockpit_pool`, so a folder only the
pool lets in, never used yet, is not read (#2714). Each folder's read has
`TUI_BOUND`, as the list has.

The account hint is short, so it fits a line of about 100 columns: the first
account whose hooks are missing, retired or unreadable, and
`install.sh --check`, which names each folder and its fix. The
plugin's folder is written from `~` when it is in your home. An account whose
folder gives no answer within the bound is named as one, and the walk ends
there. With no `jq`, a list that holds an account is the `jq` hint. An
account you leave without hooks gets the hint at each load, as the config dir
does: no option turns either off.

`install.sh --check` reads the same folders, and reads them when that config
dir is not there too. After the rows of that dir it gives a `hooks/<name>`, a
`statusline/<name>` and a `mod/<name>` row for each, read the same way, with
`CLAUDE_CONFIG_DIR=<folder>` before the command of each fix, the folder quoted, so each line can be
pasted in any folder. With a board `--check` cannot use, one
`hooks/accounts` row skips and says why. The list has `TUI_BOUND`, as the
board's `--version` and `hook --abi` and the doctor's `layout every` have. A
list with no answer within the bound says no answer came from the account
folders, as a slow or stuck drive under them holds it, and that
`install.sh --check` reads them once it answers, at the load and in `--check`
alike. A board too old to list the accounts is a `hooks/accounts` warn row whose fix
is `make tui`. A load never meets one: it holds any board off the hook ABI
with its own hint, and each board on it can list them. Any other list the
board cannot give is the hint, or a `hooks/accounts` fail row, in the board's
words. Add account runs `install.sh --hooks` for a folder it makes. For one
you logged in by hand, run it with `CLAUDE_CONFIG_DIR` set to that folder.

To put one part right and nothing else, add `--only=hooks`, `--only=statusline` or `--only=mod`
(#3168). Such a run makes no link and downloads nothing, and exits 1 when it could not do its
part, as with a `tmux-cockpit` marketplace that is not this checkout. `--only=mod` also turns on
a mod that is off, and its `--dry-run` says so. A `--dry-run` with something to do ends with a line
`seen <sum>`, the sum of the `settings.json` it read. A run with `--seen=<sum>` writes only while
the file is still that one.
`install.sh --check --entries` is for a program: the `hooks`, `statusline` and `mod` rows of the
one config folder, each a line of five fields split by tabs, which are the level, the row, what it
found, the fix, and what a repair takes: `hooks`, `statusline`, `wrap`
(`--only=statusline --wrap-statusline`), `mod`, `mod-off` (`--only=mod` for a mod that you turned
off), `wait` (a mod that is looked at once there are hooks), or nothing when no run of `install.sh`
can put it right. It exits 0 whatever the rows say. With `--only=hooks` or `--only=statusline` it
does not ask claude, and the mod has a row only while it waits. `--dry-run --only=<part> --entries`
gives the two values a run would change, before and after, each as a line of JSON in place of the
diff. They are not hidden, and the screen hides the secrets in them before it compares them.
The settings screen shows these rows for the main folder and each account's in its group "Claude
Code", and its buttons make these runs.

The hooks and the state each one writes: [reference/states.md](reference/states.md#hooks).

### The mod

`install.sh --hooks` also installs the Claude mod, `cockpit-events`, which
reports a turn ended by Esc or an API error: it adds this checkout as the
`tmux-cockpit` marketplace through `claude`'s own plugin CLI and installs the
mod from it at user scope. With no `claude` on PATH it skips the mod and says
so. A session already open loads it after `/reload-plugins`. The calls it
makes and why: [mod.md](mod.md#installing-it). `install.sh --check` reports it
on its `mod` row, as `claude plugin list` gives it.

### Uninstall

`install.sh --uninstall --hooks` takes out again what `--hooks` added, besides
removing the links. `install.sh --hooks --remove` removes only that and keeps
the links (`--remove` needs `--hooks`). It deletes only hook entries whose command
is one of this plugin's scripts (`agent-state`, `worktree-create`, `worktree-remove`, or
the unslop `SKILL.md` injection) at the shipped
`${TMUX_COCKPIT_DIR:-$HOME/.tmux/plugins/tmux-cockpit}` path or this checkout's
path, matched whole, and a `statusLine` whose command is `scripts/agent-context`
there. A wrapped `statusLine` gets your own command back, byte for byte. A matcher
group left empty and an event left empty are dropped. Other hooks, other keys and key order
stay. It writes a temp file in
the same directory and renames it over `settings.json`, after a copy to
`settings.json.bak-<date>`, as the merge does. A missing file, or one with no cockpit
hooks or statusLine, is a no-op that says so. A file that is not valid JSON, or that does not
hold one JSON value (an empty file, or two values in a row), is refused and left unchanged, by
`--hooks` as well (#2079).
`--dry-run` with either names the links it would remove and prints the diff. `install.sh --hooks` adds
them back identically. Both also remove the mod, when its marketplace is this
checkout.

`--uninstall` keeps your [saved settings](reference/options.md#saved-settings) and prints the path of the file.

A tmux server that runs keeps the options and keys the plugin set until it ends. To have tmux
name its windows by its own rule at once, run `tmux set -gu automatic-rename-format`.

## The doctor

`install.sh --check` is the doctor. It writes nothing and fixes nothing: one
row per thing that can be wrong (tmux, cockpit-tui, jq, revdiff, `$PATH` order, the
config, CRLF line endings in a plugin checkout, the hooks and each account folder's,
the cockpit-events mod, the `Stop` reconcile of the subagent log, truecolor, the popup
border, tmux-resurrect and tmux-continuum options, why the agent view cannot poll, the last
layout save, each wrong setting),
the fix beside it, and the exit is the worst row, 0 ok or skipped, 1 warnings, 2 something
is broken. Rows it cannot answer from where you ran it, such as truecolor outside tmux,
come out `skip` and count as 0. `bootstrap.sh --check` runs the same thing.

The `crlf` row reads cockpit's own checkout and each plugin folder tpm may clone into, and
names every one whose files git stores with LF but the folder holds with CRLF, as a copy
from Windows leaves them: tmux reads each CR as part of the line, and a theme stops loading.
Cockpit's own folder is a fail, any other plugin a warn. The fix column gives the `git -C
<folder> ... checkout-index -f -a` that restores the files from git, and says it overwrites
edits to tracked files.
Neither script runs it: `bootstrap.sh` only notes each such folder and points here (#188).

The `resurrect` row is for a tmux.conf that still loads tmux-resurrect or tmux-continuum.
Cockpit saves and restores the layout itself, so `bootstrap.sh` no longer clones them and
`examples/full.tmux.conf` no longer loads them (#1691). `bootstrap.sh` leaves a clone of
either from an earlier run, and your config, as they are. The row warns
`@continuum-restore on` while the server has it: continuum restores resurrect's save as a
server starts, before `tm -r` can restore cockpit's own layout save, which then finds those
windows already there. It warns `tmux-resurrect loaded` while any `@resurrect-*` option is set,
as tmux-resurrect sets some on itself: its own restore and `tm -r` would make the same windows.
The fix for both is to remove the two plugins' `@plugin` lines and their options from
tmux.conf. The row reads the running server, which keeps those options until it restarts.
With no server it is `skip`. `tm -r` warns of the same before it restores.

A `settings` row names each wrong value of a cockpit option, two keys on one letter and a misspelt
option (#3119), with the right value beside it. A word that stops every hook fails, and any other
warns. It also warns of tmux's own `mouse`, `status` and `automatic-rename` when one is off and
cockpit needs it (#3167). If you keep one off on purpose, the row stays and the exit is 1 or
higher, and nothing is broken. The board judges them (`cockpit-tui settings check`, [cli.md](reference/cli.md#cockpit-tui-verbs)).

The `poller` row shows why the agent view cannot poll, from `@cockpit_poll_err` (#1738). The
poller and the hooks keep the reason there, and only the poller's failed reads are also said,
once, in a message. While it is set the row warns with it, and the fix names the docs that say
what each one means and what clears it ([Agent view and background
jobs](reference/states.md#agent-view-and-background-jobs)). With none it is `ok`, and with no
server `skip`. The line above the board's list shows the same text while it is set.

The `reconcile` row is the line `cockpit-tui subs reconcile` prints for the hooks' subagent
logs (#407, #1946): `ok` with the sessions it read, `warn` when a session's newest `Stop`
bailed, or `skip` with no session logs and the folder it read. It reads the hooks' subs folder,
`$XDG_STATE_HOME/tmux-cockpit/subs` (`~/.local/state` if not absolute), only as a
private folder (`store::present_dir`). One that is a link, another user's or open to others
warns with the store's line, which says what to do, and nothing in it is read. A log or
`.live` file it cannot read warns too, with `cannot read <file>: <error>`, and so does one it
cannot look up and a FIFO or a folder at a log's or `.live`'s path, which it does not open, in
the words the board's footer uses (#2038). The read has 10 s, `RECONCILE_BOUND`, about four
times the slowest healthy read measured, 2.6 s for 10000 logs on a cold disk with the inodes
cached. No answer in time warns with `no answer from the hooks' subs folder in 10 s` and the fix
`the drive under it may be slow or stuck: run install.sh --check again once it answers`, and the
check goes on to its later rows (#2705).
The bound ends the read with `timeout`'s SIGTERM, which ends a read in a killable wait, as an NFS
read. A read that does not end on that signal holds the check, as `timeout` waits for its child:
a local disk's read of a directory or inode block stuck in the block layer, a FUSE read the daemon
has taken and never answers, or a 9p request whose server answers nothing. Any other
exit, or a line the doctor cannot read, fails with that line. With a `cockpit-tui` that is
missing, will not run, does not answer `--version` within 2 s or is older than `TUI_MIN`, as
0.8.3, the board without the verb, is, the row is `skip` and runs no verb, as `layout-save`
does. With no `timeout` on PATH to ask the board with, it is `skip` the same way (#2154).

The `layout-save` row is the line `cockpit-tui layout last` prints for the last layout save on
the server, such as `5m ago (manual): saved 1795951160000-manual.json`, from the record each
save leaves in `@cockpit_layout_last` ([Layout saves](layouts.md#layout-saves)). A save that
failed warns, with that line, and `tm --save` shows why. A save whose pane listing tmux cut
at each read warns with its `cut:` line, and says the timer tries again within a minute (#2718).
With `@cockpit_bg_poll` or `@cockpit_layout_interval` off, no timer runs, so the row says that
only event and exit saves run, and with an interval `layout every` refuses it gives that warning.
An automatic save that skipped, before
the restore is decided or while a restore held the saves, is `ok` with its line. A server whose
`layout pinned` was refused, or gave no answer within its bound, as it started stays undecided
past its first client ([The restore
decision](layouts.md#tm-and-layout-saves) in layouts.md), as with a save to restore that cannot be
read, such as one 0.8.0 wrote in schema 1. Each automatic save on it skips, and the row stays
`ok`, until a reload with a client on a session, `tm -r`, or a restore from the saves picker
decides it. A record `layout last` cannot read, or a tmux it cannot ask, warns with the
binary's words: `tm --save` writes a new record or says why.
It is `skip` with no save on the server yet, with no server, and with a `cockpit-tui` that is
missing, will not run, does not answer `--version` within 2 s or is older than `TUI_MIN`, or with
no `timeout` on PATH to ask it with (#2154), which the `cockpit-tui` row fails with its fix:
the row then runs no verb, and says why with no fix (#1899, #2102). The timed saves run in the
default poller: with
`@cockpit_bg_poll off`, or `@cockpit_layout_interval off`, only the event and exit saves run,
and the row adds `only event and exit saves run: @cockpit_bg_poll is off` (or
`@cockpit_layout_interval is off`), `ok` still. A `@cockpit_layout_interval` that is neither minutes from 1 to 999999 nor `off`
runs no timed save, and the row warns, naming the value. When tmux does not give the two
options, the row warns `the timed saves were not checked: ` and why.

## Requirements

cockpit runs on Linux only.

- **tmux >= 3.8**, and 3.8a is better. Below 3.8 the plugin says so and binds nothing.
  On 3.8 it loads and warns, since a menu can crash that tmux
  ([troubleshooting](troubleshooting.md#tmux-38-can-crash), #2995). `bootstrap.sh`
  builds 3.8a into `~/.local/bin` when the distro's tmux is older, from the
  release tarball checked against a sha256 kept in the script (#1465). It first
  installs the build's packages with sudo, and when that fails it points to
  `--no-sudo`. Where sudo cannot run, with no terminal for its password or no
  rights, `bootstrap.sh --no-sudo` calls no sudo at all. It names the missing
  tools for you to install, and builds libevent 2.1.12 and ncurses 6.5 in a
  temp folder from tarballs checked against a sha256 kept in the script. tmux
  links both statically, so the folder goes when the build ends and the binary
  needs neither library later. That build needs a C compiler and `make`, but no
  yacc and no `-dev` package (#189). The temp folder's path must hold no blank:
  `configure` splits its flags there, so `--no-sudo` refuses one and names
  `TMPDIR`.
- **bash >= 4** as the `bash` on your `PATH`, whatever your login shell is. The review
  popup and the branch, path and session pickers stop with a message on an older bash.
- **`cockpit-tui`**, the plugin's own binary. `install.sh` fetches the
  release through your `gh` login when it can reach it, and otherwise builds
  it, which needs **Rust >= 1.88**. The fetched binary needs neither Rust nor
  cargo. `make check` builds it, so the suite needs cargo.
- The shell suite builds an `en_US.UTF-8` locale with **`localedef`**, which needs the
  locale sources (on Debian and Ubuntu, the `locales` package). Without them its
  three UTF-8 digit blocks each fail one row rather than run in the C locale.
- No fzf: every picker is `cockpit-tui`. `jq` is needed by `install.sh --hooks` and
  the review gate.
- **revdiff** for the `prefix + r` review, tested with v1.13.0. Without it
  `prefix + r` says that a review needs it, and `tmux-review --request` exits 1.
  Install it with `brew install umputun/apps/revdiff`, from a
  [release package](https://github.com/umputun/revdiff/releases) (deb, rpm or
  an archive). With Go 1.26 or newer, v1.13.0 installs as `app`:
  `go install github.com/umputun/revdiff/app@v1.13.0`, then rename it to
  `revdiff`. Other versions may use a different package path. See revdiff's
  README.
- Claude Code (or any agent that can run a command on lifecycle events).
- coreutils' `timeout` bounds the hook's payload reads, the hooks' read of the state folder under
  Claude Code's env scrub (#2901), the board's `workdir` call, the
  `--version` that `tui_check` asks it (#2152) and the one tui-fetch asks a release binary before
  it installs it (#2166). With no `timeout` on PATH none of them runs (#2154). The hooks, the
  load, the doctor, tui-fetch and the scripts behind the keys say `no timeout on PATH`. The
  poller's own `--version` for the timed saves stays quiet. Its `claude agents` read is
  cockpit-tui's, under a deadline of its own, and needs no `timeout` (#2255).
- A Nerd Font is *not* required. The markers are plain Unicode geometry.
