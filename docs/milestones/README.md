# Milestones and work packages

This directory is **transient**: it drives the implementation of the roadmap in [spec §31](../spec/31-milestones.md) and is deleted, together with its pointer line in `AGENTS.md`, once the roadmap is delivered — which is now the delivery of M14 and M15 (or of M14 alone, if the maintainer does not approve M15's prototype: ADR 1600's "stop at M14" branch ends the roadmap there), M10 being delivered ([ADR 0040](../adr/0040-delivery-workflow.md), [ADR 1052](../adr/1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md), [ADR 1200](../adr/1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md), [ADR 1400](../adr/1400-the-roadmap-continues-past-m12-with-m13-backend-efficiency.md), [ADR 1500](../adr/1500-the-roadmap-continues-past-m13-with-m14-sharding-the-backend.md), [ADR 1600](../adr/1600-the-roadmap-continues-past-m14-with-m15-the-native-backend.md)).

| Milestone | Plan | Status |
|---|---|---|
| M1 — Core loop (Rust only) | [M1.md](M1.md) | Delivered: every work package merged, acceptance criteria pass |
| M2 — Reliability semantics | [M2.md](M2.md) | Delivered: every work package merged, acceptance criteria pass |
| M2-5 — What M1 and M2 left, closed before streaming | [M2-5.md](M2-5.md) | Delivered |
| M3 — Streaming (Rust only) | [M3.md](M3.md) | Delivered |
| M4 — Users, tenancy and a hardened gRPC edge | [M4.md](M4.md) | Delivered |
| M5 — The HTTP edge | [M5.md](M5.md) | Delivered |
| M6 — Operations | [M6.md](M6.md) | Delivered |
| M7 — Security and the UI | [M7.md](M7.md) | Delivered |
| M8 — Same-node locality | [M8.md](M8.md) | Delivered |
| M9 — Polyglot SDKs | [M9.md](M9.md) | Delivered: four SDKs, the conformance suite played 125 scenarios against all four ports with no failure, in one pull request; the TypeScript port's 6 failures on CI were fixed and re-measured on the runtime CI pins, and the confirming CI run (`50750068203` on `294b8a5a1`) is green on all four `sdk-conformance` legs |
| M10 — What the roadmap deferred | [M10.md](M10.md) | Delivered, on the maintainer's ruling of 2026-12-22: ten of eleven packages delivered and M10f struck with no work; acceptance clause 12 (`DEFERRED.md` holds no row M10 inherited) and the Maven Central clause of M10e were **waived by the maintainer**, not met, and the rows of [`DEFERRED.md`](../DEFERRED.md) stay |
| M11 — Measured on AWS | [M11.md](M11.md) | M11a delivered: the harness's remote rig, an OpenTofu bench environment of three ECS nodes on ElastiCache for Valkey, and its runbook; M11b, the matrix measured on it, waits for the maintainer's apply |
| M12 — The Postgres Backend | [M12.md](M12.md) | In progress: planned and approved 2026-12-23, [ADR 1300](../adr/1300-the-roadmap-continues-past-m11-with-m12-the-postgres-backend.md) |
| M13 — Backend efficiency | [M13.md](M13.md) | Planned and approved 2026-12-24, [ADR 1400](../adr/1400-the-roadmap-continues-past-m12-with-m13-backend-efficiency.md); amended 2026-12-26 by the maintainer (the thin Backend rejected, M13-6 Postgres efficiency added, sharding to M14); built beside M12, the Postgres Backend, which is planned on its own branch; M13-5, the AWS run, postponed by the maintainer 2026-12-27 into M14's closing package |
| M14 — Sharding the Backend | [M14.md](M14.md) | Planned and approved 2026-12-27, [ADR 1500](../adr/1500-the-roadmap-continues-past-m13-with-m14-sharding-the-backend.md); in progress on the branch `wp/m14`; its closing AWS run is maintainer-run and outstanding |
| M15 — The native Backend | [M15.md](M15.md) | Planned, prototype-gated, [ADR 1600](../adr/1600-the-roadmap-continues-past-m14-with-m15-the-native-backend.md); build packages start only after the maintainer approves WP0's record |

