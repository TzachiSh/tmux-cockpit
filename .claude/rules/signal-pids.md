---
paths:
  - "tui/src/**"
  - "tui/tests/**"
  - "scripts/**"
  - "tests/**"
  - "cockpit.tmux"
  - "install.sh"
---

# Signalling a pid read from a tmux option

AGENTS.md, "Never signal a pid the hook has not verified", holds the rule.
This page holds only how the check is made.

Check the pid's name in `/proc/<pid>/comm`, comparing the first 15
characters, since the kernel keeps no more. Where the name is not enough,
check its command line or start time.

`@cockpit_poll_pid` and each `@cockpit_poll_pid_<key>` are checked by name in
`alive` (`tui/src/poll.rs`), which the claim and the poller's start both
call. `current` adds one check for those two: a live poller whose
`/proc/<pid>/exe` names a file with no name left, while the board path holds
the file the caller runs, is a replaced board, and the start replaces it with
no signal (#2844). `alive`'s check has this shape:

```rust
all_digits(pid)
    && fs::read(format!("/proc/{pid}/comm")).is_ok_and(|c| c.trim_ascii_end() == b"cockpit-poll")
```

The publisher unpublishes the pid on every exit path, signal handlers
included. SIGKILL and a crash still leave it behind, so the reader checks
anyway.
