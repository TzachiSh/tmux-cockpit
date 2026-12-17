# Remote: phone, touch, VS Code and Coder

This page is how to use cockpit from a phone or a touch screen, and from VS Code over
Remote-SSH or a Coder workspace.

## From a phone

Give the phone app its own session, never the desktop's:

```sh
tmux new-session -A -s phone
```

A grouped session (`new-session -t`) shares its window size, so attaching from
the phone shrinks the desktop to phone width. An independent session leaves it
alone. Do not link windows between the two, for the same reason.

Both example configs carry the fix for what a phone terminal shows otherwise:
copies of the status line stacking upward, prompts erased as you type.

```sh
set -as terminal-overrides ",xterm-256color:am@"
```

tmux writes the bottom-right cell of the last row unless the terminal's
terminfo lacks `am`. A phone terminal wraps at that cell instead of holding the
wrap pending, so every full-width status repaint scrolls the screen one row and
leaves the old status behind (#97). `am@` costs one blank cell at the end of
the status line. It is keyed to `xterm-256color`, the TERM phone apps send, so
a desktop client still uses its last column. It also stops tmux letting the
terminal wrap long lines by itself, measured at +2.5% bytes on 260-column lines
wrapped into 131 and +4.3% on a full-screen fill, with identical output.

## The touch layout

The bar has the same layout on every device. A touch client
(`@cockpit_touch on`, or unset and under 100 columns) adds `‹` and `›` at the
ends of the window line to step through the windows (red with `▲` when a
waiting window lies off-screen on that side), compact tabs at least 5 cells
wide, and a padded `≡` and session name on a pane wide enough for them. Taps
act on release. See [status-bar.md](status-bar.md#what-is-where).

`prefix + e` hides the status line and the pane borders for this session and
every window in it, says which key brings them back, and puts them back: a phone
shows about 58 rows and the chrome is two of them. `@cockpit_fullscreen_key`
rebinds it, `off` keeps stock tmux.

Never combine the override with `status-position top`. Either one stops the
ghosting on its own. Together they drop a visible glyph from the bottom pane
row. Full screen puts a pane row on the last line for the same reason, so the
bottom-right cell of the pane stays blank while the chrome is hidden. That is
the cost of the override, and it is the only one.

## VS Code over Remote-SSH

`VISUAL='code --wait'` is enough on a local machine, and only there. Over
Remote-SSH `code` is not on the `PATH` tmux was started with, and VS Code hands
the remote a fresh `VSCODE_IPC_HOOK_CLI` socket per connection that the tmux
server, started before that connection or outliving it, never has. Nothing to
install: click-to-open finds the shim itself when `@cockpit_editor` is unset
and there is no `code` on the `PATH`. It takes the newest
shim under `~/.vscode-server` (`cli/servers/*/server/bin/remote-cli/code`, or
`bin/*/bin/remote-cli/code` from an older server) and runs it against each
`vscode-ipc-*.sock` in `$XDG_RUNTIME_DIR`, newest first, until a window takes
the file. The shim is its own probe, so no `nc` or `socat` is needed.

Two caveats. A dead socket refuses in about 150 ms, so the walk stops at the 8
newest rather than spending six seconds on a home full of stale ones, and a
window whose socket is older than those 8 is missed. And a closed window's
socket keeps listening through VS Code's reconnection grace, so answering is
not proof of a live window. As the code reads (not tested against VS Code): the
shim reports success there, the walk stops, and the file can go to a window
that is no longer there.

From a plain ssh session, with no VS Code on the far end, nothing can reach
the laptop's editor. Use a terminal editor there.

## Coder

A Coder workspace opened from VS Code is Remote-SSH underneath, and there is
nothing extra to do: the shim sits in the same place, and a workspace that has
no `/run/user/$UID` puts its sockets in `$TMPDIR` or `/tmp`, which is where the
walk looks when `$XDG_RUNTIME_DIR` is unset.

## Security

`VISUAL='code --wait'` and the shim the popup finds for itself run entirely as
you: they use the VS Code CLI socket in your own `$XDG_RUNTIME_DIR`, which no
other user can open, and give a same-user process nothing it did not already
have. `/tmp` is only the fallback for a workspace with neither
`$XDG_RUNTIME_DIR` nor `$TMPDIR` set (a Coder container). Where either is set
the walk never looks in `/tmp`, where another user could plant a listening
socket. Never run the popup under `sudo`. VS Code's remote server listens on a
loopback TCP port by default, so on a shared host set
`"remote.SSH.remoteServerListenOnSocket": true`, or another local user can
attach to your editor session. Remote-SSH installs and auto-updates
`~/.vscode-server` on that host. Some admins do not allow that, so ask first.
