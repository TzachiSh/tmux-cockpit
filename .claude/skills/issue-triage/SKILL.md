---
name: issue-triage
description: Grades one tmux-cockpit issue or finding as Critical, Major or Not relevant (bugs), or Enabling, Low priority or Duplicate (cleanup, refactor, speed, memory), and records the grade on the issue. Use the first time you pick up an issue, before you file a new issue, and when a reviewer grades a finding.
---

# Triage one issue

AGENTS.md, "Triage an issue before you work on it", says when to run this:
through the `issue-triager` agent, which loads this skill in a context of
its own. This page holds the rules and how to record the result.

## Grade it

A finding names its scenario, its harm and its grade. The scenario is the
steps a user takes in normal use: keys, clicks, a crash, two devices, a slow
or busy machine or drive, a documented setting of git, tmux, Claude Code or
cockpit, or a release the project will run on. The harm is what that user
loses: data, money or the right account, a true agent state, time, trust, a
UI that draws as the UI docs say, speed or memory. Grade it:

- Critical: an unasked write to the repo or account (keeping what the user
  typed is not one), a pane billed on another account than the signed-in one
  it shows, an agent state stuck until the user acts, a tmux server that
  freezes until killed, a leak that grows until a resource runs out, or a
  screen that leads the user to a wrong action (it moves another device's
  screen).
- Major: any other harm a user feels in normal use.
- Not relevant: no step a user takes reaches it (a script or internal option
  set by hand, an invalid value, two mistakes at once, an odd name, a trigger
  only a stub or a fault walk makes), or nothing is lost (a step the user
  cancels and simply does again, or input kept as the user typed it). A cut
  or time-out a slow or busy machine can cause is reached, even when only a
  stub shows it.

A test issue is graded by what the test would be. If it would be the check
of a claim in AGENTS.md "What must always hold", or of a main user flow
that has no check, it is Major, though no end user meets it. Otherwise it
is Not relevant, and a test it names is deleted rather than fixed. A
defect in CI or the merge gate that can make it pass when it should fail
is graded the same way, by the claim or flow it hides. A test or harness
fault that can reach the live tmux server, the real claude or a real
account stays Critical. A flaky test needs no issue. It is fixed if it
guards the list (the table in docs/contributing/checks.md), and
otherwise deleted.

Read the whole issue with its comments, since a later measurement outranks the
first guess. Try to refute each step, and judge the code at the head, not as
an older issue described it: a harm that merged code already prevents no
longer counts. A state that heals on the next automatic pass is Major, not
stuck. Grade a cause by the worst harm it still leads to at the head. Critical
and Major are filed and fixed where the bad value starts. Not relevant is one
line in the PR body, never an issue.

Cleanup, refactor, speed and memory work that fixes no felt bug is never
dropped. It is Enabling, and goes first, when it unblocks or lowers the risk
of named open work, removes a copy of a rule that work will change, or
speeds a path users run all the time. Otherwise it is Low priority and stays
open, or a Duplicate folded into the issue that covers it. A change whose only
effect is on a path no user reaches, such as a fallback only a hand run
takes, is that Not relevant bug, not cleanup. A speed or memory
claim says what was measured.

## Record it

Read the issue, every comment, and the code it names at the head of
`origin/master`. Look for the same cause in other issues, as AGENTS.md, "Fix
the cause, not the place", defines it. Then post one comment on the issue
whose first line is `Triage: <grade>`. If another issue has the same cause,
the second line is `Same cause: #<n>`. The scenario and the harm follow in a
sentence each, or the open work it serves. A Critical or Major bug keeps its
own grade and stays open until the cause is fixed. The lead opens the cause's
issue when there is none. A Not relevant issue is then closed as not
planned, and a Duplicate is closed with a link to the issue that covers it.
Change nothing else, and do not triage again while that comment is still
true at the head.

Read `.claude/rules/gh-posting.md` before you post, close or file,
and do each as it says. It also says how to read the issue's text, and why
a search for duplicates uses words of your own.
