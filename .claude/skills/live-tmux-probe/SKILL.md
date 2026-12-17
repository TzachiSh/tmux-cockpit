---
name: live-tmux-probe
description: How to run a tmux experiment on a private server without touching the owner's live tmux server. Use before starting any tmux server, loading the plugin, or sending a tmux command from a tool shell.
---

# Probing tmux on a private server

AGENTS.md, "Never experiment on the live tmux server", holds the rule. This
page holds the recipe and the traps behind it.

## The recipe

Run it in one tool-shell call. Each call is a new shell, so `$$` differs and
`$t` is gone, and a later call must carry the socket name and folder by value.

```sh
d=$(mktemp -d); t=$(mktemp -d)
env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR TMUX_TMPDIR="$t" \
    tmux -L probe$$ -f /dev/null new-session -d -c "$d" ...
# ... then:
env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR TMUX_TMPDIR="$t" \
    tmux -L probe$$ kill-server; rm -r "$d" "$t"
```

## Why each part is there

- **The unsets.** With `TMUX` set, a bare `tmux` talks to the live server.
  With `TMUX_COCKPIT_DIR` set, a server whose plugin load stops early keeps
  the live plugin's folder, and the probe then runs the live scripts.
- **`TMUX_TMPDIR`.** After the unset, a bare `tmux` still uses
  `/tmp/tmux-<uid>/default`, the live server's socket. An existing empty
  folder of your own gives it no server to find.
- **The folder must exist.** tmux keeps its sockets in `tmux-<uid>` under
  `TMUX_TMPDIR`. From tmux 3.2 to 3.8 it skips a folder that is not there and
  uses `/tmp/tmux-<uid>`, the live server's folder.
- **The same `TMUX_TMPDIR` on every call**, the `kill-server` too. Without
  it, `-L probe$$` looks in `/tmp/tmux-<uid>` and misses the server or finds
  another one.
- **One `env` call.** An inner `env -u VAR` undoes an outer `env VAR=x`,
  since the inner call runs last.
- **`-c` on the server and on every `new-window` and `split-window`.**
  Without it the panes start in your shell's folder, often the checkout, and a
  probe of a broken command writes files there.
- **A scratch `HOME`** in front of a command that starts an agent or loads
  the plugin, never exported. With `TMUX_COCKPIT_DIR` unset, the hooks in
  `examples/claude-hooks.json` fall back to `$HOME/.tmux/plugins/tmux-cockpit`,
  which under the real `HOME` is the live plugin.
- **No `eval`, `source` or `sed` extract** of `cockpit.tmux` or
  `scripts/`. A piece of either can reach the live server and rebind the
  owner's keys. Load a whole copy on the private server instead.

## Reading the live server

With `TMUX` unset and the private `TMUX_TMPDIR`, a bare `tmux` finds no
server and `-L` names a private socket. `-S /tmp/tmux-<uid>/default` skips
that folder and reaches the live server, for reads and writes alike. Send it
only `list-keys`, `show-options`, `capture-pane` and `display -p`.

## Undoing a write that reached the live server

Undo only that command, at once:

- An option or a hook: unset it with the same scope flags plus `-u`
  (`set-option -gu`, `set-hook -gu`).
- A key: bind it back to what a fresh `-f /dev/null` server shows for it, or
  `unbind-key` if that server has nothing.

Then tell the owner what you sent and how you undid it. Ask whether their own
config sets it, and to reload it if so.