A milestone starts only after the previous milestone's acceptance criteria pass. M2-5 is not a milestone of §31: it is the step that closes what M1 and M2 deferred, and M3 waits for it. A milestone's plan is approved by the maintainer before its first work package starts.

## Work packages

A milestone is split into **work packages** (WPs). A WP is what the maintainer reviews: one branch and one pull request. It is either small enough to be done by one agent with a fresh context window, with room to spare, or it lists **stages** that each are ([ADR 0095](../adr/0095-a-work-package-built-in-stages-on-one-branch.md)). A WP has:

- **ID and title**, e.g. `M1-07 Backend types and Clock`.
- **Spec**: the sections it implements (read those, not the whole spec).
- **Crates** it may change. Touching another crate means the WP was cut wrong: stop and report.
- **Depends on**: WPs that must be merged first.
- **Stages**, where it has them: the parts one agent builds each, in order, on the WP's branch.
- **Tests first**: the behaviours, including the illegal and unsupported cases, that must be specified as failing tests before code is written.
- **Done when**: concrete acceptance checks on top of the general definition of done below.

### Definition of done (every WP)

- Built test-first ([`TESTING.md`](../TESTING.md)): the branch's first commit, and the first commit of each stage, is the failing tests (`test(<crate>): …`, red output in the body), the code follows in separate commits, and the PR description summarises the red.
- Every module with logic has a sibling `_test.rs`; the PR lists per-file line coverage of the changed crates, and every uncovered line is either tested or removed as dead code.
- `just ready` passes. A change under `sdks/<lang>` also passes `just ready-<lang>` (`ready-java`, `ready-ts`, `ready-python`), and a change to the version of any SDK manifest or workspace dependency passes `just sdk-versions`; `just ready-all` runs every gate.
- Glossary terms used throughout; new terms added to [`GLOSSARY.md`](../GLOSSARY.md) in the same change.
- Every spec default the WP had to interpret, and every choice where the spec is silent, is recorded as an ADR.
- Spec, glossary and architecture docs updated if the WP changed what they describe (they must never contradict the code).
- One branch per WP (`wp/m1-07-backend-types`), one PR to `master`, Conventional Commits (`feat(backend): …`, `test(core): …`, `docs: …`). The maintainer reviews and merges.
- Anything the WP deliberately leaves out, and every gap it finds that it does not close, has a row in the same PR: in the milestone plan's own table if a later WP of the same milestone takes it, otherwise in [`DEFERRED.md`](../DEFERRED.md). A PR that does that work deletes its row.
- Its checkbox in the milestone plan is ticked in the same PR.

## How an orchestrating agent runs a milestone

An agent implementing a milestone acts as an orchestrator and keeps its own context small: it does not implement WPs itself, it delegates each to a subagent and reviews the result.

1. Pick the next WPs whose dependencies are merged. WPs in the same **parallel group** with disjoint crate sets may run concurrently, each in its own git worktree and branch. The stages of one WP run one after another in its worktree, one subagent per stage.
2. Give each subagent a **self-contained brief**: the WP section from the plan, and the stage it is to build, (copied, not referenced), the paths of the spec files to read, the relevant glossary terms, the crates it may touch, and the instruction to follow `AGENTS.md`. A subagent starts with no memory of the orchestrator's conversation; anything not in the brief does not exist for it.
3. Require the subagent to report: what it built, the red it observed, the `just ready` result, the ADRs it wrote, and any spec gap or contradiction it found (it must not silently resolve a gap that weakens a guarantee; it stops and reports).
4. Review the result against the WP's "done when" and the definition of done. Send it back to the same subagent with specific findings if anything is missing.
5. Open the PR for the maintainer. Do not start dependent WPs on unmerged work.

If a WP or a stage turns out too large for one context window, split it in the plan (in a PR) rather than letting a subagent work with an overloaded context.
