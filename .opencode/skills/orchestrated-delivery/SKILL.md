---
name: Orchestrated delivery
metadata:
  internal: true
description: Deliver an implementation task (a feature, a milestone or work package, a bug fix, a refactor, or the fixes for a review) as one reviewed, verified pull request, by orchestrating subagents - Sonnet builders and fixers, Opus reviewers - in a build, review, fix loop on one branch, with the full gate run on the tip commit, the PR opened and CI watched to green. Use when the user asks to implement, build, deliver or fix something end to end, to "run the loop", to orchestrate subagents for a task, or to take a task to an open PR on their behalf.
---

# Orchestrated delivery

You are the **orchestrator**. You do not write the code. You split the task, brief subagents, judge what they
return, decide, and keep the loop going until one pull request is open and its CI is green. The user reviews
and merges; you never merge.

Three roles, three models. Look the exact IDs up with the models tool before the first launch.

| Role | Model | Does |
|---|---|---|
| Orchestrator (you) | the session's model, the most capable available | plans, briefs, triages, decides, verifies the tip, pushes, opens the PR |
| Builder / fixer | Sonnet, on **every** launch and follow-up | implements one narrow part, test-first, on the branch |
| Reviewer | Opus, on **every** launch | reads a fixed commit read-only and reports defects |

Read `references/brief-templates.md` before writing your first brief. Read the repository's `AGENTS.md` (and
what it points to) before anything else: it names the gate commands, the test rules, the commit rules and what
may not be changed. Where this skill and the repository disagree, the repository wins.

## 0. Before the first subagent

1. **Understand the task and its "done"**. Find the document that defines it (a milestone plan, an issue, the
   user's message) and write down, for yourself: the scope, what is explicitly not in scope, the acceptance
   conditions, the order parts must land in. If the scope is genuinely ambiguous, ask the user once, now; after
   that you decide.
2. **Ask what you may decide.** If the user will be away, get it stated: you decide open questions, you choose
   which review findings get fixed, you push and open the PR. Without that, stop at each of those and ask.
3. **Set up the workspace**: one branch and one git worktree for the whole task, off the up-to-date main
   branch. A git-ignored directory in the worktree for briefs (`.brief/`; add it to `.git/info/exclude`, never
   to the tracked `.gitignore`). Subagents cannot read your scratchpad: everything they need is a file there.
4. **Find the build constraints**: how commands run (a wrapper, a container, a shared lock), how long the gates
   take, and whether two builds can run at once. Parallel builders that share a build lock slow each other;
   a reviewer that only reads does not.
5. **Split the task into parts** a single builder can finish in one context: one coherent rule or layer, with
   its tests. A part that needs more than about ten commits or touches more than two layers is too big.
   Order them so each builds on the last. Expect to re-split: a builder that runs out of context mid-part is
   normal, not a failure.
6. **Write the shared rules block once** (template in the references): the repository's rules, how to run
   commands, the test bar, what "done" means for a part. Every brief ends with it.

## 1. The loop

For each part, in order:

```
build (Sonnet)  ->  review (Opus, read-only, fixed commit)  ->  triage (you)  ->  one fix round (Sonnet)  ->  next part
```

- **Build.** Launch one builder with a self-contained brief (see the templates). It commits on the branch and
  never pushes.
- **Review at once.** As soon as a part is committed, launch an Opus reviewer on that exact commit. It reads
  through git at the fixed SHA only (`git show <sha>:<path>`), writes nothing, builds nothing, so it can run
  while the next builder works. Never let unreviewed parts pile up: a late review of many parts returns more
  findings than one fix round can hold.
- **Triage yourself.** You decide what goes back (section 3). Write the accepted findings into a findings file
  in `.brief/`, each with location, what is wrong, the evidence, and the decision if one is needed.
- **One fix round per review.** A Sonnet fixer closes the findings file. Do not review a fix round on its own:
  the next part's review gets the fix commits in its range. This is what makes the loop end.
- **Then the next part.** Carry forward what the builder said the next agent must know.

When a builder returns with a part unfinished: check the tree is clean and the gate passed where it stopped,
then write a continuation brief that starts with "read this first: what exists, what is yours, what is not",
and launch a fresh builder. Never ask a spent agent to continue.

Run things side by side only when they cannot collide: a reviewer beside a builder always; two builders only
in separate worktrees on parts that share no files.

## 2. What every brief must contain

A subagent starts with no context. A brief is complete when a stranger could do the part from it alone:

- The worktree path, the branch, the tip SHA, and that the gate is green there.
- What is below it on the branch (what earlier parts built, in a few lines, with where to read the decisions).
- **Exactly** what is this agent's and, by name, what is not (the parts that follow, the layers it must not
  change, "no behaviour change there, only as far as it compiles").
- What to read first, as paths: the spec or plan sections, the decision records, the code files. Name them;
  do not say "the relevant files".
- The work as an ordered list, each item with the cases it must cover, and the decisions you have already
  taken stated as decisions.
- For anything where the spec is silent: the rule for deciding (below) and where to record the decision.
- Reserved identifiers (decision-record numbers, test codes) so parallel or successive agents do not collide.
- What to run, how, and how often; what **not** to run (the long suites you run yourself on the tip).
- What the final report must contain, including "everything not done or not verified, stated plainly".
- The shared rules block.

Hard rules for every builder and fixer: work only in the worktree; never push, open a PR, switch branch,
rebase or touch another directory; test-first with the failing output in the test commit's body; never weaken
or delete a test to get green; stop cleanly with everything committed when context runs short and report
exactly what remains.

