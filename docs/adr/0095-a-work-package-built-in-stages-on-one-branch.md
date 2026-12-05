# 0095. A work package built in stages on one branch

- Status: Accepted. Amends [0040](0040-delivery-workflow.md)
- Date: 2026-12-05

## Context

[ADR 0040](0040-delivery-workflow.md) sizes a work package for one agent with a fresh context window, and gives it one branch and one pull request. M1 followed it with 44 work packages, and paid for a brief, a branch and a review 44 times.

M2 adds behaviour behind seams M1 built. Its layers (Backend, core, the wire and the SDK, acceptance) have to merge in that order, and a layer is one coherent review: the Backend's reliability transitions are judged against one conformance run, and the protocol should change once. A layer is still far too large for one agent's context. M1's own review-fix change was built that way, by several agents in turn on one branch, and reviewed as one pull request.

## Decision

- A work package is what the maintainer reviews: one branch, one pull request, one row in the milestone plan. It no longer has to fit one agent's context.
- A work package that does not fit lists its **stages** in the plan. A stage is sized for one agent with a fresh context window and gets a self-contained brief, as a work package did under ADR 0040.
- Stages of one work package run one after another on the work package's branch, each starting from the tip the previous one left. Stages never run concurrently on one branch.
- Each stage is test-first on its own: its first commit is its failing tests, with the red output in the body.
- The last stage is the assembly. It runs the whole definition of done on the tip, and the orchestrating agent verifies that tip once before it opens the pull request.
- A stage that proves too large is split in the plan, as a work package was.

## Consequences

- The maintainer reviews a layer at a time: fewer and larger pull requests, each of which leaves `master` coherent.
- A work package's history has several red-then-green runs, one per stage, and the pull request summarises each stage's red.
- A defect of an early stage found by a late one is fixed on the same branch, by a `fix` commit with its red test first; it is not folded into the earlier commits once those are pushed.
- A large pull request is harder to review line by line. The stages in the plan are the reading order, and the pull request description follows them.

## Alternatives considered

- **Small work packages, as in M1.** Rejected for M2: the layers cannot merge out of order, so the parallelism that paid for M1's overhead does not exist, and the protocol and the handler trait would each break more than once.
- **One agent per layer.** Rejected: its context overflows, which is what ADR 0040 exists to prevent.
