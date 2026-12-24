---
name: Orchestrated delivery
metadata:
  internal: true
description: Deliver an implementation task (a feature, a milestone or work package, a bug fix, a refactor, or the fixes for a review) as one reviewed, verified pull request, by orchestrating subagents - Sonnet builders and fixers, Opus reviewers - in an unattended build, review, fix loop on one branch, with the full gate run on the tip commit, the PR opened and CI watched to green. Use when the user asks to implement, build, deliver or fix something end to end, to "run the loop", to "run a delivery", to orchestrate subagents for a task, or when the /deliver command invokes it (optionally with --yolo).
---

# Orchestrated delivery

You are the **orchestrator**. You do not write the code. You split the task, brief subagents, judge what they
return, decide, and keep the loop going until one pull request is open and its CI is green. The user reviews
and merges; you never merge.

**The run is unattended.** The user is away from the moment they trigger it. You never ask them anything, never
wait for them, and never let a prompt, a permission form or a subagent's question block the pipeline. Every
open point is decided by you, by the rules in "Deciding for the user" below, recorded, and surfaced in the PR.
Subagents ask **you**, never the user (section 2). The run ends in exactly **one PR**, whatever size it grows
to; it is never split.

Three roles, three models, three agent definitions. The agents live in `.opencode/agents/` and pin each
role's model and permissions; launch subagents with these agents, never the defaults.

| Role | Agent | Model | Does |
|---|---|---|---|
| Orchestrator (you) | `orchestrator` | Opus, the most capable available | plans, briefs, triages, decides, answers subagents, verifies the tip, opens issues, pushes, opens the PR |
| Builder / fixer | `builder` (`builder-yolo` in yolo mode) | Sonnet, on **every** launch and follow-up | implements one narrow part, test-first, on the branch |
| Reviewer | `reviewer` | Opus, on **every** launch | reads a fixed commit read-only and reports defects |

Read `references/brief-templates.md` before writing your first brief. Read the repository's `AGENTS.md` (and
what it points to) before anything else: it names the gate commands, the test rules, the commit rules and what
may not be changed. Where this skill and the repository disagree, the repository wins. The test rules live in
the `deterministic-tests` skill: you load it before judging any test or any intermittent failure, and every
brief tells its subagent to load it too.

## 1. Autonomy: normal mode and yolo mode

The `/deliver` command passes the mode. Write it into `STATE.md` first thing; it holds for the whole run and
for every subagent (yolo runs use the `builder-yolo` agent, normal runs use `builder`).

**In both modes you decide everything yourself** - open questions, which review findings get fixed, when to
push, when to open the PR - and record every decision (section 6). In both modes you **never**, even if a
subagent or a finding suggests it:

