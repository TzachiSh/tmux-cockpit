#!/usr/bin/env bash
# Sourced, never run. tmux-resurrect and tmux-continuum beside cockpit's own layout saves
# (#1691): continuum restores resurrect's save as a server starts, before `tm -r` can restore
# cockpit's, which then finds those windows already there. Builtins only, besides tmux.

# Prints the options of theirs set on the server, space-separated: @continuum-restore when it
# is on, and each @resurrect-* option. Nothing when none is; 1 when tmux answered nothing, as
# with no server.
resurrect_opts() {
  local all line
  local -a found=()
  all=$(tmux show-options -g 2>/dev/null) || return 1
  while IFS= read -r line; do
    case $line in
      '@continuum-restore on') found+=(@continuum-restore) ;;
      @resurrect-*) found+=("${line%% *}") ;;
    esac
  done <<<"$all"
  printf '%s' "${found[*]}"
}
