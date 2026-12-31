# 0040. Delivery workflow

- Status: Accepted. Implements the milestone plan L137 in [0019](0019-milestones.md). Amended by [0095](0095-a-work-package-built-in-stages-on-one-branch.md), [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) and [1200](1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md): `docs/milestones/` lives until M11 is delivered
- Date: 2026-12-03

## Context

Milestones M1–M5 (L137) are large. Coding agents work within limited context windows and lose quality when one context carries a whole milestone. Work must be cut into pieces that a fresh agent can finish, review must stay human, and milestone boundaries must be real.

## Decision

- Milestones M1–M5 are delivered as work packages sized for a fresh agent context window. An implementing agent orchestrates subagents per package to keep its own context small.
- Each work package has a self-contained brief: spec section links, glossary terms, crates touched, test obligations and acceptance criteria. Independent packages run in parallel.
- M1 is decomposed up front in [`docs/milestones/M1.md`](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M1.md); later milestones are decomposed when they start.
- A milestone starts only after the previous milestone's acceptance criteria pass.
- One branch per work package, a PR to `master`, human review and merge, Conventional Commits.
- `docs/milestones/` is transient and is deleted once the roadmap is delivered.

## Consequences

- Each package can be implemented and reviewed in isolation, which keeps PRs small.
- Briefs must be written carefully; a missing link or acceptance criterion surfaces as a wrong implementation.
- Parallel packages can conflict on shared crates; decomposition must minimise overlap.
- Strict milestone gating may idle work that is ready for the next milestone.