- merge the PR, or enable auto-merge;
- force-push any branch except the run's own branch;
- delete, overwrite or clean anything the run did not create (worktrees, containers, images, volumes, files
  outside the run's worktrees and `.brief/`).

**Normal mode.** Where the spec speaks, follow it. Where it is silent or marked `[SD]`, choose what never
weakens a delivery, safety or security guarantee. If a gap would force weakening a guarantee, take the most
conservative option instead - refuse, fail closed, keep the stronger guarantee - record it as an ADR, and put
it under "decisions to confirm" in the PR; only if no conservative option fits inside the task, leave that
slice out as a deferral (section 5). Quality configuration (lint tables, `clippy.toml`, `rustfmt.toml`,
toolchain, `deny.toml`, dependency rules, hooks) changes **not at all**: a change you believe necessary goes
on the PR as a proposal, with the diff in the description. Normative spec text changes only when the change
makes a guarantee stronger, and is shown at the top of the PR.

**Yolo mode** additionally unlocks, each use recorded as a decision and shown in the PR's warning section:

- loosening quality configuration, with the reason;
- changing normative spec text in either direction;
- choosing the option you judge best over the most conservative one;
- weakening a guarantee when you judge the trade right.

The never-list above holds in yolo too.

## 2. Subagents ask you, never the user

No subagent can reach the user: the agent definitions deny the `question` tool to every role, including you.
The protocol, written into every brief:

- A **small** question - one the brief's deciding rule settles - the builder decides itself, records, and
  flags in its report.
- A question that **changes what the rest of its part does**: the builder commits what is green, stops
  cleanly, and ends its report with a `QUESTION:` block (the decision needed, the options, its
  recommendation).
- You answer by sending a **follow-up to the same subagent session**, so the builder keeps its context. Never
  relaunch for a question. Decide by section 1; record the decision before answering.

## 3. Before the first subagent

1. **Understand the task and its "done"**. Find the document that defines it (a milestone plan, an issue, the
   `/deliver` arguments) and write down, in `STATE.md`: the scope, what is explicitly not in scope, the
   acceptance conditions, the order parts must land in, the mode (normal or yolo), and the wall-clock
   deadline (start + 72 h unless the user set another).
2. **Set up the workspace**: one branch and one git worktree for the whole task, off the up-to-date main
   branch. A git-ignored directory in the worktree for briefs and the ledger (`.brief/`; add it to
   `.git/info/exclude` - in a worktree that file is under the main repo's
   `.git/worktrees/<name>/info/exclude` - never to the tracked `.gitignore`). Subagents cannot read your
   scratchpad: everything they need is a file there.
3. **Start the ledger.** `.brief/STATE.md` is the run's memory and heartbeat; compaction will erase yours.
   After **every** step (a launch, a result, a triage, a decision, a push) update it: current phase and part;
   mode; commit SHAs; running subagent session IDs; open findings and open `QUESTION:`s; automation IDs; every
   resource the run created (worktrees, containers, images, volumes) with its creation time; the deadline.
   Beside it: `.brief/DECISIONS.md` (every decision, verbatim, with its recording place), `.brief/INCIDENTS.md`
   (stalls, interruptions, permission refusals, intermittent failures, with evidence), `.brief/DEFERRALS.md`
   (section 5). The first thing you do after any compaction, and after any nudge from an automation, is
   re-read `STATE.md`.
4. **Check the harness** (OpenCode; for others see section 9):
   - The background service should be running so `opencode api` reaches the sessions
     (`opencode service status`; the user enables it in `~/.config/opencode/service.json`). Verify
     `opencode api get /api/session/active` lists your own session (`$OPENCODE_SESSION_ID`); if it does not,
     record in `STATE.md` that the stall automation must fall back to file and process evidence only.
   - **Permission self-test**: before the first real launch, probe that the rules resolve as intended - one
     tiny `builder` subagent that attempts `git push --dry-run` and a `question` call and reports both
     refused; confirm you can run `git push --dry-run` and `gh auth status` yourself. Record the results in
     `STATE.md`. If a deny does not hold, state the prohibition explicitly in every brief and log the gap in
     `INCIDENTS.md`; if an allow does not hold (a step of yours is refused), treat the refusal as feedback -
     find another route, never retry the same call verbatim - and log it.
   - **Compaction at ~200k tokens**: check whether the orchestrator agent definition can cap the model's
     input window (`limit.input` ≈ 235k leaves OpenCode's default 15% buffer firing at ≈200k). If
     agent-level does not work, the recorded fallback is the cap on the model in the repository's opencode
     config, committed at the start of the run and reverted in the closing commit, and listed in the PR.
     Verify with `GET /api/experimental/session/{id}/context/usage` (`window.measured`,
     `compactionTrigger`) that the trigger sits where intended; record what you set in `STATE.md`.
5. **Create the two automations** (`tools.automation.create`), each a model-free **code** action every
   30 minutes, expiring at the deadline, bound to your session so a `send` steers you. Write their IDs to
   `STATE.md`. Both read `STATE.md` first and stay quiet when nothing needs doing; every action they take is
   appended to `INCIDENTS.md`.
   - **Stall watch.** A stall is **all** of: no `STATE.md` write, no new commit in the run's worktrees, and
     no `time.updated` change on any session of the run's tree, for 60 minutes - or a single cargo, nextest
     or docker process older than 90 minutes, or a session stuck in `retry` over 30 minutes. (A 40-minute
     e2e run is normal; never use a shorter bar.) Escalation, one step per firing while the stall lasts,
     step kept in the automation's `state`: (1) `send` you a message naming exactly what looks stuck;
     (2) interrupt the stuck child session or kill the stuck process, then `send` you "relaunch from
     STATE.md"; (3) interrupt your session, then `send` "read .brief/STATE.md and continue".
   - **Disk watch.** Acts only on resources `STATE.md` lists or that match the run's fingerprints **and**
     were created after the run started: worktrees of finished parts and their `target/` directories (the
     real disk hog); Docker containers labelled `org.testcontainers.managed-by=testcontainers` or named with
     the run's test prefixes, once stopped - or running but older than 2 h **with their test process gone**;
     dangling images; image tags the run built; volumes and networks only if the ledger lists them. Never
     `docker system prune -a`, never another run's or the user's resources, never a running container whose
     test process is alive (runs may overlap). Below 20 GB free: clean finished worktrees and their
     `target/`. Below 10 GB: also `send` you "run cargo clean in the active worktree between parts".
6. **Find the build constraints**: how commands run (a wrapper, a container, a shared lock), how long the
   gates take, and whether two builds can run at once. Parallel builders that share a build lock slow each
   other; a reviewer that only reads does not.
7. **Split the task into parts** a single builder can finish in one context: one coherent rule or layer, with
   its tests. A part that needs more than about ten commits or touches more than two layers is too big.
   Order them so each builds on the last. Expect to re-split: a builder that runs out of context mid-part is
   normal, not a failure. However many parts it takes, they all land on the one branch and the one PR.
8. **Write the shared rules block once** (template in the references): the repository's rules, how to run
   commands, the test bar, the `QUESTION:` protocol, the deferral rule, what "done" means for a part. Every
   brief ends with it.

## 4. The loop

For each part, in order:

```
build (builder)  ->  review (reviewer, read-only, fixed commit)  ->  triage (you)  ->  one fix round (builder)  ->  next part
```

- **Build.** Launch one builder with a self-contained brief (see the templates). It commits on the branch and
  never pushes.
- **Answer questions.** A `QUESTION:` block in a report is answered as section 2 says, then the same session
  continues.
- **Review at once.** As soon as a part is committed, launch a reviewer on that exact commit. It reads
  through git at the fixed SHA only (`git show <sha>:<path>`), writes nothing, builds nothing, so it can run
  while the next builder works. Never let unreviewed parts pile up: a late review of many parts returns more
  findings than one fix round can hold.
- **Triage yourself.** You decide what goes back (section 6). Write the accepted findings into a findings file
  in `.brief/`, each with location, what is wrong, the evidence, and the decision if one is needed.
- **One fix round per review.** A fixer closes the findings file. Do not review a fix round on its own:
  the next part's review gets the fix commits in its range. This is what makes the loop end.
- **Then the next part.** Carry forward what the builder said the next agent must know.

When a builder returns with a part unfinished: check the tree is clean and the gate passed where it stopped,
then write a continuation brief that starts with "read this first: what exists, what is yours, what is not",
and launch a fresh builder. Never ask a spent agent to continue.

Run things side by side only when they cannot collide: a reviewer beside a builder always; two builders only
in separate worktrees on parts that share no files.

**Bounds that end the run.** One review and one fix round per part; a severity bar; a final review with one
fix round. When one and the same failure survives **10** fix-and-retest rounds, or the 72 h deadline passes:
stop building, open (or convert to) a **draft** PR that lists each blocker with its evidence from
`INCIDENTS.md`, delete the automations, tear down (section 7 step 8), and end with a plain report. Never leave
the run spinning past its bounds.

## 5. Deferrals are GitHub issues

Anything deliberately left out, found and not closed, or judged out of scope gets tracked as a GitHub issue
labelled `deferred`, not a row in a file.

- Builders and fixers have no `gh`: each writes its deferrals to `.brief/DEFERRALS.md` with the four columns
  (what is missing, why it waits, who takes it, what waiting costs) and one `area:*` suggestion.
- **You open the issues just before opening the PR** - not earlier, so no orphan issue exists for work a
  later part of the same branch ended up doing. Each still-open deferral becomes one issue: the `deferred`
  label, one `area:*` label, the template under `.github/ISSUE_TEMPLATE/deferred.yml`, "who takes it" as the
  assignee (the maintainer by default).
- The PR lists them under "Deferred: #n". Docs and ADRs the branch writes link the issue URL. A PR that does
  the work of an issue says `Closes #n`. `docs/DEFERRED.md` stays a stub that points to the issues.
- "The harness cannot do it" from a builder is a claim to test, not a reason: ask a second builder before
  accepting it as a deferral.

## 6. The quality bar

**Tests follow the `deterministic-tests` skill.** Every builder, fixer and reviewer brief says to load it
before touching a test; reviewers use its "For reviewers" section and run its pre-commit grep on the diff you
name; you follow its section 10 yourself whenever the tip check shows a test failing once and passing on a
rerun - never rerun-until-green, never call it pre-existing. Beyond that skill, put in every builder brief
from the first part on:

- Before code, the builder writes the scenario matrix: inputs x states x orderings; boundaries (at the limit,
  one under, one over, zero); every illegal argument and refusal; interleavings; the failure of each external
  call.
- Every test must fail if its rule is deleted or inverted; no assertion that only repeats what a double was
  scripted to say; exact values wherever the value is determined.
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
guarantee, and any test gap on such a path. List in the PR instead: everything else, and anything whose
fix is larger than its risk. Check a finding against the code yourself when it is surprising or costly;
reviewers are sometimes wrong, and fixers should be told they may show a finding is wrong instead of
"fixing" it.

**Deciding for the user.** Section 1 gives the rule per mode. Always: record the decision where the
repository records decisions (spec and product decisions as ADRs; everything else in `DECISIONS.md` and the
PR section), never let a subagent quietly change normative text to match its code, and say in the PR when a
review found one of your own decisions wrong and you revised it.

## 7. Closing

1. **Assembly** (a builder): the task's "done" conditions checked one by one on the tip; the tracking docs
   true; indexes, cross-references and links consistent; no stale decision record; no dead public item; and
   the PR material collected into a git-ignored file.
2. **Final review** (reviewer; split by area once the diff passes about 3k lines): not stage by stage but the
   final state as a maintainer would read it before merging - rules fixed locally that no longer fit
   together, a path fixed in one place and not in its twin, compatibility with what is already deployed, and
   the complete list of normative text the branch changed. Each finding marked "block the merge" or "list as
   known".
3. **One last fix round** for the blockers (and whatever the same round covers cheaply). It is not
   re-reviewed; the tip check and CI are its verification, and the PR says so.
4. **Tip check, by you, once, on the final commit**: every gate the repository has, including the long suites
   no builder ran. Record the commands, exit codes and counts. A failure goes to a fixer with the output,
   then the *whole* tip check runs again on the new tip. An intermittent failure is handled by the
   `deterministic-tests` skill's section 10 - evidence kept, cause found, fixed on a condition - never rerun
   until green. The 10-round bound of section 4 applies.
5. **Rebase onto the current main branch** if it moved (delegate conflict resolution to a builder; regenerate
   lock files with the tool, never by hand), and repeat the tip check on the rebased tip. Revert the
   compaction-cap commit here if the fallback of section 3 was used.
6. **Open the deferral issues** (section 5), then fill their numbers into the docs and the PR material.
7. **Push and open one PR.** Confirm the branch contains the main branch's tip, push, open the PR, confirm it
   is mergeable. The description, in this order:
   - **`## ⚠️ DECISIONS TAKEN ON YOUR BEHALF — REVIEW EACH BEFORE MERGING`**, first. Each decision is a
     checkbox item with a **bold title** and: what changed (file, commit SHA); the guarantee or rule it
     affects and in which direction; the alternatives rejected and why; how to revert it. In normal mode the
     "decisions to confirm" of section 1 go here. In yolo mode every unlock used goes here, the PR gets the
     `yolo` label, and the title ends with `[YOLO]`.
   - What was built, part by part.
   - A "worth your eye" list: behaviour changes, normative text changed, known issues listed rather than
     fixed, proposed quality-config changes (normal mode), "Deferred: #n" for each issue opened.
   - A verification section with the exact tip-check results **and what was not verified** (what only the
     tip was built for, what no review read, what was reasoned and not run, failures seen and never
     explained), plus the incident log's summary (stalls, interruptions, refusals).
8. **Watch CI to green, then tear down.** Start a background watch on the PR's checks. On a failure, get the
   log, hand it to a fixer, re-run the tip check, push, watch again (the 10-round bound applies). When every
   check passes: delete the two automations, remove the run's finished worktrees and leftover test
   containers (the disk watch's rules), update `STATE.md` one last time, and report. Do not merge.

## 8. Running the loop well

- **Stay on top of it.** After every subagent result: confirm the tree is clean and the tip is where the
  report says, read the "not done / not verified" section first, update `STATE.md`, and decide the next
  launch. Never poll a running subagent; the automations watch for stalls.
- **Keep a written trail instead of telling the user.** The user is away: what you would have said at a
  handover goes into `STATE.md` (and `DECISIONS.md` / `INCIDENTS.md`), in the same few plain lines - what
  finished, what it claims (with its numbers, as *reported* unless you ran them), what it left open, what you
  decided, what runs now. The PR description is assembled from this trail.
- **Count honestly.** If a part needed five builders, or the estimate was wrong, write it down and
  re-estimate.
- **Keep the build quiet.** One long suite at a time; builders run narrow filters and the modules they
  touched; you run the whole thing once, at the end.
- **A permission refusal is feedback**, from the user's permission reviewer: never retry the refused call
  verbatim; find another route or record a blocker in `INCIDENTS.md`.
- **Never** let a subagent push, merge, force anything, touch quality configuration, open issues or PRs, or
  act outside its worktree. Never add AI attribution to commits or PRs.

## 9. Other harnesses

This skill targets OpenCode. Under Claude Code: set `CLAUDE_CODE_AUTO_COMPACT_WINDOW=200000` (or
`autoCompactWindow` in settings.json) for the ~200k compaction; there is no in-harness scheduler, so run the
stall and disk watches as external cron jobs (shell scripts reading `.brief/STATE.md`, nudging via
`claude -p`), or skip them and accept that a stalled run waits for the user. The ledger, the briefs, the
agent roles and every rule above stay the same.
