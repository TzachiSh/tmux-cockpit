---
name: cockpit-ask
description: How to tag the options of an AskUserQuestion with your recommendation, the risk, whether it can be undone and a quantity, and the question with the action it asks for, so the tmux-cockpit question window can show them. Use before each AskUserQuestion call.
---

Put the tags at the end of an option's `description`, after its text, one space between them.
Never put them in the label. Copy the forms exactly: write them in lower case, one space after the colon.

- `[rec: <why>]` on the option you would pick, with the reason in one line and no `[` or `]` in it.
- `[risk: low]`, `[risk: medium]` or `[risk: high]`: the harm if picking it goes wrong.
- `[undo: yes]` or `[undo: no]`: whether it can be undone afterwards.
- `[qty: <name> <number><unit>]`: a number to compare the options by, no space before the unit.
  Give it on every option or on none, with the same name and unit. The name is one word, as in
  `build-time`, and the number is digits with an optional decimal part, no comma. The name and
  unit are lower case, and the unit is letters or `%`. The question window then draws bars.

Tag only what you know and leave out the rest. A `rec` option that is `[risk: high]` or
`[undo: no]` is not shown as recommended, so never soften those two for it. Give each tag once.
There is no tag for the easiest option: say it in the `rec` reason. cockpit also reads `rec`,
`risk` and `undo` written with capitals. A tag in any other form is shown as text.

    description: "Keep the old table and copy rows in batches [rec: no downtime] [risk: low] [undo: yes] [qty: time 40min]"
    description: "Rewrite the table in place [risk: high] [undo: no] [qty: time 5min]"

When the whole question is whether to do one of these three things, end its text with the tag:

- `[cockpit: merge pr=<number>]`: merge that pull request.
- `[cockpit: cleanup-lane branch=<name>]`: remove the worktree and branch of a merged lane.
- `[cockpit: continue-queue]`: go on with the next item of the queue.

    question: "The reviewer says MERGE and CI is green. Merge it? [cockpit: merge pr=1234]"

Any other question gets no action tag. The tag only names what you ask. It approves nothing, so
wait for the answer.
