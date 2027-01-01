# Accounts and allowance warnings

How cockpit runs claude on each of your Claude Code logins, and warns as an allowance runs low.

## Accounts

Claude Code keeps each login in its own config dir, the `CLAUDE_CONFIG_DIR` a `claude` runs
with ([authentication](https://code.claude.com/docs/en/authentication)). The accounts are those
folders in your home, with nothing to set (#1814):

- `~/.claude`, Claude Code's default, is `main`.
- Each `~/.claude-<name>` folder is `<name>`: `~/.claude-2` is `2`. The name is letters, digits,
  `-` and `_`, and not `main`. A link to a folder listed already is left out.
- Such a folder is an account when it shows use, when `@cockpit_pool` names it, or when
  Add account made it, which marks it with an empty file in it, `.cockpit-made` (#2714). Use is a
  login in its `.claude.json` or a `projects` folder, which a session on any login leaves. So
  a folder another tool made under that name, holding
  only its own settings, is none. One used is an account whether or not it is still logged in:
  the picker asks its claude and marks one that is not (#1846). The pool is read only when a
  folder needs it.
- `cockpit-tui accounts` lists them, and then, on stderr, each `~/.claude` or `~/.claude-…` it
  skipped and why: a bad name, one named `main`, not a folder, one it cannot resolve such as a
  broken link, the same folder as an account listed, or a folder never used, with the two ways
  to let it in: log in once with `CLAUDE_CONFIG_DIR` set to the folder, or name it in
  `@cockpit_pool`. When a folder needed the pool and tmux did not give it, `accounts start`,
  `accounts switch` and `accounts token` say so with a name they do not find, and the board
  logs it. When it cannot read your home folder it lists none and says why. The board then
  names no account and logs why at each refresh.
- They are listed `main` first, then all-digit names by number, then the rest.
- `cockpit-tui accounts dirs` prints each account's name and folder, a tab apart, a line each,
  for a script (#2062). It reads no `@cockpit_pool`, as `install.sh --check` reads it and may
  run with no tmux, so a folder only the pool lets in has no hooks row there.
- The board reads the folders at each refresh, so a new one shows with no restart.

With two accounts or more, the board names the account on each agent's row and tile, and the toolbar under Claude Code's text box names the pane's (#3238), as `account work` and `main`. With one there is none to tell apart.
Where not all fits, the toolbar takes away the thinking level, half of each bar, the numbers of skills and MCP servers, the word `used`,
the bars, the model's name and then the account, which it never cuts. So a wider window never shows less of the account. Without it, the
rest that fits comes back. The toolbar shows a
name only where it is sure: none where the board says `account ?`, none until the hooks recorded this very claude, and neither a name nor a limit
when tmux cut its read of the pane.

- The name is that of the folder the pane's hooks saw, `@cockpit_cfg`. A pane whose hooks saw none
  runs on `~/.claude`. With `CLAUDE_CODE_SUBPROCESS_ENV_SCRUB` on, the hooks see no dir at all, so
  the board says `account ?` and never guesses the default
  ([Agent view and background jobs](reference/states.md#agent-view-and-background-jobs)). So it
  does for a dir with a control character in it, a byte 0x00-0x1F or 0x7F in any locale, which the
  hooks cannot record. A dir holding a C1 character or U+2028/U+2029 is recorded since #2404, in a
  UTF-8 locale too.
- A claude started with a key or token of its own pays with that, and not with its folder's login, so the board says
  `account ?` (#3408). The hooks look for the login variables below (`ANTHROPIC_API_KEY`, `CLAUDE_CODE_OAUTH_TOKEN` and
  the like) in their own environment and in the one their claude was started with. They keep only that one is set, as
  `@cockpit_cfg_unseen key`, never which one or its value. Claude Code never hands `CLAUDE_CODE_OAUTH_TOKEN` to a hook, so
  one that only a settings file sets is not seen. Nor is a key from `apiKeyHelper`, and with the env scrub on, one from a
  settings file. Where a claude has such a variable and uses its login all the same, as after a no to the key, it still
  says `account ?`.
  One that ran before cockpit was updated to this keeps the name of its folder's account until its next hook. `m` and auto
  mode leave an agent whose own key pays.
- A pane in a folder that is no account says `account ?` too. So does a claude whose hooks have said nothing yet, also in a pane
  where another one ran before: a name holds only for the very process the hooks named, or the one that `m` or `R` resumed there.
  Where `m` starts a new session, it says `account ?` until the first hook, and all the time in an account without cockpit's hooks.
- The board reads a transcript under the `projects` dir of any account, after its
  own, so a pane on another account keeps its doing line, model, context and subagents.
- Each account's newest allowance reading is kept in `tmux-cockpit/accounts/<name>` under the
  state folder (`XDG_STATE_HOME`, else `~/.local/state`), from the status line of any pane on
  that account, and from the accounts picker, which asks for it (below). A status line counts only when it shows a new answer: one that is
  drawn again has the last answer's figures, which can be hours old. One that gives a window a lower share under the same reset
  does not replace a reading younger than 61 minutes, as a slow answer can end after a newer one. `cockpit-tui accounts` lists each
  account and its folder with it, and with `closed 2h10m` while the account is closed: a window of its newest
  reading at 100% whose reset, plus 60 s, is still ahead. The status line rounds a share up, so a
  window 99.01% used reads 100%. A line says `no reading` when no pane on the account has
  passed a reading yet and the picker has read none, `reset since its reading` when each window of its reading has reset
  since, `cannot read its reading: <why>` for a file it cannot read, and
  `not a reading: "<text>"` for one that holds no reading.
  So does an `accounts/` folder that is a link, another user's or open to others: no
  reading is kept there, and each account's line gives the folder's refusal with what to do
  (#1921).
- An account whose plan limit the account mod saw answered is closed too, whatever its reading says
  ([Switch through the account mod](#switch-through-the-account-mod), #3089).

Give each folder a UTF-8 path with no control character: a hook cannot record another on its
pane, and the board then names no account for that pane
([reference/states.md](reference/states.md), #1601, #2401).

Log in once per folder, with `CLAUDE_CONFIG_DIR=~/.claude-2 claude` and so on, and start each
pane's `claude` with its account's `CLAUDE_CONFIG_DIR`. `prefix + q` does that for you. It
opens the accounts picker, a row per account: its number, its name, the email of its login, then for the
5-hour and the weekly window a bar of what is used, the share used and the time to the reset. An account
reads as its folder is named, `main` or `account work` for `~/.claude-work`. A window that is low has a `⚠`, and its time has its colour. One that runs
ahead of its pace is low too: a line under the list says when it is used up for the chosen account, `⚠ 5h runs out in 45m`.
`none` stands for a limit that the account doesn't have, and `0%` for one of which nothing is used: it has no reset time yet.
In a wide window the limit of one model has a column, `Fable 42%  4d`. Else the line under the list says it for the
chosen account. Where there is no room for the header, as on a phone, each row has `5h` and `7d` in it, and only a low
window has its time. The popup is as wide as the emails need and as high as its rows, and no column moves when an answer comes.
Short of room, the bars get shorter, down to 4 cells, before the limit of one model loses its column. As at 97 columns, they go before an email is cut, and a low window keeps its `⚠` and its colour.

With two accounts or more, each row ends with the number of Claude agents in this tmux server that the account pays for, by
the board's own list: an agent billed to another account counts there. A line of its own under the list names those of the
chosen account, as many as fit, `On account 2: Cleanup, Helper, 4 more`. On a phone that line has the number too, `2 agents: …`.
Agents whose account the board can't tell count for none, and a last line names them, `1 agent, account unknown: Docs`.
The picker reads them as it opens and with `r`.

**How it gets the limits.** It opens with the readings that are kept. It asks each account whose reading is more than
5 minutes old, or that it has not asked for 5 minutes, as only its own question gives the limit of one model. It asks them all at once, and `r` asks all of them. Add account asks once after the login. Nothing asks in the background.
The question is `claude -p /usage`, which makes no model request and uses nothing of the limits. It needs Claude Code 2.1.273.
It runs in safe mode, so it starts no hook, plugin or MCP server, in the empty folder `tmux-cockpit/anthropic-none`, with
the environment of the login check below. Cockpit never reads the login's token. The 5-hour and the weekly limit go
into the account's reading, the file the status line writes too, and the newer one wins. Only a change of the plan lowers a share before its reset. So one
that is 1 lower under the same reset is the kept share rounded otherwise: that one stays, and the row is as new as the answer. One that is
lower still, or a model's share under its kept one, shows that the answer is old: nothing of it is kept, and the row goes on saying how old its reading is.
Once the kept figure is 61 minutes old, no answer is older, so a lower share is kept, as after a change of the plan. The limit of one model goes into
`tmux-cockpit/accounts/<name>.model`, and the status line doesn't know it, so it can be older and then says so. Nothing else
of the answer is kept. Claude Code first adds up the old conversations of the account's folder, so an account with
gigabytes of them takes 10 s or more. The question runs at the lowest priority, has 60 s, and ends with the picker. The version is checked
in the same folder and environment just before, so a `claude` that picks its version by the folder is asked as the one checked.

The line under the list says `reading…` while the chosen account is asked, and how old its reading is once that is over
5 minutes. A row with no reading yet says `reading…` itself. When the
limits can't be read, a row with nothing to show says why, and the line under the list says what to do. Claude Code can
give figures up to 60 minutes old when its own request is refused, and doesn't say so. Cockpit sees it only where a share is
lower than the kept one, as above. Else the row shows them as new.

The email is `oauthAccount.emailAddress` in the account's global config, `~/.claude.json`
for `main` and `<folder>/.claude.json` for the others. The picker reads that value and
`oauthAccount.organizationUuid`, which Add account compares, and nothing else of the file, and
only draws the email. A long email is cut at its end, in the list and in the title.
The email column is at least 20 cells wide, or the longest email's width when that is less.
Narrower than that, the title shows the selected account's email, or `no email`, in place of
`start Claude as`. With no email on any account there is no email column. An account with no
email, or none left once its control and bidi characters are
dropped, shows a dash. One whose global config cannot be read, or is not JSON, shows `email unknown`
in its place, in the column or the title, and the reason is logged in `tmux-cockpit/tui.log` as
`accounts pick: <name>: email unknown: <reason>`. A window takes `@thm_running` while it has room, `@thm_error` when it is low, which is at its
warning line ([Allowance warnings](#allowance-warnings)) or ahead of its pace, and `@thm_needs` when it is used up. The
toolbar under Claude Code's text box goes by the same rules. A reading 5 minutes old or
more is drawn dim. As the picker opens it
asks each account's `claude auth status` whether that folder is logged in: a name is faint until its
answer comes, but for the lit one, a folder that is not logged in says `not logged in` in place of its windows, and one
whose claude gives no answer says `login unknown`. Each check runs for at most 10 s, and one still
running when the picker exits dies with it. The reason is logged in `tmux-cockpit/tui.log`
under the state folder, or in the file `COCKPIT_LOG` names, as `accounts pick: <name>: login
unknown: <reason>`. The reason is, for example, `<claude> auth status gave no answer in 10s`
for a check that ran out of time, or `the check ended with no answer` when a check ended
without answering. Each check reads Anthropic profiles from `tmux-cockpit/anthropic-none` under
the state folder, made 0700 when missing and kept empty, so an active profile in
`~/.config/anthropic` or `ANTHROPIC_CONFIG_DIR` does not count as a folder's login (#2541). When
that folder cannot be made, is not a private folder or holds anything, every row says
`login unknown` with that reason, and no check runs. A folder whose `settings.json`, or Claude
Code's managed settings, set `apiKeyHelper` is not asked either: claude would answer for the
helper's key, not the folder's login. Its row says `login unknown`, and the logged reason names
the file (#2606). So does a settings file that cannot be read or is no JSON, whose reason is
`cannot tell whether <file> sets apiKeyHelper: <why>`.
On a narrow client the bars go from 10 cells to 5, then only the numbers stay. `1` to `9`, or Enter on a row, opens a new window in the pane's work folder, the one the board
shows, and for a shell pane its `@cockpit_dir` when that is a folder, else its cwd (#2467),
running `claude` (`COCKPIT_CLAUDE` when set) under that account. The account whose dir
is `~/.claude` starts with `CLAUDE_CONFIG_DIR` unset, as you logged it in, since with it set Claude
Code would look for its global config in that dir and not in home. Each start also removes the
variables that would log claude in from the environment instead of the folder, such as
`ANTHROPIC_API_KEY` and `CLAUDE_CODE_OAUTH_TOKEN`, since one set in tmux's environment would run
every account on that key. Each start, and each restart a switch makes, reads Anthropic profiles
from the same empty `tmux-cockpit/anthropic-none` as the picker's checks (#2612). Claude Code takes
an active profile in `~/.config/anthropic` or `ANTHROPIC_CONFIG_DIR` over the folder's `/login`
when it is a federation profile, and once that login stops working when `ant auth login` wrote
it, and bills the profile's organization. When that folder cannot be made, is not a private
folder or holds anything, no window opens and stderr says why. A closed account can be picked
too. With no account at all, the key shows why. With no state folder, when neither
`XDG_STATE_HOME` nor `HOME` is an absolute path, it says so and opens no picker. The key is bound
with one account or none too.

**Rename an account.** The picker's `n` asks for a new name of the chosen account. Its name is its folder's, so the folder moves
from `~/.claude-2` to `~/.claude-work`. `main` can't be renamed, as its folder is Claude Code's own. The name follows the rules of a new
account's, below. Nothing moves while a Claude runs on the folder, in tmux or outside it, or while the account pays for an agent
on another one: the picker names them, and what you typed stays. Cockpit finds them by the processes of this computer, by the
folder's `sessions/` files and by what its hooks noted for each pane, also where the account shows as `account ?`. It can't see a
Claude on another computer that shares your home, nor one in a container whose folder its hooks didn't see.

Nothing moves either while another account uses the folder by a link, such as a shared `projects`, or while another `~/.claude-*` is
itself a link to it, as the agents there would lose what the link leads to. The picker names the link and where to point it after
the rename.

With the folder go the account's reading, its token, `@cockpit_pool` in tmux and in cockpit's saved settings, the folder in each
saved layout, and `CLAUDE_CONFIG_DIR` in tmux's environment. In the folder each whole path that lies under it is corrected in
`settings.json`, `settings.local.json`, `.claude.json`, the lists of plugins, Claude Code's own guard for `rm` and the links, and no
other byte of them. Your login comes along as the file it is, and old conversations aren't touched: they open with
`--resume` as before.

The picker names what it leaves to you: files of your own in the folder that still have the old path, such as `CLAUDE.md` or a hook's script, a file that a linked folder leads to, as another account's `plugins`, each line of your tmux.conf that still says the old name, and each open shell that still
points at the old folder. A Claude started there makes that folder again, empty. Only the tmux server you are in is changed. In another one the
options and the environment keep the old name, and the picker can't see them.

All of it happens or nothing. A step that fails takes the others back, and the picker says why. The steps are first written to
`tmux-cockpit/rename.json` under the state folder: the names, the folders and which files change, none of their text. So a rename that
was cut off, as by a stop of the computer, is ended by the next start of cockpit or of the picker. It is put back, or finished when every
step was done. It is finished too when there is another folder with the old name by then. That one stays as it is, and the picker
names it. When it can go neither way, the picker says what is in the way and which folder has your login and conversations, and the
account still starts. While a Claude runs on the folder, it waits and says so. What cockpit
can't tell ends no rename: when tmux doesn't answer, when the tmux server it was begun in still runs beside yours, or when a folder can't
be read, the picker says that the rename isn't finished, and `rename.json` stays. Put right what stopped it, and the next opening of the
picker ends the rename. Only when neither name has the folder that was renamed may you delete `rename.json`, to leave everything as it is. The
folder is known by its inode, so one that a backup brought back is another one. The token
and the saved layouts can then still have the account's other name. A file that has the new name's path before the rename is named, and nothing
is changed, as the way back could not tell the two apart.

Add account, the picker's `a`, asks for the new account's name under the list. Enter makes
`~/.claude-<name>` with it at once, and Enter with no name makes the next free `~/.claude-<N>`, from
2 up. A name has letters, digits, `-` and `_`, and at most 12 of them. One that breaks this, `main`,
or one whose folder is there already is refused with the reason, and what you typed stays. `esc`
goes back to the list. An account whose folder you named yourself may have a longer name. The folder
gets an empty file, `.cockpit-made`, which only you can read. It says that Add account made the
folder, and a folder without it is an account all the same once it is used. Then Add account opens
a window beside this one that runs `claude auth login` under it, with your own Anthropic
configuration folder, since a sign-in to a Console account without an API key is kept there as a
profile (#2612). If tmux refuses that window, the folder goes again. If tmux does not answer in
2 s, the window may still open, so the folder stays, and Add account names it and says that
nobody is logged in there and it is safe to remove, if no Add account window opens (#2695). Once the
login ends, by itself, by
Ctrl-C or as you close the window, the window asks `claude auth status` whether the new folder is
logged in, with `CLAUDE_CONFIG_DIR` set to it, no API key, token, cloud provider or Console
profile from your environment, and Anthropic profiles read from the same empty
`tmux-cockpit/anthropic-none` as the picker's checks (#2541). It says `checking the login with
claude auth status (up to 30 s; Ctrl-C cancels)` while it waits. If the login did not finish, or you
press Ctrl-C while the window waits for that answer, the window removes the folder it made and says
so. When claude gives no answer, as when it crashes, the window says what happened and leaves the
folder. So it does when the new folder's `settings.json`, or Claude Code's managed settings, set
`apiKeyHelper`, or one of them cannot be read or is no JSON: the window says `no word on whether
<dir> is logged in, as <why>, so it is left as it is and no step ran`, `<why>` naming the file, and
no `auth status` runs, so it does not say it checks the login (#2606). At the Enter prompt, Ctrl-C
closes the window too. A window closed at any point, during the login or during these steps, does
not cut them short: they run to their end with no window to show what they did. That needs
`/dev/null`, which the window opens before the login; when it cannot, it says so there.

Once logged in, the window says so with the login's email,
`account <name> is logged in as <email>, its folder <dir>`, or says
`account <name> is logged in with no account email (an API key or token login), its folder <dir>`
for a login by API key or token, which leaves no email in the folder's `.claude.json`. A
`.claude.json` that cannot be read, or that is not JSON, is not taken for such a login: the window says
`account <name> is logged in, but its config could not be read: <why>, its folder <dir>`. When another
account has the same login, the same email in the same organization (`oauthAccount.organizationUuid`
in both `.claude.json` files), the window says
`account <M> has the same login (<email>, same organization); both folders stay. If you didn't mean
to add it twice, remove <dir>.`, `<dir>` being the new folder. It removes neither folder. The same
email in another organization, or with no organization on either side, is a login of its own and
gets no warning. When another account's `.claude.json`, or the list of accounts, cannot be read,
the window says it cannot tell whether that account has the same login, and why.

Then the window installs cockpit's hooks for the new folder, as `install.sh --hooks` does
with `CLAUDE_CONFIG_DIR` set to it. Then it gives the new folder the folders `main` trusts, so
claude does not ask again there: each `true` trust value in `~/.claude.json` moves under its
folder's path into the new folder's `.claude.json`, and nothing else of that file is copied. It
writes only while the board sees no claude on the new folder. The board does not see one started
outside tmux, or one in a pane whose cockpit hooks have not run on the folder, such as a claude
started on it before its hooks were installed. The window waits for Enter, so you can read what it
did. A folder you logged in by hand has no cockpit hooks until you run `install.sh --hooks` with
`CLAUDE_CONFIG_DIR` set to it. A load of the plugin names the account of the first such folder,
and `install.sh --check` names each folder (#2062).

Before that, the window offers a setup-token for the new account, for a switch through the account
mod ([An account's setup-token](#an-accounts-setup-token)). Enter skips it, the default, and says
how to keep one later. The answer shows as you type it. Any other answer than `y` or `n` is asked once
more. It may be a token pasted there by mistake, so the window clears its screen and the pane's tmux
history at once, also after Ctrl-C, and keeps nothing of it. `y` names the login to sign in
as, runs `claude setup-token` under the new folder, then asks for the paste as `cockpit-tui accounts
token` does, with echo off, into the same file. A paste that is not one setup-token is asked once
more. `claude setup-token` draws the token on the window's screen, so once it has run the window
clears the screen and the pane's tmux history, and after a kept token it deletes each tmux paste
buffer whose text is exactly the token, as a copy in tmux's copy mode leaves it, and says how many.
A buffer that holds the token among other text stays. Out of its reach: the terminal's own
scrollback outside tmux, and a clipboard you copied the token into.

The window's copy writes nothing, and says so, when `~/.claude.json` is not there or trusts no
folder, or when the account's folder has no `.claude.json`, which the copy never makes, or already
trusts every folder `main` trusts. It writes the new text to a temp file beside that file, renames
it over the file and puts the file's mode back.

Each start from the picker on an account other than `main` copies the same way, before claude
starts, so a folder you trust under `main` later does not ask again under the others. While the
board sees a claude on that account, or cannot tell (as when tmux cut the pane listing at each of
three reads), the start copies nothing. Nor does it when
`~/.claude.json` or the account's `.claude.json` cannot be read or parsed, the account's is not a
file, or the write fails. The popup shows why until `Esc`, `q` or a tap. claude starts either way.
`main`'s own files are never written. The new window enters its folder itself before claude starts.
When that folder is gone by then, or can't be entered, claude does not start, the window closes,
and tmux shows `cockpit: Claude for <name> didn't start, this folder is gone: <dir>` until
a key is pressed.

With no account at all the key lists none, so start `claude` once to make `~/.claude` first.

Keep one login per folder: two folders on one login drift apart when the server rotates the
refresh token. Each folder keeps its own sessions, prompt history and settings.

`cockpit-tui accounts switch %N` moves pane `%N`'s claude to another account, the next open one
of `@cockpit_pool`, the accounts it may use, in order:

```tmux
set -g @cockpit_pool "main 2 3"
```

It takes the first account in that order that is not the pane's own and is not closed, as
`cockpit-tui accounts` lists it.

When the conversation goes on under the new account and that account belongs to another organization,
Anthropic can [refuse it with a
403](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#another-organization-403).
Then switch back to the first account, or send `/clear` for a new conversation.

When the pane's claude has the account mod loaded
([Switch through the account mod](#switch-through-the-account-mod)), the switch restarts nothing.
It bills the pane to that account, and the mod sends the pane's next model requests on the
account's setup-token (see An account's setup-token below), in the same claude and conversation. It
says `%N is billed to <b> through the account mod` on stderr. A pick that is the pane's own login
account drops the bill instead. The tile then names `<b>`. While a pane has a bill, its status line
files no reading for any account, and neither the tile nor the toolbar shows a limit, as no run has shown whose allowance it reports then.
Each set of the bill goes twice with `-q` in one tmux call, since tmux's format time limit can cut
an option's name and lose that set (#2774), and the switch then reads the bill back. When tmux does
not hold what was written, it says `%N is not billed to <b>: tmux holds bill "…", file "…", said
"…"; switch again` and exits 1. When the bill it holds already names `<b>`, a new switch would move
on from `<b>`, so the line says to switch on to another account and back instead. The mod may write
`on <b>` into what it said between the write and the read, and that counts as the bill landed.
A switch back to the login account needs only the bill gone, as the mod bills nothing on an empty
bill, whatever its file and what it said still hold. A pane gone by then is said too, with exit 1.
A read back tmux cuts three times or fails exits 4, as a write tmux did not answer does: the bill
may have landed, so the board's note and auto mode's log give the line as it is and never say the
pane stayed.

Otherwise it restarts, and says why on stderr: `%N restarts under <b>, not through the account mod:
<why>`. The reason is that its claude has not loaded the account mod, that the mod's mark names
another claude than the one the pane runs, that Claude Code's built-in
guard keeps the pane's model requests from the mod, that the mod would refuse the account's
setup-token file (`<b>'s setup-token file at <path> is refused: <why>`, as the mod would refuse the
bill at the next prompt), or that the mod refused the account's token, with the mod's own reason.
In its words:
`its claude has not loaded the account mod`,
`its claude is not the one that loaded the account mod`,
`Claude Code's built-in guard keeps the account mod off this pane's model requests`, or
`the account mod refused <b>'s token: <why>`. Before it bills, the switch asks only
`cockpit-tui accounts kept`, which refuses a missing token file and one its rule in
[Switch through the account mod](#switch-through-the-account-mod) refuses. The mod's other
refusals listed there come at the pane's next prompt, after the bill.
A claude that has sent no model request yet has no
mark, as the mod writes `loaded` at its first one, so it restarts too.

The restart keeps the conversation only when the two accounts share one `projects` folder, so that
both read the same transcript file (#2902). The new claude then resumes it, in the folder the session
started in and with the flags `R` keeps, and the line ends `; it resumed session <id>`. A switch back
resumes it too, with every turn. `m` goes to the next open account after the pane's, so with three
accounts the way back can take more than one press, and an account whose limit is reached is passed
over until it opens. An account that Add account made has a folder of its own, so there the switch
asks. A copy of the transcript is not resumed, even one with the same bytes: the resume would add to
one copy, and the way back would find the other older. The
switch then waits up to 30 s for the new claude to show. A resume that fails exits 4 and says so,
and the pane stays with claude's words. A claude with no conversation yet, one with no turn and no
transcript, restarts as a new session in the pane's folder. In every other case the conversation would be
lost, or cockpit cannot tell: `<b> keeps its conversations in a folder of its own`, or the session, its
folder or its flags cannot be read. The switch by hand then refuses with
`%N was not restarted: a restart would lose its conversation, as <why>: pass --yes=conversation to
restart it anyway`, the board's `m` asks, `The new Claude would start without this conversation:
<why>. Restart anyway?`, and auto mode leaves the pane and logs why. When the resume would start
claude without something that changes its session, as `R` names it, a person is asked for that too
(`--yes=dropped`), and auto mode leaves the pane. Onto an account other than
`main`, it first copies main's trust the same way a start from the picker does, and restarts the
pane either way. It copies before its last look at the pane, so a switch that look refuses can
leave that account trusting folders `main` already trusts. That is harmless: it grants nothing
`main` has not, and the account's next start makes the same copy. The old conversation stays in
the old account's folder. The pane then runs claude
directly, as a window from the picker does, so a shell you had
in that pane ends with the restart, and the pane closes when that claude exits. An account left out
of the pool, such as a work login, never takes a pane.

Before a restart, the switch asks the account it picked whether its folder is logged in, with
`claude auth status` as the accounts picker asks it, for up to 10 s (#2696). It asks that account
alone, and only for a restart: a bill through the account mod goes out on the account's
setup-token, not the folder's login. A folder claude says is not logged in is passed over, and the
switch takes the next open account of the pool. Its line then ends with `; passed over <b>, not
logged in: start a claude under it from the accounts picker and run /login`. With no account
left it moves nothing and says `no other account in @cockpit_pool is open: <b> not logged in, …;
to log in, start a claude under it from the accounts picker and run /login`. A check that gives
no answer in time, or one it cannot read, moves nothing either: `%N was not restarted under <b>:
no word on whether <b> is logged in, as <why>`, and no other account is tried. The check comes
after the restart's other refusals and before the switch writes anything. Each account asked can
take up to 10 s, and the board's `m` shows `cockpit: checking the login of <b> (up to 10 s)` while
it waits. Since the pane can change in that time, the switch reads it once more right before it
writes, and moves nothing when its claude started working, by the same between-turns rule and for
the same asker as the first read, a claude it first read as done that has no state or `error`
by then included (#2671), was restarted by another switch, or is on another account than when the
switch first read it. Its reason then says which, and ends `nothing changed`, and its last line says
`%N works again, so nothing was done. Try again when it is done` or `%N changed meanwhile, so nothing was done.
Look, then try again`.

A restart, a start from the picker, the board's `o` and a layout restore refuse an account whose
`settings.json`, or Claude Code's managed settings in `/etc/claude-code/`
(`managed-settings.json` and the `*.json` files in `managed-settings.d/`), set `apiKeyHelper`:
its key outranks the account's sign-in
(<https://code.claude.com/docs/en/authentication>, "Authentication precedence"), so that claude
would run on the helper's key while the tile names the account. The refusal names the file, and so
does one for a file that cannot be read or is no JSON (#2606). A project's `.claude/settings.json`
is not read. A switch through the account mod is not refused: the mod sends the bill's token in
place of the helper's key.

In the tmux call that starts a new session, right after `respawn-pane`, the switch unsets each pane
option that the hooks, auto mode and the account mod wrote about the old claude (`CLAUDE_RECORD` in
`tui/src/data.rs`).
tmux stops a command list at a command that fails, so a respawn it refuses unsets nothing. The
folder's options, `@cockpit_dir`, `@cockpit_cwd`, `@cockpit_folder` and `@cockpit_dir_before`, stay,
and the new claude starts in that folder. Until the new claude's hooks run, the tile shows no state
and names no account, and a layout save records no config dir for the pane. A restart that resumes
names the new account at once: right after `respawn-pane`, in the same call, it writes that account's
folder in `@cockpit_cfg`, so the tile is right for a claude with no cockpit hooks too. It unsets what
the account mod wrote, the old account's allowance and the spent mark. It ends the old claude's
state too, so the tile shows none until the new claude's hooks write one. After a resume that failed
the pane is not on the board any more. It stays open with claude's words, and the message names its window.

It moves only a claude between turns, and none of whose background subagents still runs, since
a restart would lose a turn still running and end those subagents, and through the account mod
one turn's requests go out on one account. Its hooks' `done` is between turns, and so is their
`error`, which is how a turn that hits its limit ends. Auto mode moves nothing
else, and after an `error` it restarts nothing ([Auto mode](#auto-mode)). For the switch by hand and the board's `m`, a claude whose hooks set no state, or `error`,
may still run a background command: Esc fires no `Stop` to list it, nor
does a claude that has had no prompt yet, and a turn that ends in an error fires `StopFailure`,
which lists none either (#2671). Such a claude moves through the account mod, which ends nothing,
at once. Before a restart the board's `m` asks "A background command may still be running.
Claude would lose track of it. Restart anyway?", and `y` restarts it. A fresh claude that has
had no prompt yet is asked about too, as cockpit cannot tell it from one whose turn Esc cut. The
switch by hand restarts one only with `--yes=background` or `--yes`, and without either says why,
exits 1 and changes nothing. It asks the same way when a restart could lose unsent or queued text
(#2673): `Unsent or queued text would be lost. Restart anyway?` when the account mod's draft
mark (below) reads `1`, and `It may have unsent or queued text. Restart anyway?` when it
names another claude or there is none, as on a claude without the account mod, which is so asked
about on every restart. With a background command that may still run as well, it asks `Unsent or queued text
may be lost, and Claude would lose track of a background command that may still be running.
Restart anyway?`. Without `--yes=text` or `--yes` the switch by hand refuses with
`%N was not restarted: it holds unsent or queued text, and a restart loses any such text: pass
--yes=text to restart it anyway`, before it asks claude for a login, and its restart then runs only
while the mark still reads `0`, tested in the restart's own tmux call. That call also wants
`@panestate` to read `done` or `error`, or after a yes to the
background what the switch read, a claude with no state from its hooks or a turn Esc cut included.
With a yes to text nothing is tested in the restart's own call, so a turn that starts right then is
cut off. A yes covers only what it names, as the board passes the one its question asked. With both
reasons and neither covered the refusal names both, with a flag for each. With one covered it names
the other, and both flags, as the other's flag alone would drop the first, so `m` asks again. Another
`--yes=` value is a usage error.
The question goes by the draft mark alone, and the mark has limits. Its `1` lands one write of the
mod's after the key, so a switch that reads the pane before that write sees the older `0`. A prompt
sent while a turn runs reads `1` until a turn starts with it, or for 10 s after a turn's end when
none does, so one Claude Code holds longer reads as sent.
A claude without the account mod has no mark, so `m` asks before every restart of it. `--yes` and
`--yes=text` restart whatever the mark reads. [Auto mode](#auto-mode) lists the other gaps.
A restart ends the processes in claude's own process group; a command started in a
group of its own, or with `setsid`, outlives it, and claude loses track of it. A claude whose
turn ended while something it started still runs (`behind`,
[Background work](how-it-works.md#background-work)) is moved by hand only after the same question about a
background command, or with `--yes=background`. One whose subagents still run stays, and no yes moves it. Otherwise it moves
nothing and says why, and what to do next. The reasons include no pool, the pane's account left
out of it, no other account open or logged in, a login check with no answer, a reading it cannot
read, a pane that is busy, still runs background subagents or has subagent files it cannot read,
runs no claude or has no account (`?`), and a folder tmux could not enter.

The board's `m` runs the same switch on the selected agent. Its footer lists the key only on a
claude the switch would not refuse by that rule, and a refusal stays on the footer until a key.
The pane keeps its id, and the board comes back with it selected. The board's note is the last
line the switch wrote on stderr, with the name of the agent's row in place of the pane's id:

- `✓ cockpit: <label> is billed to <b> through the account mod` after a bill.
- `✓ cockpit: <label> is billed to its login account <b> again` for a pick that is the pane's
  login account.
- `✓ cockpit: <label> restarts under the next open account: <why>` after a restart.
- `✕ cockpit: <what to do>` for a refusal, such as `✕ cockpit: checkout is working. Change its account when it is
  done`. The switch writes two lines then: the exact reason, which the log keeps, and this one for you (#3379).
- `✕ cockpit: the account may have changed, tmux didn't answer. See the board, then try again` when tmux did not answer the
  switch's write, which may still move the pane (#2695).

After a switch that went through, the board's log gets `switched %N (<label>): <lines>`, with each
line the switch wrote on stderr.

### Switch through the account mod

How the mod takes a switch is in [docs/mod.md, Account switch](mod.md#account-switch). Only
`POST /v1/messages` goes on the account's token. `/v1/messages/count_tokens` and every other
request stay on the claude's own login.

At a prompt, the mod refuses a model request on the account's token, and sends nothing, with
`cockpit: <account>'s token was refused: <why>. Nothing was sent.`, when:

- `CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC` is set,
- the request is not to `https://api.anthropic.com`,
- the token file or its folder is refused by `cockpit-tui accounts kept`, with its why. The rule,
  `refusal` in tui/src/fleet/accounts_token.rs, takes only a regular file of mode 600 owned by
  this user that is not empty, in a folder of mode 700 owned by this user, neither of them a
  symbolic link,
- the file's sig from `cockpit-tui accounts kept` differs after the read from before it, with
  `the file changed while it was read`,
- `cockpit-tui accounts kept` gives no answer, with `the token file could not be checked: <why>`.
  A board that is missing, or older than the plugin and so without `accounts kept`, says its fix
  there, `run make tui`. A board that `scripts/tui-fetch` fetched from a release without
  `accounts kept` refuses every billed request,
- the file holds no setup-token, in `cockpit-tui accounts token`'s shape,
- the file was refused before.

No check before the send can tell a dead token in the setup-token shape, so its first request goes
out. An answer of 401 refuses it with `... It was sent once, and nothing more goes on it.`, and the
next prompt is refused before it is sent. When the mod cannot keep that mark, the deny says
`... it was answered 401, and the mod could not keep that mark.` and then
`It was sent once, and the next prompt goes out on it again.`, and the next prompt goes out on that
token once more.

A token can be another account's: `claude setup-token` makes one for the account the browser is signed
in to. The first answer on a token names its organization, and cockpit compares it with the login in the
account's folder (#3088). When they differ, that answer still reaches you, as it is paid for, and nothing
more goes on the token: the next request is refused with `it belongs to the organization of <account>, not
to <name>'s`, or `it belongs to another organization than <name>'s login` when cockpit knows no account in
it. Sign the browser in to the right account and run `cockpit-tui accounts token <name>` again. If the
login in the folder is the wrong one, log it in to the right account: the token is then asked about
again, at the first answer after the new login. Two
accounts of one organization read as the same. The compare needs a UUID on both sides, and Anthropic's
docs do not show the form of the one in the answer. So each claude's first answer on a token, or after a new login, leaves one
line in `tmux-cockpit/tui.log` under the state folder, `accounts: <name>'s token and its login's
organization: ` and then `the same`, `different` or `not comparable`. The last one means that this check
catches no wrong token.

A pane with a bill files no reading, so the mod says when the billed account reaches its plan limit
(#3089). An answer of 429 with a header whose name starts `anthropic-ratelimit-unified-` is that
limit (<https://code.claude.com/docs/en/errors>). It closes the account for every pane, for the
seconds in the answer's `retry-after`, 8 days at most, or for an hour when that header gives no such
number. The switch, `m` and auto mode then pass over the account, and `cockpit-tui accounts` and the
picker say `closed 2h10m`. At the end of its failed turn auto mode moves the pane through the mod, and restarts none (#2838). The time
opens the account again: one still at its limit then costs one failed turn, which closes it again.
Another login in the account's folder opens it too, as the limit was the old login's. So does
deleting `tmux-cockpit/accounts/<name>.closed` under the state folder. When the answer names another
organization than the login in the folder, the token is another account's: its limit closes nothing,
and the transcript says so. One that cannot be compared closes the account all the same. An account
whose folder's login names no organization is never marked closed, and the transcript says that too.
A limit on one model closes the whole account for that time. You can still start a claude
under it from the picker. A 429 without that header is a short throttle, which closes nothing.
Claude Code gets every such answer unchanged, and a mark that cannot be kept is said once on the
transcript. An answer of 403 goes on unchanged too, and refuses no token by itself: Anthropic's API also
answers one for [a conversation begun in another
organization](https://platform.claude.com/docs/en/build-with-claude/preserved-thinking#another-organization-403).

Where Claude Code's built-in guard keeps the mod off the pane's model requests, the mod drops the
pane's bill at a turn's end and says so on the transcript, in a line that starts
`cockpit: %N's bill to <account> was dropped:`, goes on
`Claude Code's built-in guard keeps the account mod off this pane's model requests,` and ends
`so they go on its login.`

The bill and the mod's marks go with the claude they were written for. A `SessionEnd` whose reason
is not `clear` or `resume` unsets them, and so does a restart, after which `R` alone writes the bill
again ([R on a billed pane](#r-on-a-billed-pane)). A claude killed or crashed
fires no `SessionEnd`, so the next claude's `SessionStart` unsets them (#2290). The session hook
writes `@cockpit_claude_pid` at a `SessionStart` from Claude Code's `CLAUDE_PID` and that
process's start time, and a `SessionStart` of another process, or one that names none, drops the
bill and the marks first. A `SessionStart` keeps a `loaded` mark that names the process starting
(#2646), since that claude's mod may write it before the hook runs. A prompt in another claude of the
same shell that `fg` brought back in front gives the pane its own session id, so it drops the bill and
the marks too (#2969). The other claude's `SessionEnd` drops them as well, with the pane's
claude name. A pane keeps one `loaded` mark, so the mod of the claude in front writes it again at its
next model request, with a prompt or in a turn that goes on, and that claude's switch goes through the
mod. A `/clear`, `/resume` or compact keeps the process, and the bill holds. Once the bill is gone, the
tile and auto mode go by the pane's login account, and the status line files its reading
under it again from the next answer on (#3254), where a pane with a bill files none.

The `loaded` mark names the claude it was written for, `loaded <pid>:<start>`: the claude process
the mod runs in, by the `CLAUDE_PID` Claude Code gives the mod's hooks, and its start time
(#2646). The switch takes the mod's way only while `@cockpit_claude_pid` names that process and it
runs in front in its pane (#3009), so once its hook has named it, as for one that a launcher started
(#2984). Only a claude in front writes the mark: one stopped or in the background gets none (#2969). A bare `loaded`, as marks were written before #2290, names no claude,
and its pane restarts at a switch by hand, and auto mode leaves it. With no `CLAUDE_PID`, as under a Claude Code that gives
none, the pane gets no `loaded` mark: `agent-state account-mod` says
`CLAUDE_PID is not set, or names no claude that /proc shows above this process, so loaded was not written`, and the mod says it as it says a write that
failed.

### R on a billed pane

`R` on a pane the account mod bills restarts it and bills it to the same account again (#2868). The new
claude's `SessionStart` drops the old bill, so the new one is written after it, and only once the
account mod shows in that claude: its draft mark, `@cockpit_draft`, names it. It waits for
the mark up to 10 s, also after the board's popup is closed. Until the bill is written, a request goes out on the pane's login account, and
the board shows that account.

- With no mark in 10 s the pane stays on its login account, and the note says so and names `m`. When tmux
  did not answer the last look, the note says that the account is not known.
- When no new claude shows in 30 s, the pane is no longer billed to `<b>`, and the note says so and names `m`.
- A switch in that time stands: `R` bills the pane only while it still runs that claude with no bill.
- `R` restarts nothing when the account is gone, or when the mod would refuse its token file.
- An account whose token was answered 401 is billed again as it was, and the mod still refuses it at the next prompt.

### A claude that `m`, `R` and a save leave

`m` and `R` act only on the claude that its hooks named in `@cockpit_claude_pid`, while it runs and is
in front of its terminal (#3009). Each refusal says what to do.

| the claude | `m` and `R` | a layout save |
|---|---|---|
| no hook named it: its hooks are off, or it is a Claude Code before 2.1.214, which gives them no `CLAUDE_PID` | refuse: send it a prompt first, or close it and start it again by hand | keeps no session |
| the named one ended, and an older one in the same shell is back in front | refuse: send the one in front a prompt first, which names it | keeps no session |
| another program is in front of it, as an editor it opened, or another claude after `^Z` | refuse: close that program or bring the claude back with `fg`, as a restart would end the program too. If it is a claude, send it a prompt. The board offers neither key on a pane with no claude in front | keeps the session, but none behind another claude |
| a script or docker runs it, and tmux names the pane by that program | refuse: close the claude and start it again by hand. The board offers neither key there | a script: keeps the session, with a note that names the wrapper. Docker: keeps none, as its claude is not in the pane's process tree |
| it runs in a sandbox | refuse, and so does auto mode: close it and start it again by hand. `m` through the account mod restarts nothing, so it goes on | keeps the session, and the restore says `without its sandbox`. Docker's, see the row above |

A Claude Code before 2.1.214 has no name after a prompt either, so there only the start by hand helps.

### An account's setup-token

`cockpit-tui accounts token <name>` keeps the setup-token of account `<name>`, as
`cockpit-tui accounts` names it, for the account mod
([Switch through the account mod](#switch-through-the-account-mod), #1817). Run
`claude setup-token`, sign in as that account, and copy the token it shows. Then run the command
and paste the token when it asks:

```sh
"$TMUX_COCKPIT_DIR"/bin/cockpit-tui accounts token 2
```

On a terminal it reads one line with echo off, so the paste does not show, and gives the terminal
its settings back after Enter, Ctrl-D, Ctrl-C and a panic. A terminal that closes before Enter, its
window closed with part of a paste typed, writes nothing: the part typed is no line. A SIGINT,
SIGTERM or SIGHUP sent from outside while it reads ends it with echo still off: run `stty sane` to
get echo back. Else it reads its whole stdin, as in
`"$TMUX_COCKPIT_DIR"/bin/cockpit-tui accounts token 2 < token.txt`.
The input, blanks around it aside, must be one token:
`sk-ant-oat01-` or `sk-ant-oat02-`, then letters, digits, `_` and `-`. It writes the token to
`tmux-cockpit/tokens/<name>` under `XDG_CONFIG_HOME`, or under `~/.config` when that is unset or
not an absolute path: a 0600 file in a 0700 folder. Run it again to replace the token. It writes
nothing, and says why, when the name is no account, when the input is empty, is not one token or
is over 4096 bytes, and when the folder is there but is a link, is not yours, or is open to your
group or others. An Anthropic API key (`sk-ant-api...`) and a claude.ai browser session key
(`sk-ant-sid...`) pasted by mistake each get their own refusal, `the input is an API key, not a
setup-token` and `the input is a claude.ai browser session key, not a setup-token`. It never
prints a byte of its input, and the token is never logged, put in a
tmux option or passed on a command line. The account mod reads the file at each model request
of a pane billed to that account, and refuses the request, sending nothing, for a why listed in
[Switch through the account mod](#switch-through-the-account-mod).

### Auto mode

`@cockpit_switch` says when the switch runs. `key`, the default, leaves it to the board's `m`.
`auto` also runs it, at the end of a turn and when an account closes, for a claude whose own
account is closed:

```tmux
set -g @cockpit_switch auto
```

At each turn end of a pane's own claude, done or stopped on an error, its hook has tmux run
`cockpit-tui accounts auto %N`. That moves the pane as `m` would, with the same refusals and those
below, but only when the pane's account is closed, by its kept reading or by a plan
limit the account mod saw. A pane whose
account is open, or that the board names no account for, stays, and nothing is said. A reading that
cannot be read, or that is no reading, leaves auto mode unable to tell, so the pane stays and the
log says why. A move shows `cockpit: <pane> moved from <a> to <b>: <a> closed <time>`, with `,
restarted: <why>` after it when the move took the restart, and `; passed over <b>, not logged in: …`
after that when the switch passed over an account that is not logged in. It goes to the log, as does
each refusal and why the move copied no trust. Any other value of `@cockpit_switch` is an error in
the log, and nothing moves.

A pane that is already idle when its account closes has no turn end to wait for. Auto mode moves
it at the closing edge: when a pane's status line passes a reading that closes its account, and
the reading kept before it did not, tmux runs `cockpit-tui accounts auto-all <account>`. The status
line waits for tmux to answer that the run started, a few ms. A tmux that does not answer holds it
for 2 s, and one that keeps losing the start for three tries. The run takes
each pane the board names that account for through the same move: an idle one moves, and the
switch refuses a busy one, whose own turn end moves it later. An account's first reading counts as
an edge when it already closes the account, as the board has just learned it is closed. The run
asks each account's login once, however many of its panes pick it, so it waits at most 10 s for
each account it picks. Nothing of those answers is kept after the run.

A pane on its login files only a reading, so its own limit closes the account by that alone. A limit
the account mod saw on another pane moves it too. No run has shown whether the status line's reading
reaches 100% before a turn fails on its limit. If it does not, the turn stops on an error while
the reading does not close the account, and auto mode leaves the pane: the log then says that the
turn failed on `rate_limit` and what the reading said.

Auto mode restarts no pane that may hold unsent or queued text (#2673, #2806). The account mod
writes `@cockpit_draft` on its pane, never the text: `1 <pid>:<start>` while the prompt box holds
text or a prompt the person sent while a turn ran waits in Claude Code's queue, and
`0 <pid>:<start>` when neither does, each naming the claude the mod runs in as `@cockpit_claude_pid`
does. Auto mode restarts a pane only while the mark reads `0` for the claude in
front, `@cockpit_claude_pid` names that claude too, and `@panestate` reads `done`, all read
in the same tmux call as the restart. Anything else leaves the pane, and the log says why: `... was not restarted under <b>:
it holds unsent or queued text; auto mode
restarts no pane that may hold unsent or queued text, and m restarts it by hand`. The other
reasons are a turn that started, and a mark that is not there or is not of the claude that runs in front.
Its next turn end, or the next closing edge, tries again. A move through the account mod restarts nothing and reads no mark. The switch by
hand and `m` ask before such a restart instead (above), and with a yes to text restart whatever it
reads.
A claude -p that a turn's Bash runs inherits the pane's `TMUX_PANE` and
loads the mod too, and writes no mark there: the mod writes through `agent-state account-mod <pane>
draft`, behind the launch gate the hooks ask (#2797).

Auto mode restarts no pane whose turn ended in an error, a usage limit included (#2838). Such a turn
fires `StopFailure`, whose hook gets no list of the background tasks, so a background command, a
workflow or a monitor may still run, and a restart would end it or lose track of it. The pane stays,
and the log says why: `... was not restarted under <b>: its turn ended in an error, so background
work may still run; auto mode restarts no pane after an error, and m restarts it by hand`. So when a
turn fails on its limit, auto mode moves the pane through the account mod, or you press `m`. After a
turn that ended well, a `Stop` listed those tasks, and auto mode restarts the pane.

A restart ends the pane's shell, so no switch restarts a claude whose shell also holds another agent,
stopped with ^Z or in the background (#2975). `m` and `accounts switch` refuse and name it, with no
question, as cockpit cannot read what was typed in it. Auto mode leaves the pane, logs the same words
and looks again at the pane's next turn end or the account's next closing edge. The
tile reads `spent · m switches` there too, though `m` refuses until you close the other agent. A move
through the account mod ends nothing, so it goes on, and an agent that the claude runs itself does not
count.

No switch restarts a claude in a sandbox, as the new one would start outside it (#3037, #3043). A
claude is in one when its pid, mount, user or network namespace is not the tmux server's, or cannot
be read. `m`, `accounts switch` and auto mode's log say `its claude runs in a sandbox, or in one
cockpit cannot rule out, and the restart would start it outside: close it and start it again by
hand`. A claude that an FHS wrapper, distrobox or a package's own bwrap starts counts too, and so
does each one under a tmux installed setgid. The tile reads `spent · m switches` there too, though
`m` refuses.

Auto mode also leaves a claude whose account mod runs but whose `loaded` mark is not on the pane, as
when its write failed or is late (#2975). The mod writes the mark again at that claude's next model
request, and the switch then keeps the conversation. The log says `its account mod runs, but the pane
has no loaded mark of it yet`. `m` restarts such a claude.

A pane auto mode leaves on its closed account by another agent in its shell, by its draft mark, as unsent or queued text may be
lost, by a turn that ended in an error (#2838, above), by a conversation the restart would lose (#2902, above), or by its claude's sandbox (#3037, above), says so: its tile reads
`spent · m switches` after the account's name, and its list row `spent` (#2673). The tab gets no
word. Auto mode writes `@cockpit_spent` on the pane: the closed window's end as a unix second and
the claude it read the draft mark for, or after an error the claude its
`@cockpit_claude_pid` names, as `1793700000 4:5`. It writes it only while the pane's `@cockpit_bill`
reads what auto mode read when it decided, so a move through the account mod in between leaves none.
A turn that started writes none. The board shows the words only for that claude, which tmux tests in
the board's own read, only before that end, which must be digits alone, and only while `m` is
offered on the pane: a pane that runs a turn shows none. The pane's next auto run drops the mark,
and so do a switch by `m` and a restart. A run that finds the pane changed right before its write leaves
the mark as it is, since another run may have written it by then. An edit or a change that empties the box writes the draft
mark's `0` over its `1`. 10 s after that write, with no edit since and the box still empty, the mod
asks for that run through `agent-state request retry %N`: the Stop's account-auto, when the switch
is set, the pane reads `done` or `error`, and its spent mark names its own claude. The run tests
the pane again as it restarts it. The wait lets a person who empties the box to type anew keep the
new text, and it lets a spent mark auto mode writes after it read the `1` land first. A clear keeps the `1` (below), so it asks
for no retry. On a pane whose turn ended in an error, that run leaves the pane again, unless the
account mod can move it by then. A box that still holds text keeps the spent mark until the pane's next turn
end or the account's next closing edge. A claude that ends, or another that starts, changes
`@cockpit_claude_pid`, so the mark shows nothing then. The board does not read the account's kept
reading, so an account that opens again before that end, as by a reset its reading did not foresee,
keeps the words until then, and `m` still switches the pane. The other accounts may close in that
time too, and then `m` finds no open account to move the pane to.

Some gaps stay. A key pressed after the call reads the mark and before tmux restarts the
pane is not seen, as the mark's write comes one call of the mod's after the key. Claude Code gives a
submit, a clear and a stash one kind, `clear` (API types, `PromptChangeOrigin`), so a clear keeps
a `1`. A prompt the person sends, typed, through Remote Control or as a Slack ping, at idle too,
reads `1` until a turn starts with its text and that start's line has set the pane `running`
(#2862): its `UserPromptSubmit` hooks set it too, but a write tmux answers late may land after a
`0`, and with no settings hook nothing sets it before that line. A prompt that starts no main turn,
such as `/cost`, an empty prompt or one stopped with Escape before its turn started, holds the `1`
for 10 s after the submit, and then the mod asks for the retry once, as after an edit that empties
the box. A turn end's wait asks for the Stop's own run (#2806). In those 10 s `m` asks about
unsent text before a restart, as it does for a typed box. A box cleared or stashed and never sent
reads `1` until the next edit, and its pane stays. So does a box a built-in command that asks no
model clears when it raises no `prompt.submit`. Text written in the external editor
opened from an empty box raises no `prompt.edit` while the editor is open, so the mark reads `0`,
and a restart then ends the editor with that text. A prompt sent while a turn runs reads `1` until a
turn starts with its text and that start's line has set the pane `running`, or until 10 s after a
main turn's end with no turn started since (#2806). The start's line goes through cockpit-event,
which always exits 0 and drops agent-state's result, so a write tmux refused looks like one that
ran.
A prompt that went into the running turn holds the `1` for those 10 s. A queued `!` command starts
no model turn and raises no event the mod reads, so a prompt queued behind one that runs longer than
10 s loses its `1` while the command runs. Whether a turn's end reaches the mod before or after its
`Stop` hooks is not in Claude Code's logs. The queue goes out after them, and the slowest of 119,047
runs took 5.02 s, so a `Stop` hook slower than 10 s leaves the same gap. A write is tried twice. One
that tmux's format time limit cuts on both of its copies reads back wrong in the same call, so
agent-state exits 4 and the mod counts it as failed. A `1` that fails twice would leave the older
`0`, and so would the unset an unload of the mod writes, for a next load whose own writes may fail
too. So once a `0` or `1` of that claude has landed, the mod removes the pane's mark with tmux
itself after either: no mark is one auto mode cannot tell, and it leaves the pane. A `0` that fails
leaves the `1`, and the pane stays. A claude none of whose writes has landed removes nothing, so a
mark from before a reload of the mod can still stand. The mod says each failed write with its
reason, `cockpit: the draft mark could not say this pane holds your text, typed or queued, so the
mark was removed and auto mode leaves this Claude: ...`, once on the transcript and then in the
debug log alone until a write of that mark lands, and the next edit writes the mark again. While
`@cockpit_switch` is not `auto` it goes to the debug log alone. Two gaps remain. Between the first
failed try and the removal the older `0` still stands, and a restart then loses the text. A tmux
that answers nothing at all can neither take the mark nor remove it, and the line says the removal
failed too. A box read that fails, which Claude Code's API types say never happens, writes nothing,
leaves the mark as it was and says so in the debug log. A restart and a `SessionEnd` unset the mark,
but for a `/clear` or a resume, after which the same claude goes on and its mark stays right, and so
does an unload of the mod.

A claude with background subagents moves only once they are done. At the turn end, the hook that
writes which subagents are still in flight runs beside the one that runs auto mode, so a subagent
that has just ended can still read as running. The switch then refuses, the log says why, and the
next turn end tries again.

A turn end that a background shell, monitor or workflow task holds does not run auto mode either.
The hook writes no state on that `Stop`, so the turn has not ended for it (#1561). The pane is
tried again at the turn end after the task's end wakes the session.

The closing edge comes once, when the account closes. An idle pane the switch refuses then stays
until its next turn end. When tmux does not start the run, or the run stops on an error, the edge
is kept in `accounts/<name>.due`, and a status line of a pane on that account tries again a minute
or more later, while the account stays closed (#2952). The client shows the failure once for each
edge.

Two cases are not covered. A run that dies in the middle leaves the panes it had not reached, and if
no pane on the account draws a status line again, nothing tries again.

Two panes on one account can pass the closing reading at the same moment, and auto mode then runs
twice. A pane that both runs move is restarted once: the first restart's
tmux call unsets its `@cockpit_claude_pid`, draft mark and `@panestate`, so the second run's
restart finds no `0` for a named claude, leaves the pane, and the log says it was not restarted. A
move through the account mod restarts nothing, so a second one only bills the pane again.

Auto mode needs a board with `accounts auto` and `accounts auto-all`. A board below `TUI_MIN`
runs neither, and one that answers either with its usage, as cockpit-tui 0.8.4 does, is older than
the plugin. Each run then moves nothing and says so on the client with the fix: the stale line, or
`run make tui` for a board that meets `TUI_MIN` (#2087). With `@cockpit_switch key` on such a board
the line shows at each turn end too, since the board alone reads the mode. Any other failed exit
of the board is said there with its first line.

Anthropic's terms do not mention rotating between your own subscriptions, so turning auto mode on
is your own risk call.

## Allowance warnings

A tile, the accounts and the toolbar say what is used of the 5-hour and the weekly limit. A window
takes the warning colour, `@thm_error`, from the share its line gives. The option holds the share that is
LEFT there, so 10 warns from 90% used, and 3 from 97% used:

```tmux
set -g @cockpit_warn_5h 10    # 10% left, 90% used
set -g @cockpit_warn_7d 3     # 3% left, 97% used
```

- The settings screen shows and takes the share used: 90 there saves 10.
- A line is a whole number from 0 to 100, in percent. The defaults are 10 and 3. Any other value
  is refused: that window takes no warning colour, and the board's log (`COCKPIT_LOG`) says why.
- The board reads each line at the first allowance it reads. A value already read, a refused one
  too, stays until the board restarts, so a change shows on the next board.
- A read that fails gives that window no warning colour. It is tried again at the next allowance
  the board reads, and the log says so once.
- A window that runs ahead of its pace takes the warning colour too: its used share is 15 points or
  more over the share of its time gone since its reset, both as of the reading. That is the rule
  [claude-swap](https://github.com/realiti4/claude-swap) uses. It waits 24 hours after a weekly reset and 30
  minutes after a 5-hour one, when any use would read as far ahead. A tile's weekly figure then says
  `ahead`, as in ` 7d 66%, ahead, resets in 3d `.
- A window that is used up takes `@thm_needs`.
- The board does not say when an allowance runs out.
