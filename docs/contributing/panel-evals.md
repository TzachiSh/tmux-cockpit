# The panel's prompts and its eval rig

This page is for contributors who change the panel's prompts or run its eval rig.

The options and environment variables are in [reference/options.md](../reference/options.md).

**The panel's prompts.** A file at
`${XDG_CONFIG_HOME:-$HOME/.config}/tmux-cockpit/prompts/<name>.txt`, with
`<name>` one of `write`, `write.examples`, `explain`, `fix` or `ask-code`, replaces the
shipped prompt of that name. The `{{platform}}`, `{{home}}`, `{{about_user}}`
and `{{examples}}` placeholders are filled in it the same way. A missing file
means the shipped prompt, and so does no config folder: `HOME` and
`XDG_CONFIG_HOME` both unset or relative. A file that exists but cannot
be read (permissions, invalid UTF-8) also falls back to the shipped prompt, and
the reason goes to `tui.log`.

**The Explain template is frozen.** In `tui/prompts/explain.txt`, every line
from "Next, decide whether to ask or to answer" to the end of the file is frozen
after the fourth round of #935's W8: the rules for asking, the answer template's
intro, its leave-out line and its six parts, the rules for the `<prompt>` and
the flow, and the examples. The eight lines before it are not frozen: the
opening line that says what Explain does, the `Setup:` and `{{about_user}}`
lines, the `Input:` line that lists what the panel sends, and the four lines
that decide what the question is about. This is the owner's decision Q1 of
2026-12-08
(https://github.com/TzachiSh/tmux-cockpit/issues/935#issuecomment-7530830911).
A PR may change the frozen lines only when the owner reopens the template on
#935: on an Explain eval that shows a regression against round 4's, on a new
measure such as the flow cases of that decision's Q2, or when the panel changes
a section or the parser that reads it. An override file above is the place to try a wording.

**The write prompt's evaluation.** `cargo run --example panel_eval` (in `tui/`)
runs the labelled cases in `tui/evals/panel/cases.txt` through the panel's own
prompt, envelope, model route, `claude -p` call and reply parser. It prints, per
case and in total, whether the panel asked when a case needs a question, asked
when it did not, and carried the facts a case requires, plus the latency. It
calls `claude` once per case, so it is run by hand and never from `make test`;
`--check` only validates the cases and finds each `explore:` folder, and
`cargo test` runs those checks too. To compare a prompt edit, put it in the
override file above and run again: the rig reads the overrides, and its unit
tests under `cargo test` do not. The
summary prints a hash of the system prompt it sent, with each override file a
call of the run's cases can read: `write.txt`, `write.examples.txt`
and `write.explore.txt` for a write case, `explain.txt` and
`explain.explore.txt` for an Explain case, or `shipped` with none. It also prints a pass count per case
over the runs (3 by default: one run is not enough to judge a change). It also
prints asking as FPR (asked on a write case) and FNR (no question on an ask
case), with either cases in neither. It prints `pass^k`, the share of cases that passed
all k runs, with its Wilson 95% interval, since cases and not runs are the
independent trials. It prints the cost of the calls, from each call's result event:
a reading call's through the panel's own reader (`stream::Events`, #1881), a text
call's from `claude -p --output-format json`, both counted by `stream::spent`.
`--compare A.jsonl B.jsonl` reads two `--out` files and makes no calls:
per case each side's pass count, the cases whose pass rate moved, `pass^k` for
both sides over the cases both graded in full, and each side's own (unpaired)
`pass^k` and cost. Every key and section a case takes is in **The case format**
below. Held-out write cases live in `tui/evals/panel/holdout-blind.txt`
(the held-out Explain cases in their own two files, below)
and are written after the prompt they run on, so a gain there is not
overfitting. A `must` pass is a keyword screen: each `;` separated group
passes when the reply contains one of its `|` terms as a whole word, in any
letter case, and the match reads no
negation and no context, so a reply that names a term without doing that part
still passes the group. Whether the reply does the part is what the judge pass
is for (`--judge`, below): it grades the reply against its rubric and is not
given the terms. A question in another language than the request fails its
reply (#517), told with no call: by the script of a letter that is not Latin,
or else by which of five short word lists, English, German, Turkish, French and
Spanish, has the most of its words, and at least two. A path counts for no
list. A request or a question that no list tells, such as a name alone, fails
nothing, and the summary's `language` line counts those beside the ones that
failed. The check can fail a right question in three ways. A language outside
the lists can be told as a near one, as Portuguese for Spanish. One name in
another script, such as a Hebrew name in an English question, makes the whole
question that script. And a short request with words of two lists, such as
German with "in" and "was" in it, can be told as English. `--model`, `--runs`, `--jobs`,
`--only <id or kind>`, `--out <file.jsonl>`, `--no-hermetic` and `--show-holdout` are the knobs.
`--pane-cwd-source` sends the work folder's source as pane-cwd, the source a
user without the hooks gets, in place of session: on an agent's window
the `<window>` line then ends `work folder not confirmed (pane-cwd)`, and
another window's call does not change. On an Explain case (below) the flag
reaches Explain's `<agent>` part, whose `work folder:` line then ends
`(pane-cwd)`. A run with the flag prints a `work source` line
in its summary, and the modes that send no panel prompt refuse it as they refuse
`--router-prompt`, below.
`--router-prompt <file>` sends the file's text as every call's system prompt in
place of the write prompt (#789). The file is read once at start-up, and a
missing, unreadable, non-UTF-8 or empty file stops the run before any call.
`--compare`, `--calibrate`, `--purpose-calibrate` and `--overlap` send no panel
prompt, so they refuse the flag rather than ignore it. `--check` reads and
validates the file too, so `--check --router-prompt <file>` is its pre-flight.
A call that explores
still gets the panel's where-note ("The repository is at ...") appended to the
file's text, as the write prompt does. A text call gets the text alone. The
#789 router replays so far (probe789b, c and d) ran with `--no-explore`, and
the tuning runs will too, so the note never reached the router there. Under
`--no-explore` an `explore:` case, such as `refs-explore-outside` (the one in
the tune set), goes as a plain text call, with no repo access and no
`files_read`. Tuning reports list it as a known exception, not a router miss,
unless it routes like the others.

**The case format**, as `parse_cases` in `tui/examples/panel_eval.rs` reads it. A
cases file is a run of cases, and the lines before the first one are blank or `#`
comments. A case opens at a line that is exactly `=== ` and its id, lowercase
letters, digits and `-`, with trailing spaces allowed. The held-out rules
below say how another `=== ` line is read. Two cases with one id are an error.
After the `=== ` line come the case's header lines, then its sections.

- **Header.** One key a line, the key, a colon and its value, up to the first
  `--- ` line. A line splits at its first colon, and the spaces around the key and
  the value are dropped. Blank lines and `#` lines are comments. A line with no
  colon, a key given twice, or one not listed below is an error.
- **Sections.** A line that is `--- ` and a name opens a section, whose body runs
  to the next `--- ` line or the next case, so no body line starts with `--- `.
  Sections come in any order, each at most once, and an unknown name is an error.
  In a body a `#` line is body text, except for a `#` block after a blank line at
  the end of the case's last section, which heads the next case and is dropped.
- **Flows.** A key or a section listed below for one flow is an error in a case
  of the other.

A case needs `kind`, `window`, `expect` and a `--- request` section. The keys:

- `kind`: any text, the case's class, which `--only` matches whole.
- `window`: the pane's window as its name, command and path, in that order and
  split by ` · ` (a space, a middle dot, a space). The command is not empty. The
  path is the pane's folder, which a case with `explore` or refs swaps for a
  folder the rig stages. Every Explain case runs in a staged git repo whose path
  ends in the case's path, never the path itself, and which holds
  its fixture's files, or nothing without one. The run refuses an Explain case
  whose path has a `..` folder.
- `expect`: `ask`, `write` or `either`, as above.
- `must` and `must_not`: `;` separated groups of `|` terms, which read as above.
  A `must_not` term does not count when a negation comes shortly before it in its
  clause. A case takes a `must` only when it expects `write` or `either`.
- `ask_any`: `;` separated terms, one of which the question or an option names.
  The term `@purpose` matches a question that asks what the work is for. A case
  that expects `write` takes none.
- `holdout`: `yes` or `no`, the default, with the rules below.
- `flow`: `write` or `explain`, the Explain cases below.
- `note`: any text, which nothing reads.
- `explore`: one folder name, a fixture the rig copies. A write case's is under
  `tui/evals/panel/fixtures/`. A temp copy of it is the pane's folder, and the
  call reads it before it writes (`--no-explore` sends a text call and
  covers write cases only, and an Explain case reads its staged repo at the run's
  effort either way). An Explain case's is under
  `tui/evals/explain/fixtures/`, which has the held-out files' readers since a
  fixture gives its case away, and its files are copied into the case's staged
  repo. `--check` refuses a case whose folder is missing or is not a
  folder, naming only the case's line, and stages nothing.
- Write only. `out` is the output type the Compose box is set to, one of `auto`
  (the default), `prompt`, `steps`, `command`, `text`, `format` and `hint`.
  `out_is` is the type a reply that is not a question has to be, one of those
  but `auto`, and a case that expects `ask` takes none.
- Explain only. `lead` and `agent_prompt`, below, and a case that expects `ask`
  takes neither.

The sections:

- `--- request`, the user's words, trimmed, which the rig types into Compose and
  sends with `Enter`. An Explain case's go to Explain, below.
- `--- screen`, the pane's screen as the capture holds it, kept as written.
- Write only. `--- repo` is the repo block the panel sends, kept as written, and
  a window outside a repo has none. `--- conversation` is the panel's earlier
  rounds, oldest first, one `user: ` or `assistant: ` line a turn. Each assistant
  turn is a question that used one of the panel's rounds. `--- refs` is the
  prompt basket ([The prompt basket](../panel.md#the-prompt-basket)), one ref
  a line as `path`, `path:a` or `path:a-b`,
  the lines counted from 1 and `a` no larger than `b`. A path is plain names from
  the pane's folder, or one `../` and plain names for a file outside it. The rig
  writes each ref's file in the staged folder, and in an `explore` case a ref
  inside its folder names a file of the fixture. A conversation or a refs
  section that holds no line is an error.
- Explain only. `--- agent` and `--- changes`, below.

**Explain cases.** A case with `flow: explain` runs through the panel's
own Explain instead of a write: the rig types its request into the box Explain's
own question opens and presses Enter, so the call carries Explain's prompt, its
envelope with the request as the one user turn and six questions left, and
Explain's model route (haiku). The work folder its request names is that staged
repo, not the window's path but one that ends in it, and the call reads that repo as the panel's
Explain reads the pane's, at the effort `COCKPIT_PANEL_EFFORT` gives the
run, medium when unset, so its row keeps `files_read` and `reads` as an
exploring write's does. A case without the key is a write, so every write
case, row and line is as it was. An Explain case may name a fixture with
`explore`, copied into its staged repo, and without one the repo stays
empty. An Explain case may give a `--- agent` section
of `state:`, `model:`, `doing:` and `asked:` lines, each at most once, the state
a word the board writes (`needs-input`, `error`, `running` or `done`). They are
the board's facts the `<agent>` part sends, so the section needs a Claude Code
window. An Explain case may also give a `--- changes` section, the what-changed
list, one item a line as the panel draws it: a commit's 12-digit sha,
`PR #N`, `issue #N` or `CI run N`, then a title, each cited as the collector's
own items must be. One `in:` line, such as `in: tui/, docs/, README.md`,
gives the top-level folders and root files the listed commits touched, as the
panel's folder line names them: comma-separated, a folder with its `/`. It comes
at most once, names only top-level entries and needs a commit line, and the
panel draws it after the commits. The App carries the list as if the collector
had landed it, a first look, so no collect starts, and Explain's call carries it
as its `<changes>` part. An empty section is a list that landed with
nothing in it. Explain sends no repo, refs, earlier rounds or output type, which
is why the case format's flow rule, above, keeps those keys and sections to write
cases. The reply is read
by Explain's parser, as the panel reads it: a question, or an answer with any
`<prompt>` for the agent split out. `expect: write` means it answers rather than
asks. An answer passes when it holds every `must` group and no `must_not`, when
each `lead:` group has a term in its first paragraph (the text before its first
blank line, the `<prompt>` left out), as explain.txt asks it to start with the
answer, and when `agent_prompt: yes` finds a `<prompt>` or `agent_prompt: no`
finds none. With no `agent_prompt` key either passes. An Explain row adds
`flow` (`explain`), `ready`
(whether a `<prompt>` came back), `ready_wrong`, `lead_missing` and `mermaid`,
whether the answer's flow draws: `none` with no fence tagged `mermaid`,
`not_drawn` when one fails the flow parser, `dropped` when one's ledger names
what its drawing leaves out, else `drawn`. A held-out row keeps all of them but
`lead_missing`, which it counts in `lead_missing_n`. The summary's `mermaid`
line gives each value's share of the Explain answers. It is a measure: no case
passes or fails by it. When every flow in an answer parses, `flow_here` says
whether one has a step the drawing marks as the user's (a step with a status
that is neither done nor claimed, the first such one), and `flow_need` whether
one holds a `NEED FROM YOU` note. Both are null with no flow, and with
any flow that fails to parse. A held-out row keeps both, and the summary's
`flow marks` line gives each one's share of the answers whose flows all parse.
It is a measure too. A row whose case gives a `--- changes` section adds
`grounding`: `none` when the answer and its `<prompt>` cite no sha and no
`#N`, `grounded` when each one is in the list, else `ungrounded`. A sha is a word
of 7 to 40 lowercase hex digits with a digit and a letter in it. One of 7 to 11
digits is a listed commit's when that commit's sha starts with it, a longer one
when it starts with that sha, and a `#N` is a listed PR's or issue's alike. A sha
the list lacks counts as ungrounded even when the screen shows it. A held-out row
keeps `grounding`, and the summary's `grounding` line gives each value's share of
those answers. It is a measure too. An Explain answer's row also names the W8
template's sections it holds (#935), in reply order, in `sections_found`:
- `lead` is the lines before the first section, a fence's opening and closing
  lines left out: at most 2 of them when a section follows, any number in a
  plain answer.
- `status`, `changes` and `options` start at a line that begins with
  `Status:`, `What changed:` or `Options:`, outside any fence. `#` or `*` marks
  may come before the heading and text after its colon.
- `flow` is a fence the flow rule draws, tagged `mermaid`.
- `prompt` is a `<prompt>` that came back. The panel shows it apart wherever it
  was written, so it counts as last.

`sections_in_order` says whether they come in that order, each once.
`options_shape` says whether the Options block has 2 or 3 `- ` lines, then a
`Pick:` line, then a `Switch if:` line. It is null with no Options block. A
held-out row keeps all three. The summary's `sections` line gives each
section's share of the Explain answers, the share in order and the share of
Options blocks of that shape, then how many answers and asking replies there
were. It is a measure too. `--check` adds `; N explain` to its count line when
the run has Explain cases. `--router-prompt` refuses a run with an Explain
case before any call: the router text replaces the write prompt. `--judge`
takes one, and sends its Explain answers to the due judge below. The Explain
cases are in two
files, all of them held out: `tui/evals/explain/holdout-blind.txt`, and
`tui/evals/explain-changes/holdout-blind.txt`, where every case gives a
`--- changes` section, so the `grounding` measure has answers to read. The
second sits in a folder of its own to keep the name `holdout-blind.txt`, which
the held-out rule goes by. A run reads one file alone, with
`--cases evals/explain/holdout-blind.txt` or
`--cases evals/explain-changes/holdout-blind.txt`, and the default run loads neither.
Their readers are the owner, the orchestrator, the case writer and a
blindness reviewer. Whoever edits `explain.txt` must not open them, and their
headers say so.

Held-out write cases (the Explain ones have their own two files, above) live in
`tui/evals/panel/holdout-blind.txt`, not in the cases file every tuning session
reads. Its readers are the owner, the orchestrator,
the re-verify and blindness reviewers, and the lane that commits cases to it. A
tuning session must not open it, and its header says so. The held-out cases
written into the cases file, beside its tune cases, moved there, each block byte
for byte, so the cases file holds tune cases only. The cases file,
`explore.txt` and any `--cases` file but the held-out file are the loud files.
A loud file refuses a case whose `holdout:` is anything but `no`, with an
error naming the file, the case's line and `holdout-blind.txt` as where it
belongs, no id and no text, so
a held-out case cannot drift back. The refusal reads every line of the case,
its screen, repo, request and refs included, and not its keys alone. A
line holds its case out when, with the spaces around it dropped, it is
`holdout`, a colon and anything but `no`, with spaces allowed on either side of
the colon. So an indented `holdout: yes`, `holdout:yes`, `holdout:` with no
value and `holdout: NO` are refused, at the case's `===` line and not at the
body line. `holdout: no`, `Holdout: yes`, `- holdout: yes` and `# holdout: yes`
load. One such line is enough, and a `holdout: no` line beside it excuses
nothing. The quiet errors below go by the same rule, so a case the rig keeps
quiet as held is a case a loud file refuses. Two false positives are accepted.
A tune case whose screen shows a config file with such a line is
refused, and the fix is to reword the line. A tune case with a ref to lines of
a file named `holdout`, as `holdout:3`, is refused too, and the fix is to
rename the file or put it in a folder, since `dir/holdout:3` loads. A parse
error anywhere in the file comes before the refusal. `--cases` on the held-out
file reads it as it reads a loud file, but without the refusal, so every case
is allowed. The held-out file is known by the name it is opened by: a
file opened under the name
`holdout-blind.txt` is exempt from the refusal whatever it is on disk, and a
link of another name to the held-out file is not. The rig loads the file beside
the cases file: each of its cases must say `holdout: yes`, an id the cases file
also has is an error, it may hold no case, and a missing file is an error, so a
lost file cannot quietly drop the held-out cases from a run or from the overlap
check. A held-out id that sits inside another id, as `made-up-1` does in
`made-up-10`, or equals any case's kind, its own included, is
an error naming the held-out file and the case's `===` line only, whether that
file is read beside the cases file or alone by `--cases` (in the cases file the
refusal above comes first): `--only` matches by part of an id or by a whole
kind, so `--show-holdout` could never pick that case alone. A run reports its
cases with the other held-out cases, apart from the tune cases, and `--check`
prints each file it read with its case count. `--cases FILE` reads only that
file. A parse error in the held-out file names the file, the case id, the line
number and the rule it broke, never the line's text, so held-out text stays out
of test, build and CI logs. In the held-out file a `=== ` line that does not
open a case by the case format's rule is an error naming the line only. In
the cases file a `=== ` line whose rest is not such an id opens a case too when
the next line that is neither blank nor a `#` comment has a header key
(`kind:`, `expect:` and the rest), so a case line with a mistyped id never
joins the case above. Otherwise it is body text, as Go's `=== RUN` or a pytest
banner followed by test output is. The residual limit: an inner line "=== x"
followed, past blank and comment lines, by a known key line opens a case. An
error in a case of the cases file quotes the line, unless the case says
`holdout:` with any value but `no`: then its id must be a name too, and an
error gives the line and the rule only, as the held-out file does, even when
the bad line comes before its `holdout:` line. A case is held out for
this when any of its lines is a `holdout:` key, so one that joined the case
above still makes it quiet. When only a body line holds a case out, the parser
still reads it as tune, so an id that is not a name is refused with "a body
line holds this case out, and its === line is not a case line", not the
held-out id rule. A case right after a held-out one that has no
`holdout:` key is quiet the same way and gives its errors without its id: a
name-shaped `=== ` line in a held-out request opens such a case, and its id and
lines are held text. Its id that is not a name is refused with "the case above
is held out, and this === line is not a case line". In the held-out file a line that
starts with `=` is also a case's `=== id` line, so a case whose `===` line is
mistyped is an error and is never dropped unseen or merged into the case before
it. In the cases file such a line is body text, as a pytest banner on a screen
is, and a lost tune case shows in the counts.

A run prints none of a held-out case's text, whichever file it came from, pass
or fail. A passing reply holds every must phrase, and an on-target
question an ask_any term, so the rule covers both. The case's line keeps the
mark (`ok`, `FAIL` or `ERR`), the id, `want` and the latency, leaves the kind
column blank, and ends in counts: `held out: has N, missing N` (the must_not
phrases the reply holds, the must phrases it lacks), after `[read N]` for an
exploring write or an Explain. A failed call shows only its class, `held out: took too long`,
`stopped at its budget` or `call failed`, because claude's error can echo the
request it was sent. Its `--out` row keeps `missing_n`, `forbidden_n` and
`files_read_n`, the error as that class, and only the fields listed in
`HELD_FIELDS`. `kind`, `question`, `missing`, `forbidden`, `critique`,
`reply`, `reads`, `files_read` and any field added later are null, and
`--compare` reads `files_read_n` where `files_read` is null. Under
`--router-prompt` every row has `label`, the reply as `ask`, `write` or `other`
(#789): a held-out row keeps it, since three fixed words hold no case text.
With `--judge` its line is `judge ok|FAIL <id>` with no critique, or the line
`judge ERR <id>  held out: call failed`. A tune case prints and writes all of
it, as before. `--compare`, `--overlap` and the summary print ids, `want` and
counts only. When a held-out case's refs fail to stage, the error line before
the run and the panic of a call whose ref is missing give its id and the kind
of failure, never a ref path, and a tune case's name the ref.

`--show-holdout` is for the owner or a listed reader rerunning one held-out
case in one paid call. It needs `--only` with the case's whole id and
`--runs 1`, given. A run whose `--only` picks other than that one case, by a
part of an id, a kind or an id inside another, exits 2 before printing any
case, naming only the count. It refuses any other `--runs`, and `--judge`. The
run prints a warning before the case (none under `--check`), then the case's
failing reply or full error under a warning line of its own. It never writes
them to `--out`.

A prompt change aims at 100% on the tune cases. A significant drop on a
held-out case blocks it, no edit may aim at a particular held-out case, and a
held-out case that fails gets a new blind case written for its class. Stop
after at most 3 fix iterations, or sooner when an iteration gains nothing or a
fix breaks a case that passed before. Then restore the best wording with a
new commit, report its pass rate on old and held-out cases apart, and name
each blocking case with its cause (prompt, label or noise) and its failing
reply, a tune case's from `--out`. A held-out failing reply is not in
`--out`: the owner or a listed reader reruns that single case with
`--show-holdout --only <id>`, which prints a warning first, and that second,
paid run may not fail the same way.

Tuning happens on the tuner's own open branch, before any merge, so going
back to an earlier wording is always a new commit on that branch. A merged
prompt that later tests worse is fixed forward by a new PR, like any merged
change.

The decision rule for each prompt change: before running, the commit message
names the target cases and the direction expected. A move nobody predicted is
noise. A target below 100% gets 30 runs per side, and the change stays only if
a one-sided Fisher test gives p < 0.05 (computed by hand: the rig prints pass
counts, not p-values). Guards get 3 full runs. A case at 1/3 or worse gets 30
fresh runs per side, and a drop that holds at p < 0.05 on those alone sends
the change back: a new commit restores the earlier wording. The flagging
runs never count: they were picked because they failed, so pooling them
biases the test toward a drop. A change gets at most 3 wordings, then the
stop rule applies. Each `--out` row carries `prompt`, the
hash of `write.txt` and its examples, plus `write.explore.txt` for an exploring
write, from the read the job's own call made, or the hash of the
`--router-prompt` file's text in a run given one, whose `system` hashes that
text too and whose summary names that file; `--compare` refuses a case
whose rows on one side carry two hashes, naming its file and the hashes, unless
given `--allow-mixed`. Each run
appends its cost to `--ledger <file>`, else to `cost.tsv` next to `--out`, else to
`$XDG_STATE_HOME/tmux-cockpit/panel-eval-cost.tsv` (`~/.local/state` if not absolute).
With none of the three (`HOME` unset or relative too), the run is refused before
its first call. A `--judge` run adds a second row for the judge's
spend. The ledger's `prompt`
column lists every prompt hash the run saw, so a run mixing plain and exploring
writes shows two with no file edited.

Calls are hermetic by default: `claude --setting-sources ""`, so no
user, project or local settings load, and with them no `CLAUDE.md`, no plugin
hooks and no `effortLevel`. Each call also runs in a fresh empty temp folder, not
the panel's cache folder. Dropping only the `user` source is not enough: under
`$HOME`, the `project` source finds `~/.claude/CLAUDE.md` as `$HOME`'s
`.claude/CLAUDE.md`. The panel's own call loads no setting source
either, so the folder is the one difference left. `--no-hermetic` runs the call
as the panel does. The effort is the panel's: set `COCKPIT_PANEL_EFFORT` to
measure another. It also picks an Explain case's profile and caps. The
summary's `environment` line names the claude version, the cwd, whether user
settings loaded, the effort, and `HOME`, `XDG_CONFIG_HOME`,
`XDG_CACHE_HOME` and `CLAUDE_CONFIG_DIR`. It then names the panel call's three
variables as the calls get them, the rig's own value or else `1`. Each
`--out` row carries the same as `env`. There `env.vars.<NAME>` is a string for
a text value, `null` for one of the first four left unset, and for a value
that is not UTF-8 the object `{"bytes":"<hex>"}`, its bytes two hex digits each:
the call gets such a value too, and the `environment` line prints it
as `(not UTF-8, bytes <hex>)`. `--compare`
prints each side's `env` and warns when they differ, as a run older than the
fingerprint has none. The fingerprint records what the calls got, so rows older than
the three variables warn as different environments in `--compare`.

**The judge.** `--judge` also grades each answered reply with one more
hermetic `claude -p` call, on haiku by default (`--judge-model` picks another;
the writer routes to sonnet, so the judge is a different model). It reads the
rubric in `tui/evals/panel/judge-rubric.txt`, drawn from the owner's labels and
notes, plus the case's window, screen, repo, request and output type, and
answers with its reasoning, a one-line critique and PASS or FAIL. For a case
with earlier rounds it also reads those rounds, after the request, in the
panel's own shape: a `<conversation>` section with one `<turn role="assistant">`
or `<turn role="user">` a turn (#628). A first round has no such section, so its
prompt is the one it was before. For an exploring call it also reads what the
panel read, in a `<panel_reads>` section: `Events::tool_calls` over the call's
stream-json events, one line a call the panel was not refused (`Read /r/a.rs`,
`Grep fn main /r`), each once, at most 40 lines of at most 200 chars and then a
count of the rest. Each line has its control chars made spaces and its `</`
escaped (`envelope::esc`), and so is a closer with blanks before the `/`, such
as `< /panel_reads>`, so a path or pattern cannot close the section. Each
`--out` row keeps the list as `reads`. A text call, a failed call and an owner
label have no reads (`null`), and their judge prompt has no such section.
Neither does a case with refs: the judge does not see the basket, so it could
not tell an option drawn from it from an invented one. A case with earlier
rounds keeps its reads, since the judge sees those rounds. Without the section
rule 7 fails a repo-context option only when the screen or git state contradicts
it, as before. With it, rule 7 fails an option with no basis in the request, the
screen, the git state, the earlier rounds or the reads (#628). In the other
sections (window, output type, screen, repo, request, each turn, reply) only a
closing tag of one of the prompt's sections is escaped, in any case and with
blanks before the `/` or the name, so a field cannot end its section or close
one it planted. A name that goes on with a letter, digit, `_`, `-` or
`.`, as in `</reply-option>`, is another tag. The reply's own tags, such as
`</question>`, stay as the panel wrote them, and so do newlines and control
chars: only a tag ends one of these sections. A zero-width char before the name,
or a full-width name such as `</ＲＥＰＬＹ>`, stays raw: matching them would
take a Unicode confusables table, and the prompt's own closers are plain ASCII.
Each row then prints `judge ok|FAIL <id> <critique>` (no critique for a
held-out case), the summary adds the judge's pass rate and how often it agrees
with the keyword checks, and each
`--out` row gains `judge`, `critique`, `judge_model`, `judge_cost_usd` and
`rubric` (the rubric's hash). The keyword checks still decide `pass`: the judge
sits beside them, never in place of them. A judge call that gives no verdict
leaves `judge` null and is counted as an error, and a run whose every judge call
failed exits with 1. The error names its class alone: the exit as
`claude exit status: N`, `an error result` for a result marked as an error,
`no answer` for an empty one, `not a claude json result`, or a result's
subtype such as `error_max_turns`. It never carries the judge's stderr or an
error result's text, which may quote the case. Each call is
capped with `--max-budget-usd 0.05`. With `--judge` the `--out` rows are
written once the judge is done, so a sweep killed before then writes none.

**The due judge** (#935 W8). With `--judge`, an Explain answer goes to its own
question instead of the rubric: which of the W8 template's sections the
situation calls for. It reads the panel call's user prompt as it was sent and the
answer's lead lines only, so the sections the answer chose cannot steer it. It is
asked about `status`, `flow`, `changes`, `options` and `prompt` on every answer.
With no `--- changes` list, or an empty one, it is still asked about `changes`:
that section's template line asks for the list's items, so its own rule says it
is not due. The lead is due on every answer. Each section's rule is its own
numbered line of the template in `tui/prompts/explain.txt`, found by how the line
starts (its heading in quotes, `The flow` or `The <prompt>`), so the judge keeps
no copy of it. It reads that file as the panel does, so an override in
`$XDG_CONFIG_HOME/tmux-cockpit/prompts/explain.txt` is the template it reads. A
template without one of those lines, or with one twice, is an error. The judge
answers one `name: YES|NO` line per asked section. A missing, repeated or unknown
name, another value or any other line gives no verdict. An asking reply is not
judged. The row gains
`sections_due` (`{name: bool}`, null with no verdict), `sections_due_model`,
`sections_due_cost_usd` and `sections_due_hash` (the hash of the question with
its template lines and of the call's fixed prompt frame, its user prompt with
empty fields, so a reworded line or frame changes it). A held-out row keeps all
four. The run then prints, per section, how many answers it was due on, the
share that held it then and the share that held it when it was not, then
`sections right`, the share of answers whose sections all match what was due, in
the template's order. Calls with no verdict are counted on a `sections errors`
line, and each distinct reason follows once on a `sections error` line with how
many calls it stopped. No reason quotes the answer or the case. When an answer
names a section the call was not asked about, the reason names that section. A
section's own heading written for its name, such as `What changed` for
`changes`, reads as `changes: its heading, not its name`, and any other name as
`a name that is not a section`. Those calls are in no rate. The cost joins the
run's judge ledger row, and a run whose every judge call, rubric, due or
quality, gave no verdict exits with 1. It is a measure: `pass` stays the keyword
checks'.

**The quality judge** (#935 W8). With `--judge`, each Explain answer also goes to
a second question: for each section it holds, whether that section holds what
its template line asks, `ok` or `weak`. It reads the panel call's user prompt
and each section's own text, the `<prompt>` from where the panel shows it, and
is asked about the lead, `status`, `changes`, `options` and `prompt` the answer
holds. The flow is not judged: its rules are shape rules (steps, parties, widths,
status lines) that code checks exactly, so a judge could only restate them. Each
section's rule is its numbered line of the template, read as the due judge reads
it, and the `prompt`'s also takes its form line: the one line of the template's
rules, before `<examples>`, that starts with `<prompt>`. A template without that
line, or with it twice, is an error. The judge answers one `name: OK|WEAK` line
per asked section, read as strictly as the due judge's answer. An asking reply
is not judged. The row gains `sections_quality` (`{name: "ok"|"weak"}`, null
with no verdict), `sections_quality_model`, `sections_quality_cost_usd` and
`sections_quality_hash`, hashed as the due judge's is, over its question and its
frame. A held-out row keeps all four. The run then prints, per
judged section, the share of the answers holding it whose section was ok, then
`quality all ok`, the share of answers whose every judged section was ok, then
`quality errors` and one `quality error` line per distinct reason, and the cost,
which joins the judge ledger row. A run whose due calls gave verdicts exits 0
even when every quality call failed. It is a measure.

`--calibrate FILE.jsonl` runs the judge on owner-labelled replies
(`tui/evals/panel/owner-labels.jsonl`: one row a reply, with `verdict` pass or
fail) and prints TPR (judge pass when the owner passed), TNR (judge fail when
the owner failed), Cohen's kappa with a 95% interval, per round and per split,
then every disagreement with the owner's note and the judge's critique.
`--split tune|holdout|all` picks the rows: the holdout takes whole cases (the
label's `case`), about a third of the rows of the cases with an owner fail and a
third of the rest, by a hash of the case name. Tune the rubric on the tune rows
only. Each label's window, output type, screen, repo, request and `conversation`
(a list of `{"role", "text"}` turns, absent for a first round) are its case's,
as the rig parses them, empty fields included, and a test holds them there
(#628). Five rows had drifted: `review-which-pr`'s two rows had lost
their screen's `#91` and `#88` lines, and three round-1 rows carried the next
case's heading comment at the end of their request, which is what the owner saw
when marking them. On the 118 labels, five of them repaired, haiku with the
shipped rubric and the section escape scored, in two sweeps the same day,
TPR 93/98 twice (95% CI 89%-98%), TNR 15/20 twice (95% CI 53%-89%, 36 points
wide) and kappa 0.70 twice (95% CI 0.52-0.88) against the owner, and graded all
five repaired rows as the owner did in both.
Before the repair the same rubric scored TPR 91/98 and 94/98, TNR 15/20 twice
and kappa 0.65 and 0.72. The escape
changed one label's prompt, a reply ending in a stray `</reply>`. Escaping every
`</`, as the reads do, changed 117 of them and scored kappa 0.55 and 0.53: the
judge failed correct replies for "stray escaped closing tags" such as
`<\/question>`. Before the escape the rubric scored TPR 89/98 and 94/98, TNR
15/20 twice and kappa 0.61 and 0.72. The rubric before rule 7 weighed the panel's
reads (#628) scored, in two sweeps the same day, TPR 93/98 twice, TNR 15/20 and
14/20 and kappa 0.70 and 0.66, and in an earlier pair TPR 92/98 and 94/98, TNR
15/20 and 14/20 and kappa 0.68 and 0.69. No owner label carries reads, so these
numbers show only that the change leaves a reply with no reads graded as
before. No owner label yet fails an invented option, so none measures the new
clause. Four scratch rows, three runs each, did: the judge failed a PR option
found in no read 6 of 6 times and passed the same option with no reads given 3
of 3, but passed it beside a changelog read and a matching search only 2 of 3.
That is the clause's cost: it sees paths, not contents, so it can fail an
option the panel did ground, and a later sweep should count such false fails
once labels with reads exist. The rubric before rule 10 was
narrowed to requests only about a test scored kappa 0.65 in two sweeps the same
day, and failed one `json-flag` row the owner passed in each, and the narrowed one
failed none. Rule 10 now counts a failing test named on the screen, not only in
the request. The judge passed the owner-failed `last-commit-test` row, which has
no break step, in all four sweeps of the earlier wording, and failed it in one
of these two. A sweep at the rule-7 rubric gave TPR 93/98, TNR 15/20 and kappa
0.70. Narrowing rule 7 (fail a repo-context option only when the screen or git
state contradicts it) left these counts unchanged. Older rubrics gave kappa 0.59
to 0.69 from one sweep to the next, so a single sweep moves kappa by about 0.1.
Quote the full set: the first split was by row, every owner note was read before
it, the break-on-purpose rule came from two of its held-out fails, and three of
its seven held-out fails shared a case with tuned rows, so no holdout number
from this file is clean. The kappa interval treats rows as independent, but
several rows answer one case, so it is narrower than a case-clustered interval
would be.
Rule 9 now splits big features. One named as one thing passes a question
or a plan-first prompt. One whose request lists two or more parts, with nothing
saying what the whole is for, needs the purpose question. A prompt passes
there only when an earlier answer of the user's gives the purpose and the
prompt states it as theirs. Until #628 the judge saw no earlier rounds and took
a prompt's word for that answer when the request went on from one. It now reads
the answer in the `<conversation>` section. With haiku, against the case
labels of 40 stored ho2 replies, kappa went from -0.45 to 0.65 in one sweep
each. Rubric wordings 4, 5 and 6 were chosen on 15 stored replies of the
held-out ho3-trail-markers-go-ahead, ho3-tool-lending-parts and
ho3-practice-rooms-stated cases. Over 4 sweeps the shipped wording 5 passed the
trail-markers prompts 19/20, failed the tool-lending prompts 20/20 and passed
the practice-rooms prompts 18/20. Both sets are in-sample for the judge. Those
three ho3 cases are used for judge tuning: no later judge or rubric result
counts them as held out, and no further judge tuning uses them. They stay held
out for the panel prompt. On the owner labels the rubric scored kappa 0.72 and
0.60, against master's 0.75 and 0.70. Its known cost, at 30 fresh runs per side,
is a fail for a missing purpose on single-thing plan-first prompts the owner
passed: h-feature-done.rh.v2 failed 4/30 against master's 0/30 (one-sided Fisher
p 0.056) and named-skill.r0.v3 4/30 against 1/30 (p 0.18), 8/60 against 1/60
pooled (p 0.016). No single row drops at p < 0.05.
With the conversation section and rule 9 pointing at it (#628), one batch of
haiku sweeps the same day, master's rubric against the new one on the same label
files: on the 118 owner labels, whose user prompts did not change (the judge's
rubric did), kappa 0.62 and 0.64 before, 0.64 and 0.69 after, TPR 91/98 and
92/98 before, 92/98 and 94/98 after, TNR 14/20 in all four. On the 40 ho2 labels
kappa 0.70 and 0.55 before, 0.60 and 0.50 after, TPR 14/20 and 12/20 before,
12/20 and 11/20 after, TNR 20/20 and 19/20 on both sides. That ho2 dip, TPR
26/40 before and 23/40 after over the two sweeps, is a watch item: at p 0.32
(one-sided Fisher) it cannot be told from noise, but kappa fell in both sweeps
and 5 of the 6 rows that moved are ho2-tests-only. On the 15 ho3 labels over 4
sweeps, with the trail-markers rows given their case's conversation (master's
judge ignores the field), trail-markers passed 19/20 before and 20/20 after,
practice-rooms 16/20 and 20/20, and the tool-lending prompts failed 20/20 and
19/20. The ho3 cases were measured, not tuned on, and stay in-sample for the
judge.

**The overlap check.** A prompt line that paraphrases a held-out case
leaks it: an example line "use the test database, not the live one" did, and
its case was demoted. N-gram checks miss a paraphrase, so `--overlap` asks a
judge model instead, sonnet unless `--judge-model` names another (the reply
judges keep haiku). It is opt-in and never part of the default run. The
changed lines are the ones `git diff BASE -- tui/prompts` adds, the working
tree against `--base` (`HEAD` by default), or with `--from OLD --to NEW` the
lines of `NEW` that `OLD` lacks, which covers the override file; `--base`
beside `--from` is refused. A prompt file git does not track yet is in no
such diff, so a `--base` run refuses it with exit 2 and names it:
`git add` it first. Each changed line goes to the judge with each
`holdout: yes` case, from `tui/evals/panel/holdout-blind.txt` (`--only`
narrows the cases). The cases file gives none, since a loud file refuses a
held-out case. An `explain.txt` edit is checked against the held-out
Explain cases with `--overlap --cases evals/explain/holdout-blind.txt` and
again with `--overlap --cases evals/explain-changes/holdout-blind.txt`,
since the check takes its cases as a run does, one file at a time. The
judge reads every text section the case gives the panel, each in its own
tag: `screen`, `repo`, `conversation`, `refs`, `agent` (its doing and asked
lines), `changes` and `request`. The window key, the grading keys and the
agent's state and model describe no scenario and stay out. The case is the
judge's system prompt, after the question, and the line goes on stdin. The
system prompt goes in a memfd of the case's own, which only that call's claude
inherits and reads as `/dev/fd/N`, so a case's text never touches disk, not even
when the run is killed. A case's calls run one after another, `--jobs` cases at
a time: a prompt cache entry serves only once the answer that wrote it has
begun, so each call after a case's first reads the case from the cache. It
answers yes when the line restates the case's concrete situation (the same
error, command, file, value or choice, in other names or words too), and no when
the line describes another situation of the same kind, shares only the topic, or
shares only the form of the question. It answers through `--json-schema`, whose
one field takes `yes` or `no`, and the verdict is read from the result's
`structured_output` alone, never from the reply's text. A call that gives no
such answer leaves its pair unchecked. The `@purpose` judge answers through the
same schema. A flagged pair prints `FLAG<TAB>case id<TAB>line`. The
case's text is never printed or logged, so whoever edits the prompt stays blind.
Then an `overlap` record gives `copied` (the copied-span check's count, below),
`flagged`, `pairs`, `lines`, `cases`, `cached`, `failed`, `usd`, `model` and
`question` (the hash of the question, the frames around the case in the system
prompt and around the line on stdin, and the schema) as tab-separated
`key=value` fields. The run exits 1 when a pair is copied or flagged, or
unchecked because its call failed (a `claude` that cannot start included), so a
pre-commit step can gate on it; 2 when it cannot read its inputs (the cases, the
files, the diff, the prompt files), and when there are changed lines but no
held-out case to check them against, as after a typo in `--only`. A failed
call's reason never carries the judge's answer, which may quote the case.
Verdicts are cached in `overlap-cache.tsv` next to the ledger, keyed by the
hashes of the line, the case's text and the question with its two frames and
schema and by the model, so a rerun calls only for new pairs, and a reworded
question, a new frame around the case or the line, a new schema or a change to
any section asks again. The cache holds no text. A run that made calls appends
an `overlap` row to the ledger.
Each call is hermetic and capped like the judge's. The first question saw the
request alone and was tuned on the test-database leak, the only known positive. On
Explain cases, whose request is a bare question, it flagged 32 of 738 pairs for
18 control lines whose made-up scenarios match no held-out case, against 16 of
the 29 Explain cases and 4 of the 12 explain-changes cases, and it could not
judge a line that copies a case's screen (#935). The judge that reads the whole
case was measured on haiku against it, on the same pairs. The 18 control
lines drew 0 flags in 738 pairs in each of two runs, with no verdict changing
between them, and 0 in 810 pairs against the panel's held-out cases, as the
first judge also had there. Six made-up held-out cases each got one line that
mirrors it and one about another situation of the same kind: the judge flagged 2
and then 3 of the 6 mirrors and none of the 66 other pairs, where the first
judge flagged 2 mirrors and 6 other pairs. The test-database leak line, judged against a
held-out copy of its case, was flagged in 1 of 2 runs (the first judge: 1 of 1),
and a line on the same topic in neither. Mirrors written as the prompt's example
lines, screen text inside the example's tags, were flagged in 1 of 6 calls, and
mirrors written as plain sentences in 4 of 6. Each of the 4 control runs against
the Explain files left 1 pair unchecked, a reply whose first word was neither
yes nor no, which the schema answer replaced. On the same synthetic and leak
pairs, sonnet flagged all 6 mirrors, the 3 written as example lines included,
and none of the 66 other pairs in each of two runs, the leak line in both runs
and the same-topic line in neither, with no pair unchecked. With the case still
on stdin, it cost $0.0017 to $0.0057 a pair, against haiku's $0.0001 to $0.0003,
so the overlap judge runs on sonnet (#935).

With the schema answer and the case in a memfd system prompt, the
sonnet judge was measured again. The 18 control lines drew 0 flags in 522 pairs
against the Explain cases, 0 in 216 against the explain-changes cases and 2 in
810 against the panel's held-out cases (exact 95% interval 0.03% to 0.89%), both
on control line 15. That is 2 of 1548 pairs in all (0.02% to 0.47%), with no
pair unchecked. The bar set before the run, at most 1 flag in the panel's 810
pairs, is missed. An independent reader graded both flagged pairs as topic-only,
sharing no specific with the case, so both are false positives. The calls cost
$0.0043 to $0.0045 a pair on the held-out cases, $0.0044 on average, so a
re-judge of 2050 pairs costs about $9. The 6 made-up mirrors were flagged 6 of 6
in each of three more runs, with none of the 66 other pairs flagged. A blind
set, written by a lane that never saw the judge's question, drew 24 of
24 flags on lines written to prime a model for their own case (85.8% to 100%), 0
of 24 on hard negatives against their own case (0% to 14.2%) and 0 of 528
against the other cases (0% to 0.7%)
(https://github.com/TzachiSh/tmux-cockpit/issues/1799#issuecomment-7293871948).
The test-database leak line, one short generic rule, is the exception: across three
judging paths it was flagged in 1 of 5, 0 of 5 and 0 of 5 runs, against 2 of 2
in the first sonnet probe. The judge catches that paraphrase about 1 time in 5
or less, so a run with no flag does not prove that no line leaks.

**The copied-span check.** Beside the judge, and with no model call,
`--overlap` checks each changed line against each held-out case for a copied
span of the case's text, in the same sections the judge reads. A copy prints
`COPY<TAB>case id<TAB>line`, never the case's text, and fails the run. The check
filters nothing: every pair still goes to the judge. A token is a run of letters
and digits, lowercased, and each line is read on its own, so a run never crosses
a line break. A line copies a case when the two share a run of 8 tokens in the
same order, or 3 tokens in any order, that the known text lacks. The known text
is what whoever edits the prompt may see: the files git tracks in `tui/prompts`,
the ones the diff reads, but the changed lines, which the working tree holds on
a `--base` run, and the sections of the tune cases the run loads, before
`--only` narrows the cases. An untracked or ignored file there, an editor's swap
file say, is none of it. So it catches a copied error message, command, screen
line or path of 8 tokens or more, and 3 words that only the held-out cases hold.
It misses a paraphrase, and a short path or value on its own:
`zoo/penguins.toml` is 3 tokens, 2 of them in no prompt file. The two numbers
come from the calibration's 18 control lines and the prompt files, before any
held-out run. Two control lines hold a run of 6 generic tokens that no prompt
file holds and a case may hold word for word ("user why won't it work", "with 1
addition and 1 removal"), so the run is at least 7 tokens, and 8 keeps a token
of margin. The control lines' words that no prompt file holds include generic
pairs ({complaining, string}, {saved, blue}), so 2 tokens could flag by chance.
An Explain run takes its cases with `--cases` and loads no tune case, so there
the prompt files alone are the known text, and that is where such pairs count.

**The panel's cache.** `claude -p` reads its system prompt from a file, so each
distinct prompt is written once to
`${XDG_CACHE_HOME:-$HOME/.cache}/tmux-cockpit/panel/prompts/<hash>.txt`, mode
0600 in a 0700 directory. A `prompts` folder found that is a link, another
user's or open to others refuses the call with that reason, and nothing is
written there (`store::own_leaf`). `tmux-cockpit/panel` is also the call's working
directory. Nothing prunes it. A new file appears only when a prompt's text
changes. With no cache folder (`HOME` and `XDG_CACHE_HOME` both unset or
relative) the panel still opens, and each call is refused with that reason and
writes nothing.

**The panel call's environment.** Each `claude -p` call the panel
starts gets three variables. In the words of
https://code.claude.com/docs/en/env-vars, `DISABLE_TELEMETRY=1` opts out of
telemetry and "also disables feature-flag fetching", `DISABLE_AUTOUPDATER=1`
disables "automatic background updates", and `DISABLE_ERROR_REPORTING=1` opts
out of "error reporting". Nothing else the panel starts gets them. A variable
already in the panel's environment reaches the call unchanged, even an empty
one: claude reads an empty value as unset, which is how a user turns telemetry
or error reporting back on. `panel_eval`'s panel calls run through the same
code and inherit the three. Its judge, purpose and overlap calls start claude
themselves and do not get them.
