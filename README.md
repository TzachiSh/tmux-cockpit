# tmux-cockpit

Shows the state of every AI coding agent in your tmux session in the window
tabs, pane borders and status bar, so you do not have to switch windows to find
out which one is waiting for you. Keys and clicks then act on what you see: open a
blocked agent, review its diff, switch branch by clicking the branch in the
status bar (a tap on a phone), or Ctrl+double-click a line of output to open
the file it names, at that line.

```text
── ≡ ─ cockpit  ! elsewhere ───~/src/api ⎇ feat/jwt   [z]  ┬── ! Allow Bash: rm -rf .next? ───
⋮
 1 Rotate the JWT signing key ▶  2 docs  3 Terraform plan ✕  4 Weekly notes ✓ ◆  5 logs
```

Each tab and each item on the top and active borders is a click, or a tap on a
phone.

| state | marker | colour | means |
|-------|--------|--------|-------|
| blocked | `!` | red | waiting on **you**: a permission prompt |
| failed | `✕` | red | a turn failed (an API error) |
| running | `▶` | green | its turn runs |
| quiet | `‖` | yellow | its turn runs, with nothing new for 12 minutes |
| still runs | `○ ◔ ◑ ◕ ●` | yellow | its turn ended, and something it started still runs. The circle fills with the time |
| done | `✓` | grey | finished, and nothing runs any more |
| idle | `·` | grey | an agent with nothing happening |
| unread review | `◆` | blue | finished work nobody has read yet |

Shape carries the state as well as colour, so it survives a greyscale
screenshot and a red/green colourblind reader.

## Install

cockpit runs on Linux only. You need tmux 3.8 or newer (3.8a fixes a crash), bash 4, jq, Claude Code
and the `cockpit-tui` binary, which `install.sh` fetches or builds.
[docs/install.md](docs/install.md#requirements) lists each with its version.

With tpm, in `~/.tmux.conf`:

```tmux
set -g @plugin 'TzachiSh/tmux-cockpit'
run '~/.tmux/plugins/tpm/tpm'             # last
```

By hand:

```sh
git clone https://github.com/TzachiSh/tmux-cockpit ~/.tmux/plugins/tmux-cockpit
~/.tmux/plugins/tmux-cockpit/install.sh    # links tm and the tmux-* commands into ~/.local/bin
```

Then add this line to `~/.tmux.conf`, after the cockpit options you set:

```tmux
run-shell '~/.tmux/plugins/tmux-cockpit/cockpit.tmux'
```

## Quick start

1. Install as above and reload tmux (`tmux source ~/.tmux.conf`).
2. Merge cockpit's hooks into Claude Code's `settings.json`:

   ```sh
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks --dry-run   # preview
   ~/.tmux/plugins/tmux-cockpit/install.sh --hooks             # merge
   ```
3. Start `claude` in a few panes. Tabs and borders take the state colours as
   the agents work.
4. Press `prefix + u` to open the pane that is waiting for you.
5. Press `prefix + a` for a menu of every action. When something looks wrong,
   run `install.sh --check`.

## Documentation

[KEYS.md](KEYS.md) lists every key. No cockpit option is required.

- [KEYS.md](KEYS.md): every key
- [docs/install.md](docs/install.md): install, bootstrap, tpm, requirements
- [docs/accounts.md](docs/accounts.md): accounts, the account switch, allowance warnings
- [docs/reference/options.md](docs/reference/options.md): every option, environment variable and key
- [docs/reference/cli.md](docs/reference/cli.md): cockpit-tui's verbs, output, exit codes and files
- [docs/how-it-works.md](docs/how-it-works.md): how the hooks, tmux and the binary fit together
- [docs/reference/states.md](docs/reference/states.md): the states and the hooks
- [docs/troubleshooting.md](docs/troubleshooting.md): symptoms, their causes and fixes, and the open limits
- [docs/status-bar.md](docs/status-bar.md): the bar, borders and tabs, colours, a bar of your own
- [docs/board.md](docs/board.md): using the board, its keys, its tiles and its info screen
- [docs/panel.md](docs/panel.md): using the panel and the file viewer
- [docs/review.md](docs/review.md): the review `r` opens from the board
- [docs/pickers-and-menus.md](docs/pickers-and-menus.md): the pickers, popups and the menu
- [docs/layouts.md](docs/layouts.md): the `tm` session launcher, layout saves and resume
- [docs/remote.md](docs/remote.md): a phone, a touch screen, VS Code over Remote-SSH and Coder
- [docs/contributing/testing.md](docs/contributing/testing.md): running the tests
- [docs/contributing/adding-an-agent.md](docs/contributing/adding-an-agent.md): adding a CLI agent
- [docs/contributing/panel-evals.md](docs/contributing/panel-evals.md): prompts and eval rig
- [docs/contributing/tui-code.md](docs/contributing/tui-code.md): code rules and module contracts
- [docs/contributing/ask.md](docs/contributing/ask.md): how answering from the board is built
- [docs/ask.md](docs/ask.md): answering an agent's question from the board
- [docs/mod.md](docs/mod.md): the Claude mod that reports a turn ended by Esc
- [docs/releasing.md](docs/releasing.md): releasing cockpit-tui

## License

MIT. See [LICENSE](LICENSE).
