# Accounts on the board: plan

Owner-approved 2026-11-28. Epic #1599. This page holds the plan. Each PR changes the user
docs it touches, and this page keeps only what no other page says.

## Goal

Show each agent's remaining 5-hour and weekly allowance on its tile, name the Claude Code
account a pane runs under, and move an idle pane to another of the owner's own accounts with
one key.

An account is a `CLAUDE_CONFIG_DIR`, the way Claude Code keeps several logins apart
(https://code.claude.com/docs/en/authentication). The usage figures come from the
`rate_limits` field Claude Code passes to the status line
(https://code.claude.com/docs/en/statusline). The cockpit holds directory paths and account
names, and draws each login's email on the accounts picker, never logging it. It keeps one
setup-token per pool account, which the owner copies from `claude setup-token` and pastes into
`cockpit-tui accounts token <account>`, in a 0600 file in a 0700 folder (#1817). The owner
allowed that file on 2026-12-08:
https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223.
The account mod is its one reader, at each model request of a pane billed to that account
(docs/mod.md, Account switch). The cockpit never shows or logs a token, never opens claude's own
credentials, and never calls Anthropic's usage endpoint.

Claude Code sends `rate_limits` only on some plans. The status line page, under "Fields that may
be absent", says it "appears only for claude.ai Pro, Max, and Ultra subscribers, or behind a
Claude apps gateway that sets a spend limit for you", and only after the first API response.
Each window may be absent on its own. Team and seat-based Enterprise seats have "a per-seat
allowance that resets on a rolling five-hour window and a weekly window"
(https://code.claude.com/docs/en/costs, "Claude for Teams and Enterprise"), and no one has
measured whether a Team seat's status line carries them. A usage-based Enterprise plan has "no
per-seat usage limits" (https://support.claude.com/en/articles/11845131). A missing window is
no reading, whatever the plan.

The owner's setup, two personal accounts, one Team seat and one work account. The accounts are
the config folders `~/.claude`, `~/.claude-2`, `~/.claude-3` and `~/.claude-work`, named `main`,
`2`, `3` and `work` (#1814), and `2` is the Team seat:

```
set -g @cockpit_pool "main 2 3"
```

The work account is never in the pool. The switch is a key by default
(`@cockpit_switch key`), and a second key starts a new window under any listed account.

## Trust from main (#1815, #1816)

The picker's Add account, `a`, logs a new folder in and gives it the folders `main` trusts, and each
`accounts start` of another account, or `accounts switch` onto one, gives it, the same way, each
folder `main` trusts that it does not trust yet (#1816, #1725). The copy reads, in `~/.claude.json`,
each `projects["<path>"].hasTrustDialogAccepted` that is `true`, under its exact key, and writes
only that key into the account's `.claude.json`. That key and the email below are the only values of
a global config the cockpit reads. It goes one way only: main's file is never written, as its
sessions almost always run. Every other value of main's file stays raw and is never parsed or
copied: a project can hold MCP servers with their secrets, and the file holds the account's
identity. The write is skipped, with the reason, while the board sees a claude on the folder, or
cannot tell: the accounts cannot be read, tmux gives no list of panes, the agent list is unread or
empty (#2056), or the folder is not listed. A claude started outside tmux, or in a pane whose
cockpit hooks have not run on the folder, is not seen.

Whether the login finished is what `claude auth status` says, the documented check
(https://code.claude.com/docs/en/cli-reference): exit 0 logged in, exit 1 with JSON whose
`authMethod` is `none` not. A crash of claude also exits 1, so exit 1 with anything else is no
answer, and the folder stays (#1862). Of JSON that parses, only `authMethod` is read or shown, as
the JSON can name the account. Output that does not parse, such as JSON with more text after it, is
shown escaped and cut, whatever it holds. It runs with `CLAUDE_CONFIG_DIR` set to the folder and
with the variables that log claude in from the caller's environment removed, so the answer is the
folder's own. A folder that is not logged in is removed only when the Add account that made it says
so, by the folder's device and inode as it made it. The cockpit never opens or looks for a
`.credentials.json`: each `~/.claude-<name>` folder is an account whether or not it is logged in
(#1846).

The accounts picker asks the same of each listed folder as it opens (#1846), main's with
`CLAUDE_CONFIG_DIR` removed, as its claude runs, all at once and for up to 10 s each. It marks a
folder that is not logged in, or whose login it cannot tell, and still starts claude on it. A board
refresh asks nothing.

The accounts picker (prefix y) names each account's login by its email, the one more value of a
global config the cockpit reads (owner, 2026-12-02): `oauthAccount.emailAddress`, in
`~/.claude.json` for `main` and in `<dir>/.claude.json` for any other account. Only that key is
parsed, as the trust copy parses only its own, and every other value of the file stays raw. The
email is drawn on screen, and nothing logs it.

## The five PRs

1. **PR 1, #1600: allowance on the tile.** It also refuses a `resets_at` in the past or
   more than 7 days and 1 hour away, and shows how old the reading is.
2. **PR 2, #1601: account name on the tile.** The board accepts transcripts under every
   listed account, and setup docs cover one login per directory. Each account keeps its own
   history (owner, 2026-12-01).
3. **PR 3, #1602: per-window warning lines and the weekly "ahead" mark.** The lines are 10%
   left on 5h and 3% left on weekly. The ahead mark follows the claude-swap rule: 15 points
   over the elapsed share of the week, hidden for the first 24 h after a reset, with no ETA
   in the UI.
4. **PR 4, in three parts since 2026-11-30.**
   - **4a, #1603: a reading per account in a state file, with "closed" derived from it.**
     Closed means used ≥ 100%, a share the status line rounds up, and now < `resets_at`, plus a
     grace of 60 s.
   - **4b, #1724: a start key** that opens a new window under any listed account.
   - **4c, #1725: a switch key** with fill-first order (the first account in `@cockpit_pool`
     order that is not closed). It switches only a done or error pane and restarts its claude in
     the same pane under the next account, as a new session with no resume and no transcript
     copy, each account keeping its own history. The owner decided so on 2026-12-03:
     https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7360911901. A switched
     pane runs claude directly, as an `accounts start` window does, so whatever ran in that pane
     before ends with the restart, a shell included. `cockpit-tui accounts switch %N` does it,
     and the board's `m` runs it on the selected agent.
   - **4d, #1817: the switch through the account mod.** A pane whose claude has the account mod
     loaded keeps its claude and its conversation: the switch writes the next open account and its
     token file into the pane's `@cockpit_bill` and `@cockpit_bill_file`, and the mod sends the
     pane's model requests on that account's setup-token. A pick that is the pane's own login
     account clears the bill. The restart of 4c stays as the fallback, which the owner allowed on
     2026-12-08: "The restart switch stays as the fallback when the mod is off or a token is dead"
     (https://github.com/TzachiSh/tmux-cockpit/issues/1599#issuecomment-7511011223, answer 3). It
     is taken in four cases, each named in the switch's words: the claude has not loaded the mod,
     Claude Code's built-in guard keeps the pane's model requests from the mod (#2331), the
     account's setup-token file is refused by `accounts kept`, the rule the mod asks too, so the mod
     would refuse it at the next prompt (#2334), and the mod refused the bill's token.
5. **PR 5, #1604: auto mode,** off by default, in two parts. The owner took the cooldown out of
   its scope on 2026-12-04 (#1604).
   - **5a: `@cockpit_switch auto`.** At each turn end of a pane's own claude, done or error, the
     pane moves as the switch key moves it, when its own account is closed by its kept reading
     (the owner's decision of 2026-12-03, #1604). `cockpit-tui accounts auto %N` does it, through
     the mod or by the restart, as 4d says.
   - **5b: the closing edge.** A pane that is already idle when its account closes moves when a
     status line's reading first closes that account (#1604). `cockpit-tui accounts auto-all
     <account>` runs the per-pane move on each pane the board names the account for.

## Not taken, and why

- **A router or proxy in front of the API.** A local test rig showed one changes the
  identity the client sends even with every option off. Phoebis and CLIProxyAPI change it on
  purpose: CLIProxyAPI signs the billing hash under its own policy
  (`internal/runtime/executor/claude_signing.go:274`) and fills a missing `account_uuid`
  with values "derived from seed"
  (`internal/runtime/executor/helps/claude_cli_identity_seed.go:79`). Its own tracker reports
  banned accounts (router-for-me/CLIProxyAPI issue 2211).
- **Polling Anthropic's usage endpoint.** It needs the account's token, and claude-swap
  measured its limit at about 28 to 30 requests an hour per identity
  (`src/claude_swap/poll_policy.py`). The
  status line already carries the same figures for free.
- **Swapping the live login file and refreshing tokens,** claude-swap's main mode. It
  handles tokens. One directory per login needs none of that.
- **Comparing each `<dir>/.claude.json`'s login to catch a directory logged into another
  account.** That file can hold MCP secrets, and the panel treats it as secret-bearing
  (`tui/src/panel/request.rs`). The picker takes only its email from it, and the trust copy only
  adds its key and keeps every other value as it is. The setup docs say one login per directory
  instead. Two
  directories on one login can drift when the server rotates the refresh token (claude-swap
  `src/claude_swap/session.py`).
- **A backoff when no reset time is known** (CLIProxyAPI
  `sdk/cliproxy/auth/conductor_cooldown.go`). It is a second path when the first fails, which
  AGENTS.md check 3, No new fallback, rules out. Every reading carries `resets_at`, and a
  pane with no `rate_limits` has no reading to back off from.
- **A time-to-empty projection.** claude-swap keeps its own out of the UI for its wide error
  bars (`src/claude_swap/pace.py`).
- **"Most room first" order.** A 5-hour window starts at the first message, so spreading
  work over all accounts starts every clock at once. Filling one account before the next
  keeps the resets apart (CLIProxyAPI `sdk/cliproxy/auth/selector.go:92-95`).
- **A switch that only restarts.** It ends the conversation, and a turn in flight with it, at
  each switch. The account mod keeps both, and the restart is kept only for a pane the mod
  cannot take (4d).
- **Switching a busy agent.** Restarting a running or asking pane loses the turn in flight,
  so no mode does it.
- **Out of scope:** logging in for the owner, moving a conversation between the work account
  and the pool accounts, the list view, the status bar and `--json`.

## The transcript gap PR 2 fixes

[Session identity](../states-and-hooks.md#session-identity) holds the rule: the hook checks a
transcript against the projects tree of the `CLAUDE_CONFIG_DIR` claude runs with, and the
board against its own environment's. What several accounts add, read from the code and not
yet shown by a test:

- The board is started once, under one account, so it refuses the transcript of a pane on
  any other account. That tile loses the doing line, the model, the context and the subagent
  tree.
- With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the hooks see no `CLAUDE_CONFIG_DIR`
  ([Agent view and background jobs](../states-and-hooks.md#agent-view-and-background-jobs)).
  The hook then refuses another account's transcript too, and leaves `@cockpit_cfg`
  unset, which reads as `~/.claude`.
- PR 2 makes the board accept a transcript under the projects directory of any account. It
  must not name the default account for a pane whose hooks ran
  under the scrub, since the hook could not see that pane's directory. #1601 carries this
  case.

Third-party code is cited at CLIProxyAPI commit dbe641f2 and claude-swap commit 9bc83a5c.
