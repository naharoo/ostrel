# Brief templates

Write each brief to `<worktree>/.brief/BRIEF.md` (git-ignored) and launch the subagent with a short prompt that
points at it. Keep earlier briefs (`mv BRIEF.md part-3-BRIEF.md`) so a later agent, or you, can read what was
asked. Replace everything in `<angle brackets>`; delete what does not apply; never leave a placeholder.

## The launch prompt (all roles)

```
You are <implementing one part of / fixing review findings on / closing> a task in the <repository name>
repository (<one line: what the project is>). Your complete, self-contained brief is the file
`<worktree>/.brief/BRIEF.md`<, which points to `.brief/<findings file>`>. Read it in full first, then follow
it exactly.

Work only inside the worktree `<worktree>` (branch `<branch>`, already checked out, clean, tip `<sha>`).
Never push, never open a PR, never switch branch, never rebase, never touch any other directory.
<How commands are run here, in one sentence, if it is unusual.>

Load the `deterministic-tests` skill before writing or changing any test; it binds every test you touch.
Test-first: tests are committed failing, with the failing output in the commit body, before the code that
makes them pass, in separate commits. A reviewer will read your tests asking whether each fails when its rule
is deleted and whether every scenario (normal, edge, bug path) is covered. Keep your context for the work:
read only what the brief names, run narrow test filters, do not paste long outputs. Commit each item green;
if your context runs short, stop cleanly and report exactly what is done and what remains. Finish with
everything committed, the worktree clean, <the gate> run once on your last commit, and the short final report
the brief describes, with everything not done or not verified stated plainly.

You cannot ask the user anything. A question the brief's deciding rule settles, you decide, record and flag
in your report. A question that changes what the rest of your part does: commit what is green, stop cleanly,
and end your report with a `QUESTION:` block - the decision needed, the options, your recommendation. The
orchestrator answers into this same session; continue from its answer.
```

Builders and fixers: the `builder` agent (`builder-yolo` in a yolo run), which pins the Sonnet model.
Reviewers: the `reviewer` agent (Opus), and the reviewer prompt below instead.

## Builder brief

```
# Brief: <task>, part <n> - <what this part is>

You build **<this part>** of <task>. Worktree: `<path>`, branch `<branch>` (already checked out, tip `<sha>`,
<gate> green with <count> tests). Below you on the branch: <earlier parts, one line each, with the decision
record of each>. <k> parts follow you and are **not yours**: <name them>. <What stays refused / untouched.>

Read first: <plan or spec sections, as paths>; <decision records>; then the code: <files>.

Write your scenario matrix first (see "What your tests are for"), then tests before code, in this order,
each committed green:

1. **<Item>**: <the rule, the cases, the boundaries, the refusals; what already exists to build on; the
   decision already taken, if any>.
2. ...
n. **End to end**: <named scenarios, each of which must fail without its behaviour>.
n+1. **Tracking docs**: <rows / notes to delete or rewrite to what is truthfully left, and for whom>.

Decisions: <the rule for deciding where the spec is silent>; record them in <where; reserved id>.
Reserved for you: <identifiers>.
Run <narrow commands> as you go and <gate> once at the end; do not run <the long suite>.
If your context runs short, stop cleanly with everything committed and report exactly what is done and what
remains.

<the shared rules block>
```

## Continuation brief (a part that came back unfinished)

Prepend to the original brief:

```
# READ THIS FIRST: you continue <part>, from item <k>

The full brief of the part follows below this section. A previous agent built items <1..k-1> (commits
<shas>; tip `<sha>`, <gate> green). **You build items <k..n>.** What exists: <modules and entry points to use,
not rebuild>. What the previous agent found and settled: <decisions, to check against the spec and record>.
What it could not do and why: <...>. Not verified by it, for you to check: <...>. Suggested order: <...>.

---
```

## Reviewer prompt (Opus, read-only, no brief file needed)

