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

You need tmux 3.8 or newer, bash 4, jq, Claude Code and the `cockpit-tui`
binary, which `install.sh` fetches or builds.
[docs/install.md](docs/install.md#requirements) lists each with its version.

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

`install.sh --check` reports what is missing and writes nothing.
[docs/install.md](docs/install.md) covers `bootstrap.sh`, spaces in paths and uninstalling.

## Quick start

1. Install as above and reload tmux (`tmux source ~/.tmux.conf`).
2. Merge cockpit's hooks into Claude Code's `settings.json`:

   ```sh
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks --dry-run   # preview
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks             # merge
   ```

   Your own hooks and `statusLine` stay. Run it again after each plugin update.
3. Start `claude` in a few panes. Tabs and borders take the state colours as
   the agents work.
4. Press `prefix + u` to jump to the pane that needs you.

## Documentation

`prefix + a` opens a menu of every action. [KEYS.md](KEYS.md) lists every
key, [docs/reference/options.md](docs/reference/options.md) every option (none
is required), and [docs/how-it-works.md](docs/how-it-works.md) how the states
reach the bar. When something looks wrong, run `install.sh --check`.

- [KEYS.md](KEYS.md): every key
- [docs/install.md](docs/install.md): install, bootstrap, tpm, requirements
- [docs/accounts.md](docs/accounts.md): accounts, the account switch, allowance warnings
- [docs/reference/options.md](docs/reference/options.md): the cockpit tmux options and the
  environment variables cockpit-tui reads, the keys and the options that rebind them, review
  options, popup size, agent names, the hook trace and plugin switches
- [docs/reference/cli.md](docs/reference/cli.md): cockpit-tui's verbs, the `branch` and `files`
  commands, what it prints for scripts, its action file, its exit codes and its files, and the
  agent-event line
- [docs/how-it-works.md](docs/how-it-works.md): how the hooks, tmux and the binary fit together,
  and the agents cache
- [docs/reference/states.md](docs/reference/states.md): the states, the hooks, what the core does
  with each agent-event kind, `/goal`
- [docs/troubleshooting.md](docs/troubleshooting.md): symptoms, their causes and fixes, and the open limits
- [docs/status-bar.md](docs/status-bar.md): the bar, borders and tabs, colours, a bar of your own
- [docs/board.md](docs/board.md): using the board, its keys, its tiles and its info screen
- [docs/panel.md](docs/panel.md): using the panel and the file viewer
- [docs/review.md](docs/review.md): the review `r` opens from the board
- [docs/pickers-and-menus.md](docs/pickers-and-menus.md): Ctrl+double-click a path, the list picker,
  the branch popup and the folder browser, the menu and moving windows
- [docs/layouts.md](docs/layouts.md): the `tm` session launcher, layout saves and resume
- [docs/remote.md](docs/remote.md): using it from a phone or a touch screen, and from VS Code
  over Remote-SSH and Coder
- [docs/contributing/testing.md](docs/contributing/testing.md): running the tests
- [docs/contributing/adding-an-agent.md](docs/contributing/adding-an-agent.md): adding a CLI agent
- [docs/contributing/panel-evals.md](docs/contributing/panel-evals.md): the panel's prompts and its
  eval rig
- [docs/contributing/tui-code.md](docs/contributing/tui-code.md): the rules cockpit-tui's code
  keeps and the contracts between its modules
- [docs/contributing/ask.md](docs/contributing/ask.md): how answering from the board is built
- [docs/ask.md](docs/ask.md): answering an agent's question from the board
- [docs/mod.md](docs/mod.md): the Claude mod that reports a turn ended by Esc
- [docs/releasing.md](docs/releasing.md): releasing cockpit-tui

## License

MIT. See [LICENSE](LICENSE).
