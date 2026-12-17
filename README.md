# tmux-cockpit

Shows the state of every AI coding agent in your tmux session in the window
tabs, pane borders and status bar, so you do not have to switch windows to find
out which one needs you. Keys and clicks then act on what you see: jump to a
blocked agent, review its diff, switch branch by clicking the branch in the
status bar (a tap on a phone), or Ctrl+double-click a line of output to open
the file it names, at that line.

```text
── ≡ ─ cockpit  ▲ elsewhere ───~/src/api ⎇ feat/jwt   [z]  ┬── ▲ Allow Bash: rm -rf .next? ───
⋮
 1 Rotate the JWT signing key ●  2 docs  3 Terraform plan ✕  4 Weekly notes ✓ ◆  5 logs
```

The bottom line is the window tabs, each with its window's worst state. The
top border holds the menu (`≡`), the session name, `▲ elsewhere` while an agent
in another session waits, and the active pane's path, branch and zoom button.
A waiting pane's border names what it is asking. Every one of them is a click,
or a tap on a phone.

| state | marker | colour | means |
|-------|--------|--------|-------|
| blocked | `▲` | red | waiting on **you**: a permission prompt |
| error | `✕` | orange | a turn failed (an API error) |
| running | `●` | yellow | working |
| done | `✓` | green | finished, you have not picked it back up |
| idle | `○` | grey | an agent with nothing happening |
| unread review | `◆` | cyan | finished work nobody has read yet |

Shape carries the state as well as colour, so it survives a greyscale
screenshot and a red/green colourblind reader.

## Install

Requirements:

- tmux 3.8 or newer. Below it the plugin says so and binds nothing.
- bash 4 or newer as the `bash` on your `PATH`, whatever your login shell is.
  The review popup and the pickers stop with a message on an older bash.
- jq, for `install.sh --hooks` and the review gate.
- Claude Code, or any agent that can run a command on lifecycle events.
- The `cockpit-tui` binary, which draws the board and the panel. `install.sh`
  fetches it with your `gh` login, else builds it (Rust 1.88 or newer), and
  stops with a message when it can do neither.
- [revdiff](https://github.com/umputun/revdiff) for the `prefix + r` review.

A Nerd Font is not needed. Versions and install commands for each:
[docs/install.md](docs/install.md#requirements).

With tpm, in `~/.tmux.conf`:

```tmux
set -g @plugin 'TzachiSh/tmux-cockpit'
run '~/.tmux/plugins/tpm/tpm'             # last
```

tpm loads plugins after every `set -g` in your config, so cockpit options
set anywhere above `run` are in place when the plugin loads.

By hand:

```sh
git clone https://github.com/TzachiSh/tmux-cockpit ~/.tmux/plugins/tmux-cockpit
~/.tmux/plugins/tmux-cockpit/install.sh    # links tm and the tmux-* commands into ~/.local/bin
```

Then add this line to `~/.tmux.conf`, after the cockpit options you set:

```tmux
run-shell '~/.tmux/plugins/tmux-cockpit/cockpit.tmux'
```

`examples/tmux.conf` has a full block. `install.sh --check` reports what is
missing and writes nothing. [docs/install.md](docs/install.md) covers
`bootstrap.sh`, paths with spaces and uninstalling.

## Quick start

1. Install as above and reload tmux (`tmux source ~/.tmux.conf`).
2. Merge cockpit's hooks into Claude Code's `settings.json`:

   ```sh
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks --dry-run   # preview
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks             # merge
   ```

   Your own hooks and `statusLine` stay. Run it again after each plugin
   update. A running session picks them up, unless its config folder did not
   exist when it started.
3. Start `claude` in a few panes. Tabs and borders take the state colours as
   the agents work.
4. Press `prefix + u` to jump to the pane that needs you.

## Main keys

| key | does |
|-----|------|
| `prefix + a` | the menu, every action one letter away, also `≡` on the border |
| `prefix + u` | jump to the pane that needs you, and again for the next |
| `prefix + w` | the board: every agent pane, grouped by session, blocked first |
| `prefix + f` | the panel: ask `claude -p` about this pane and paste the answer in |
| `prefix + r` | the review queue: open an agent's uncommitted diff in revdiff |
| Ctrl+double-click | open the file a line of output names, at that line |

Every key: [KEYS.md](KEYS.md). Options and rebinding:
[docs/configuration.md](docs/configuration.md). None is required.

## How it works

Claude Code hooks write each pane's state into a tmux pane option. The tabs,
borders and status bar are tmux formats that read it, so a redraw runs no
shell, and the state goes away with its pane. Keys run shell scripts, and the
`cockpit-tui` binary draws the board and the panel.
[docs/states-and-hooks.md](docs/states-and-hooks.md) has the details.

## Troubleshooting

- **A pane stays grey while its agent works.** Its session has no cockpit
  hooks. `install.sh --check` says whether they are merged, and
  `install.sh --hooks` merges them.
- **Ctrl+double-click opens a GUI editor instead of the picker.** The terminal
  follows an OSC 8 link. Use Ctrl+right-click on agent output, as
  [docs/path-picker.md](docs/path-picker.md#when-the-terminal-opens-the-file-itself)
  says.
- **A phone terminal stacks copies of the status line.** Use the
  `terminal-overrides` line from the example configs, as
  [docs/phone-and-touch.md](docs/phone-and-touch.md) says.
- **Something else.** Run `install.sh --check`.

## Documentation

- [KEYS.md](KEYS.md): every key
- [docs/install.md](docs/install.md): install, bootstrap, tpm, requirements
- [docs/configuration.md](docs/configuration.md): keys, options, popup size, accounts
- [docs/states-and-hooks.md](docs/states-and-hooks.md): the states, the hooks, `/goal`, known limits
- [docs/status-bar.md](docs/status-bar.md): the bar, borders and tabs, colours, a bar of your own
- [docs/board-and-panel.md](docs/board-and-panel.md) and [docs/tui.md](docs/tui.md): the board and the panel
- [docs/review.md](docs/review.md): the review `r` opens from the board
- [docs/path-picker.md](docs/path-picker.md): Ctrl+double-click a path
- [docs/branch-picker.md](docs/branch-picker.md): the branch popup and the folder browser
- [docs/menus.md](docs/menus.md): the menu and moving windows
- [docs/tm.md](docs/tm.md): the `tm` session launcher and layout saves
- [docs/phone-and-touch.md](docs/phone-and-touch.md): using it from a phone
- [docs/vscode-remote.md](docs/vscode-remote.md): VS Code over Remote-SSH and Coder
- [docs/testing.md](docs/testing.md): running the tests
- [docs/releasing.md](docs/releasing.md): releasing cockpit-tui

## License

MIT. See [LICENSE](LICENSE).