```
You are a read-only adversarial reviewer of the CODE and TESTS of <task> in the <repository> repository,
git repository at `<worktree>`. Another agent is editing that worktree right now, so:

- Write nothing. Run no build, no tests, no containers. Create, edit or delete no file. No commit, checkout,
  stash or branch switch.
- Read ONLY through git at the fixed commit `<sha>`: `git -C <worktree> show <sha>:<path>`,
  `git -C <worktree> diff <base>..<sha> -- <path>`, `git -C <worktree> grep -n <pattern> <sha> -- <path>`.
  Never read the working files and nothing outside that repository.

## The question

Is the production code right against the spec, and do the tests cover every scenario the behaviour has -
the normal path, every edge case, every path a bug could take - rather than lines?

## Scope: `<base>..<sha>`

<Per area: what was built, the decision record, the spec sections, the production files, the tests.>
<The questions to press on: the risky interleavings, the twin paths, the guarantees, the decisions that
changed normative text, what the builder said it did not verify.>
<Fix rounds in the range: "review as new work; a fix can be wrong or introduce a defect".>

## Method

Load the `deterministic-tests` skill first and apply its "For reviewers" section: derive the interleavings
before reading each test, list every `Duration` the changed tests carry and say what each bounds, and run its
pre-commit grep mentally over the diff - a schedule that fails a correct build or passes a broken one is a
finding, never "unlikely". Derive the scenario matrix yourself from the spec and the production code BEFORE
reading the tests: inputs x states x orderings, boundaries, illegal arguments and refusals, interleavings,
lost answers and resends, a process dying mid-step, the failure of each external call. Map each scenario to
the test that pins it. Prove each finding from both sides.

## Severity bar

Report only:
- A. Production defects: wrong against the spec; a delivery, safety or security guarantee weakened; a race,
  a leak, something nothing ever ends, a wrong result; two implementations diverging; normative text changed
  to fit the code.
- B. Missing or hollow tests on those paths: a scenario with no test at any level; a test that passes with
  its rule deleted or inverted (name the production line) or only repeats a scripted answer; an integration
  scenario that passes without its behaviour.
Known already, do not report: <list>.
No style, no naming, no praise, no fixes.

## Report

At most <20> findings, most severe first, in groups A and B. Each: `path:line` at commit <sha>, the function
or test, what is wrong in one or two sentences, concrete evidence, **certain** or **suspected**. End with what
you read fully, skimmed, and did not reach.
```

For the **final** review add: "read the final state as a maintainer would before merging, for what
part-by-part reviews miss"; ask for each finding to be marked **block** or **list**; ask for the list of every
place the code reads, decides and then writes, with the test that guards the gap; and ask for the complete
list of normative text the branch changed, with whether each change weakens a guarantee.

## Findings file (what you write after triage)

```
# Review findings <n> (read at commit `<sha>`; line numbers are of that commit)

How to close a finding:
- A production defect: a test that shows it, committed failing (output in the body); then the fix in its own
  commit.
- A branch no test would miss, a hollow test, a weak assertion: prove the gap by mutating the production line
  locally and seeing every test pass; write the test that fails against the mutation and passes against the
  real code; revert the mutation; name the mutation in the commit body. Never commit a mutation.
- A finding you can show is wrong: say which test already catches it; change nothing.
- A condition no input can reach is dead code: delete it; do not write a test that fakes reachability.

## A. Production defects
**A1. <title>.** `<path:line>` <function>: <what is wrong, the interleaving or input>. <The decision, if one
is needed: "Fix: ...". Where to record it.> Tests: <the cases>.

## B. Scenarios with no test / tests that do not prove what they claim
- **B1.** `<path:line>` <test or condition>: <the mutation that survives>.

## Not to fix: deferrals and the PR list
- <finding>: <why listed; the `.brief/DEFERRALS.md` entry to add and its owner>.
```

## Fix-round brief

```
# Brief: <task> - fix round <n>: <what the findings are about>

Worktree `<path>`, branch `<branch>` (tip `<sha>`, <gate> green). Read in full: `.brief/<findings file>` (line
numbers of commit `<review sha>`; <m> commits landed since: re-locate each finding and skip, saying so, any a
later commit already closed) and its "How to close a finding" rules, which bind you. **Your round: <which
findings>.** <What is the next agent's and not yours.>

Order: <the order, defects before tests, the riskiest first>. Read for it: <paths>.
Run <what> at the end. If your context runs short, stop cleanly with everything committed and report exactly
which findings are closed (with commits) and which remain.

<the shared rules block>
```

Final report asked of a fixer: per finding - closed with which commits and the mutation its test catches,
already closed, shown wrong, or not closed and why; every test that failed against the real code and what the
defect was; decisions and where recorded; anything not verified.

