# Answering an AskUserQuestion from the board

This page fixes the tag grammar, the rules file and the log of epic #1500. The module list,
each module's interface, the answer channel, the order the epic's children land in and the
open items are in [contributing/ask.md](contributing/ask.md). A child that needs a change here
amends this page in its own PR and says so in the PR body.

## The flow

1. An agent's main thread calls AskUserQuestion. Claude Code fires `PreToolUse`, then
   `PermissionRequest`, about 40 ms apart.
2. Two `PermissionRequest` hooks run in parallel, since hooks on one event do:
   - `agent-state needs-input` sets ▲ and the ask's key `/AskUserQuestion`, in cockpit-tui's
     hook (the pane-state plugin, #2112). It returns at once.
   - `scripts/ask-hook` (#1507) waits for an answer from the board.
3. The pane shows Claude Code's own dialog while the hook waits.
4. On the board, `a` on that ▲ row opens the ask popup (D1), on the ask the board's transcript
   fold carries for that pane (R5). Until #1507 it is read-only: its footer says
   `read-only · answer in the pane · ↵ jump`, and `↵` jumps to the pane. It offers submit
   only while the hook still waits on that ask. Otherwise it shows the ask read-only and says
   to answer in the pane: a box without the hook, a hook that timed out, or a board started
   after the ask.
5. The user answers in one of two places:
   - **The popup.** The answer goes to the hook through the store (see
     [contributing/ask.md](contributing/ask.md#the-answer-channel)).
     The hook prints its decision, the dialog closes, and `PostToolUse` clears ▲ through
     the keyed guard of its running (`panestate::ask_test`), as after a pane answer.
   - **The pane.** Claude Code applies the answer at once, and the transcript gets the ask's
     `tool_result`. The popup closes with "the question is no longer open", and the hook
     exits with no output (see
     [contributing/ask.md](contributing/ask.md#a-pane-answer-while-the-hook-waits)).

A subagent's ask has no popup. The board's transcript reader skips subagent rows
(tui/src/data/fold.rs:74-77), and the hook passes at once on a payload that names an agent.
Tool permission prompts such as Bash and Edit approvals are out of scope (R13), and `a` on
their ▲ still jumps.

## Tags

D2, parsed by `ask::tags` (#1505). The agent writes them, following the `cockpit-ask` skill
(`skills/cockpit-ask/SKILL.md`), which `install.sh` links as it does every skill. A box installed
before the skill came has no link to it until you run `install.sh` again. The cockpit makes no
model call and never guesses a missing tag (R3).

**Option tags** go at the end of an option's `description`, after its text, separated by
spaces:

| tag | value |
|-----|-------|
| `[rec: <why>]` | recommended, with a one-line reason, no `[` or `]` in it |
| `[risk: low]`, `[risk: medium]`, `[risk: high]` | the risk of picking it |
| `[undo: yes]`, `[undo: no]` | whether it can be undone |
| `[qty: <name> <number><unit>]` | a quantity, `<name>` `[a-z][a-z0-9_-]*`, `<number>` `[0-9]+(\.[0-9]+)?`, `<unit>` `[a-z%]*` |

- The parser reads tags from the end. It stops at the first group that is not a well-formed
  tag, and everything before that point stays description text. So a malformed or unknown tag
  is shown as text, and nothing is guessed.
- The last copy of a tag given twice counts. The parse stops at the one before it, which stays
  text. A `[qty: ...]` group never stops the parse: the last well-formed one counts.
- There is no tag for the easiest option. The agent can say so in the `rec` reason.
- The forms are strict. Names are in lower case, with exactly one space after the colon. Each
  tag follows a space or a line break, or starts the description. A `qty` is
  `<name> <number><unit>`, with one space and no space before the unit. Anything else is shown
  as text.
- Bars appear only when every option of the question has a `qty` of the same name and the same
  non-empty unit, and two options or more, not all 0. Each option then gets a line under its
  text: the name, a bar in the label's colour, and the number and unit as written, as in
  `size ███▊ 3mb`. The bar takes no accent, since the accent marks the agent's advice. The
  largest bar is 10 cells and the others scale to it in eighths of a cell, and every option's
  bar starts at one column: where the name and the largest bar do not fit on one line, each bar
  starts the line under its name.
  The ascii tier draws a `#` per whole cell. Under `NO_COLOR` no colour escape is written. A
  `qty` that does not compare stays in the text as the agent wrote it, moved after the rest with
  one space before it, and one whose bar is drawn leaves the text.

**The action tag** goes at the end of the question's text: `[cockpit: <action> <key>=<value>
...]`, with `<action>` one of `merge`, `cleanup-lane` and `continue-queue`, `<key>`
`[a-z][a-z0-9_]*` and `<value>` `[A-Za-z0-9._/#-]+`. The keys are `pr=<number>` for `merge`,
`branch=<name>` for `cleanup-lane`, and none for `continue-queue`. A later child that needs
another key amends this table.

- Only a question with an action tag can match a rule.
- The tag names what is asked and proves nothing. The cockpit derives every fact itself
  (`ask::facts`), so a prompt-injected agent that tags a question gains nothing past the
  never-list and the facts.
- Tags show as plain text in Claude Code's own dialog too.
- The ask popup takes a well-formed tag out of the question's text. Under the text, after the
  line `tags are the agent's own, not checked`, it puts one dim line in the tag's own values:
  `agent says this is: merge PR <n>`, `agent says this is: clean up lane <branch>` or
  `agent says this is: continue the queue`. The line claims nothing the cockpit checked. A tag
  that is not well formed stays in the text as written, with no line.

An example option and question:

```
description: "Squash-merge it now [rec: MERGE at the head, CI green] [risk: medium] [undo: no]"
question:    "Merge the lane's PR? [cockpit: merge pr=1234]"
```

## The rules file

D3, read by `ask::rules`. The owner picked JSON and an accepted copy.
JSON needs no new crate, since `serde_json` is already a dependency, and the accepted copy
gives `accept` a real diff, which a hash could not.

- The file is `$XDG_CONFIG_HOME/tmux-cockpit/ask-rules.json`, with `~/.config` when
  `XDG_CONFIG_HOME` is unset or relative, as `store::root_from` treats `XDG_STATE_HOME`.
  `ask::rules` refuses it unless it is a regular file, the owner's, and mode 0600.
- The accepted copy is `$XDG_STATE_HOME/tmux-cockpit/ask-rules.accepted.json`, with
  `~/.local/state` by default, mode 0600. Only `cockpit-tui ask-rules accept` writes it. It
  prints the diff between the copy and the file, then copies the file's bytes on the owner's
  yes, read from stdin. It refuses a file in which any rule is off. It writes through
  `store::replace_file`, the store's own writer.
- Both files are read without following a symlink, checked on the open file, and refused
  over 64 KiB or 2000 lines, when not UTF-8, or when they hold any character that
  `pick::clean` drops save a newline: a control character other than a newline or tab, a
  bidi control, or a line or paragraph separator (U+2028, U+2029). The diff
  on the consent screen then shows exactly the bytes that `accept` copies. Every name
  printed from the file goes through `pick::clean`. `accept` reads the copy for its diff, so
  a copy refused here makes it fail, even once the file is put right. Remove that copy by
  hand, then run `accept` again.
- Every rule is off while the file's bytes differ from the copy's, and while there is no copy.
  So any edit turns every rule off until the owner accepts it.
- The cockpit never writes the rules file. A promotion (D5) is the owner's own edit of that
  rule's `mode`, then `accept`.
- Any error means the rule is off and the question waits for the owner.

The file holds one object:

```json
{
  "schema_version": 1,
  "rules": [
    {
      "id": "merge-after-review",
      "note": "Merge once the reviewer's MERGE verdict and CI are green at the same head.",
      "action": "merge",
      "when": ["verdict_merge_at_head", "ci_green_on_merge"],
      "mode": "shadow",
      "cap_per_hour": 3,
      "examples": {
        "match": [{ "verdict_merge_at_head": true, "ci_green_on_merge": true }],
        "no_match": [{ "verdict_merge_at_head": true, "ci_green_on_merge": false }]
      }
    }
  ]
}
```

- `id` is `[a-z][a-z0-9-]{0,31}`, unique in the file. The log names a rule by it.
- `note` is free text for the owner, since JSON has no comments. The cockpit never matches on
  it and never logs it.
- `action` is one of the fixed set (`merge`, `cleanup-lane`, `continue-queue`).
- `when` lists names from the closed predicate list below, at least one. A rule matches a
  fact set when every predicate it names is true there. An unknown name turns the rule
  off. No predicate
  reads question text (R6).
- `mode` is `shadow` or `live`. Every new rule starts in `shadow` (R7).
- `cap_per_hour` defaults to D6's 3 and must be 1 to 60, or the rule is off. `ask::rules`
  reads it, and `ask::shadow` counts it from
  the log (#1510).
- `examples` holds fact sets, `match` for those the rule must match and `no_match` for those
  it must not, at least one of each. Either kind failing turns the rule off.
- An unknown key anywhere refuses the whole file, as `contracts/README.md` treats payloads.

`ask::rules` owns the closed predicate list, so it can check names and run examples
before any fact is read. `ask::facts` (#1509) computes each one for the PR or branch that the
action tag names:

| predicate | true when |
|-----------|-----------|
| `verdict_merge_at_head` | a `VERDICT: MERGE at <sha>` comment on the PR names its current head |
| `ci_green_on_merge` | every check passed on the merge of that head into the current master |
| `pr_merged` | the PR is merged |
| `lane_clean` | the lane's worktree has no unpushed commit and no uncommitted change |
| `queue_set` | the queue that continue-queue works from holds a next item |

A child that needs another predicate amends this table and `Pred` together.

The three first entries are merge after review and CI, clean up a merged lane, and continue
the queue, all in `shadow`. They ship in `examples/ask-rules.json`, which the owner copies to
the rules file's path, sets to 0600 and accepts, since the cockpit never writes that file.

## The log

D4, written by `ask::log` (#1510). The log is
`$XDG_STATE_HOME/tmux-cockpit/ask-answers.log`, `~/.local/state` by default, as JSON lines,
mode 0600, and never a tmux option. It is the one file that holds agent words (R5).

Each line: `t` (UTC with `Z`), `rule`, `mode`, `pane`, `session`, `use_id`, `question`,
`answer`, `evidence` (each fact with its value and where it was read), and `outcome`, one of
`would`, `answered`, `refused` (with the never-list item), `match` and `mismatch`. A shadow
`would` is compared with the owner's answer once the transcript's `toolUseResult.answers`
holds it. The promotion count (D5) is the trailing run of `match` lines for that rule, and the
hourly cap (D6) counts that rule's `answered` lines in the last hour.

## The never-list

R8, in `ask::never` (#1509), outside the rules file. No rule can switch an item off:

1. New direction, or a question no rule has seen.
2. A force push or a history rewrite.
3. Deleting unpushed or unmerged work.
4. Secrets or permissions.
5. The cockpit's own config, the rules file included.
6. A merge whose reviewer cannot be proven (#1511).

## One question view

AGENTS.md rule 4 wants one way to draw a question. The panel's lives in `chrome`, "what the
board and the panel share" (the `chrome` row of docs/contributing/tui-code.md's module table,
"Modules"), so no module is added:

- `chrome::Row { label: String, note: String, mark: String, badge: Option<String>, meta:
  Vec<Vec<Span<'static>>>, bar: Vec<Span<'static>> }`, one option as drawn. The mark goes
  before the label, and a wrapped label pads under it. The badge follows the label, or goes
  under it when it does not fit. Each set of meta parts starts its own line under the note and
  wraps like it, its parts joined by a dot, and the bar parts come last, joined by a space. The
  panel passes ★ for `parse::Opt.recommended` (tui/src/panel/parse.rs:7-11), or a blank, and
  no badge or parts.
- `chrome::question(th: &Theme, text: &str, place: (usize, usize), rows: &[Row], sel: usize,
  w: usize, inset: usize) -> (Vec<Line<'static>>, Vec<Vec<Line<'static>>>)`: the head's lines
  ("question k of N" when N is more than 1, the text, a blank line) and each option's lines,
  drawn by `chrome::tile` with each note wrapped in full under its label. The text wraps at
  `w` and each option at `w - inset`, the room inside the caller's box around it. Each option
  comes back on its own, since a box changes its line count.

The panel passes `Run::place` (tui/src/panel/app.rs:273-276) as `place` and the columns its
tablet box takes as `inset`, and keeps its taps, boxing, rounds line and footer.
The ask popup (#1506) passes its
pick mark as `mark`: `[ ]` or `[x]` on a multiSelect question, `( )` or `(x)` on another. It
passes the description's text without its tags as `note`, `★ recommended` as `badge`, and
two sets as `meta`, the risk and the undo, then `agent suggests: <why>`, each set on lines of
its own, and the qty's name, bar and number as `bar`, all worded in `ask::popup`'s
`tag_words`.

## Defaults

As the owner approved them in #1500:

- D1. `a` on a ▲ row opens the popup. Enter still jumps to the pane.
- D2. The tags above.
- D3. The rules file is `$XDG_CONFIG_HOME/tmux-cockpit/ask-rules.json`, mode 0600, and the
  accepted copy is under `$XDG_STATE_HOME/tmux-cockpit/`.
- D4. The log above, under `$XDG_STATE_HOME`.
- D5. Promotion is offered after 5 matching shadow answers in a row.
- D6. At most 3 answers per rule per hour.
- D7. For merge, the cockpit runs the merge (R9), through a shell script that `ask::merge`
  calls. For cleanup-lane and continue-queue, the cockpit answers and the agent does the work.
