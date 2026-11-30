#!/usr/bin/env bash
# Sourced, never run. tmux-resurrect and tmux-continuum beside cockpit's own layout saves
# (#1691). Builtins only, besides tmux.

# What of theirs the server has. "continuum" while @continuum-restore is on: continuum then
# restores resurrect's save as a server starts, before `tm -r` can restore cockpit's, which
# finds those windows already there. Else "resurrect" while any @resurrect-* option is set
# (tmux-resurrect sets some on itself as it loads): its own restore would make the same windows.
# Nothing when neither; 1 when tmux answered nothing, as with no server.
resurrect_state() {
  local all line state=''
  all=$(tmux show-options -g 2>/dev/null) || return 1
  while IFS= read -r line; do
    case $line in
      '@continuum-restore on') printf continuum; return 0 ;;
      @resurrect-*) state=resurrect ;;
    esac
  done <<<"$all"
  printf '%s' "$state"
}