## The shared rules block (write once per task, append to every builder and fixer brief)

```
## Rules that bind you

- Read `AGENTS.md` first, then <the docs it names for testing, style, vocabulary>. Read only the spec
  sections named here.
- Test-first, visibly: a part's first commit holds only the failing tests, `test(<area>): ...`, with the
  failing output (trimmed) in the body. Code follows in separate commits. A test written after its code says
  "passes on arrival" in its commit. A `refactor` commit changes no assertion.
- Assert exact errors and exact results. Test every illegal argument and refused case.
- <Vocabulary, architecture and abstraction rules of the repository.>
- Comments only for what code cannot say. <What code and test names must never cite.>
- Do not touch <quality configuration: lint tables, formatter, toolchain, dependency policy, hooks>. If you
  believe one must change, stop and report it.
- A new dependency only if needed; list each with its reason in your report.
- Never edit, ignore or delete a test or assertion to get green, except a test that asserts behaviour your
  part deliberately changes: change it in the same commit as the behaviour and say so in the commit body.
- Decisions: <where they are recorded; the status they are written with; that merged records are immutable
  and are amended by a new one>.
- Anything you deliberately leave out or find and do not close gets an entry in `.brief/DEFERRALS.md` with
  the four columns (what is missing, why it waits, who takes it, what waiting costs) and one `area:*`
  suggestion; the orchestrator turns the entries that stay open into GitHub issues. If you finish what an
  entry names, delete the entry. You never run `gh` and never open or edit an issue yourself.
- Keep docs true: a change to what the docs describe updates them in the same branch.
- <Commit message convention.> No AI attribution, no session links, anywhere.
- Never push, never open a PR or issue, never switch branch, never touch another worktree or the main
  checkout. Work only inside your worktree.
- If a decision is open and the spec is silent, choose what never weakens a delivery, safety or security
  guarantee, record it and carry on. For a gap that would weaken a guarantee, or a defect too large for a
  small in-branch fix: commit what is green, stop cleanly, and end your report with a `QUESTION:` block for
  the orchestrator (never the user), who answers into this same session.

## Running commands

<Exactly how: the wrapper or the plain commands, with two examples; timeouts; "never run two builds at
once"; "prefer narrow runs while iterating and confirm more than zero tests ran"; what a hung test means.>

## What your tests are for

How a test is made deterministic - waits, clocks, negatives, orderings, ports, doubles - is the
`deterministic-tests` skill, which you loaded and which binds every test you touch. On top of it:

Tests exist to cover every scenario of the behaviour - the normal path, every edge case, every path a bug
could take - never to execute lines. Before writing code, write down the scenario matrix of your part: inputs
x states x orderings; boundaries (exactly at a limit, one under, one over; zero); every illegal argument and
refusal; interleavings (a concurrent actor landing between a read and the write after it; a lost answer and a
resend; a process dying mid-step); and the failure of each external call your code makes. Each cell gets a
test at the level that can show it, and:

- A test must fail if its rule is deleted or inverted. For each condition you write, know which test fails
  without it; if two conditions cover for each other, test each alone; a condition no input reaches is not
  written.
- Never assert only what the test scripted a double to answer, and never assert the double's own model:
  drive the real entry point and assert what it sent and returned.
- Exact values: no pattern-only matches, `is_ok()`, ranges or lower bounds where the value is determined.
- An integration scenario must fail without the behaviour in its name: where another mechanism would reach
  the same end inside the bound, configure it out of reach.
- Code decides on a fresh fact inside the atomic step, never on a read that can go stale: if your code reads,
  decides, then writes, say what re-checks it and name the test that pins that, or write it.

## Done for this part

- Your part's tests are green, with <format, lint and the tests of every area you touched> green on your last
  commit. Run <the gate> once at the end, and the integration scenarios you wrote or changed <how>. Do not
  run <the long suite>: the orchestrator runs it once on the tip.
- Everything committed, worktree clean.
- Final report, short: commits (sha + subject) in order; the failing output of each `test` commit in one
  line; what you ran last and its result (numbers); decisions you made and where they are recorded; deferral
  entries added or deleted; new dependencies; anything not done or not verified, plainly; any `QUESTION:`
  block last; what the next agent should know.
```