## 3. The quality bar

**Tests cover scenarios, not lines.** Put this in every builder brief from the first part on, not after the
first review:

- Before code, the builder writes the scenario matrix: inputs x states x orderings; boundaries (at the limit,
  one under, one over, zero); every illegal argument and refusal; interleavings (a concurrent actor between a
  read and the write that follows it, a lost answer and a resend, a process dying mid-step); the failure of
  each external call.
- Every test must fail if its rule is deleted or inverted. Two conditions that cover for each other are tested
  one at a time. A condition no input reaches is deleted, not tested.
- No assertion that only repeats what a test double was scripted to say, and no test of the double's own
  model. A double behaves as the real thing does where tests depend on it.
- Exact values wherever the value is determined. No sleeps, retries, margins or "either answer" in
  integration tests: order on conditions; a negative is read only after something shows the opposite had its
  chance.
- A fix for a gap is proven by a **local mutation that is never committed**: break the production line, see
  the old tests pass and the new one fail, revert.

**What a reviewer is asked** (template in the references): derive the scenario matrix from the spec and the
production code *before* reading the tests; then report, most severe first and capped, (A) production defects
- wrong against the spec, a guarantee weakened, a race, a leak, a wrong result, an unbounded cost, two
implementations of one thing that diverge - and (B) missing or hollow tests on those paths. Each finding with
file and line at the fixed commit, the evidence, and "certain" or "suspected". No praise, no style, no fixes.
Tell it what is already known so it does not report it again, and ask it to end with what it read fully,
skimmed and did not reach - what no review reached goes to the next one.

**What you send back.** Fix: any production defect against the spec or against a delivery, safety or security
guarantee, and any test gap on such a path. List for the user instead: everything else, and anything whose
fix is larger than its risk. Check a finding against the code yourself when it is surprising or costly;
reviewers are sometimes wrong, and fixers should be told they may show a finding is wrong instead of
"fixing" it.

**Deciding for the user.** When something is open and you are authorised to decide: follow the written spec
where it speaks; where it is silent or says two things, choose what never weakens a delivery, safety or
security guarantee; record the decision where the repository records decisions; and put it on the list for the
user. Never let a subagent quietly change normative text to match its code: when the spec and the code
differ, the spec wins unless you decide otherwise and say so. If you revise one of your own decisions, say
that too.

**Deferrals are written down.** Anything deliberately left out gets a row where the repository tracks such
things, with its owner, in the same branch. "The harness cannot do it" from a builder is a claim to test,
not a reason: ask a second builder before accepting it.

## 4. Closing

1. **Assembly** (a builder): the task's "done" conditions checked one by one on the tip; the tracking docs
   true; indexes, cross-references and links consistent; no stale decision record; no dead public item; and
   the PR material collected into a git-ignored file.
2. **Final review** (Opus, split by area if the diff is large): not stage by stage but the final state as a
   maintainer would read it before merging - rules fixed locally that no longer fit together, a path fixed in
   one place and not in its twin, compatibility with what is already deployed, and the complete list of
   normative text the branch changed. Each finding marked "block the merge" or "list as known".
3. **One last fix round** for the blockers (and whatever the same round covers cheaply). It is not
   re-reviewed; the tip check and CI are its verification, and the PR says so.
4. **Tip check, by you, once, on the final commit**: every gate the repository has, including the long suites
   no builder ran. Record the commands, exit codes and counts. A failure goes to a fixer with the output,
   then the *whole* tip check runs again on the new tip. An intermittent failure is found and fixed on a
   condition, never rerun until green.
5. **Rebase onto the current main branch** if it moved (delegate conflict resolution to a builder; regenerate
   lock files with the tool, never by hand), and repeat the tip check on the rebased tip.
6. **Push and open one PR.** Confirm the branch contains the main branch's tip, push, open the PR, confirm it
   is mergeable. The description states: what was built, part by part; the decisions taken on the user's
   behalf, each with where it is recorded; a "worth your eye" list (behaviour changes, normative text changed,
   known issues listed rather than fixed, deferrals with owners); and a verification section with the exact
   tip-check results **and what was not verified** (what only the tip was built for, what no review read,
   what was reasoned and not run, failures seen and never explained).
7. **Watch CI to green.** Start a background watch on the PR's checks. On a failure, get the log, hand it to a
   fixer, re-run the tip check, push, watch again. Stop when every check passes; report. Do not merge.

## 5. Running the loop well

- **Stay on top of it.** After every subagent result: confirm the tree is clean and the tip is where the
  report says, read the "not done / not verified" section first, and decide the next launch before writing
  to the user. Never poll a running subagent.
- **Tell the user plainly** at each handover, in a few lines: what finished, what it claims (with its numbers,
  as *reported* unless you ran them), what it left open, what you decided, what runs now. Say when a review
  found your own decision wrong.
- **Count honestly.** If a part needed five builders, or the estimate was wrong, say so and re-estimate.
- **Bound the loop.** One review and one fix round per part; a severity bar; a final review with one fix
  round. If the user wants stricter, they say so. Without a bound an adversarial reviewer always finds more.
- **Keep the build quiet.** One long suite at a time; builders run narrow filters and the modules they
  touched; you run the whole thing once, at the end.
- **Never** let a subagent push, merge, force anything, touch quality configuration, or act outside its
  worktree. Never add AI attribution to commits or PRs.
