---
name: live-tmux-probe
description: How to run a tmux experiment on a private server without touching the owner's live tmux server. Use before starting any tmux server, loading the plugin, or sending a tmux command from a tool shell.
---

# Probing tmux on a private server

AGENTS.md, "Never experiment on the live tmux server", holds the rules. This
page holds only the recipe and the reason for each part of it.

## The recipe

Run it in one tool-shell call. Each call is a new shell, so `$$` differs and
`$t` is gone, and a later call must carry the socket name and folder by value.

```sh
d=$(mktemp -d); t=$(mktemp -d)
h="HOME=$d XDG_CONFIG_HOME=$d/config XDG_STATE_HOME=$d/state XDG_CACHE_HOME=$d/cache XDG_DATA_HOME=$d/data XDG_RUNTIME_DIR=$d"
T() { env -u TMUX -u TMUX_PANE -u TMUX_COCKPIT_DIR -u CLAUDE_CONFIG_DIR $h TMUX_TMPDIR="$t" tmux -L probe$$ "$@"; }
T -f /dev/null new-session -d -c "$d" "env $h <command>"
if [ "$(T display -p '#{HOME}')" = "$d" ]; then
    # ... the probe
else echo "the server has another HOME, no probe"; fi
T kill-server; rm -r "$d" "$t"
```

## Why each part is there

- **The unsets.** With `TMUX` set, a bare `tmux` talks to the live server.
  With `TMUX_COCKPIT_DIR` set, a server whose plugin load stops early keeps
  the live plugin's folder, and the probe then runs the live scripts. A set
  `CLAUDE_CONFIG_DIR` wins over the scratch `HOME`, and names real files.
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
- **A scratch `HOME` and five XDG folders, on the command that starts the
  server and inside each window's command**, never exported. Cockpit asks the
  server for them, not only its own environment: the settings screen in a
  window with a scratch `HOME` wrote the owner's `settings.json`, since the
  server had the real one. So ask the server for its `HOME` before the first
  key, and stop when it is not your folder.
- **`XDG_RUNTIME_DIR` is one of the five.** A review over 2048 bytes goes to a
  file there, named by the pane's number, and the delivery deletes all but the
  three newest of that number. A live pane can have the same number (#3357).
  The folder must exist, and `$d` does.
- **The hooks need that `HOME` too.** With `TMUX_COCKPIT_DIR` unset, those in
  `examples/claude-hooks.json` fall back to `$HOME/.tmux/plugins/tmux-cockpit`,
  which under the real `HOME` is the live plugin.
- **A whole copy of the plugin, loaded on the private server.** A piece of
  `cockpit.tmux` or `scripts/` run on its own can reach the live server and
  rebind the owner's keys.

## Reading the live server

With `TMUX` unset and the private `TMUX_TMPDIR`, a bare `tmux` finds no
server and `-L` names a private socket. `-S /tmp/tmux-<uid>/default` skips
that folder and reaches the live server, for reads and writes alike.

## Undoing a write that reached the live server

How to undo each kind:

- An option or a hook: unset it with the same scope flags plus `-u`
  (`set-option -gu`, `set-hook -gu`).
- A key: bind it back to what a fresh `-f /dev/null` server shows for it, or
  `unbind-key` if that server has nothing.

Then ask the owner whether their own config sets it, and to reload it if so.
