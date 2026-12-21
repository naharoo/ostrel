# 1102. `docs/milestones/` is kept as a static archive of the delivered roadmap and is not deleted

- Status: Accepted. Amends [0020](0020-documentation-layout.md), [0040](0040-delivery-workflow.md) and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md): `docs/milestones/` is not deleted when the roadmap is delivered
- Date: 2026-12-22

## Context

[0020](0020-documentation-layout.md) made `docs/milestones/` transient, to be deleted together with the pointer line in `AGENTS.md` once the roadmap is delivered; [0040](0040-delivery-workflow.md) repeated it and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) moved the date it falls due to the delivery of M10. M10 is delivered, and the clause cannot be carried out as written.

A markdown link into `docs/milestones/` is carried by 33 files outside the directory, 28 of them accepted ADRs. The citations are substantive, not decorative: [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md) says the row of M2's plan is closed, [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) cites M1's scope for what it leaves out, and [0909](0909-each-sdk-language-has-its-own-quality-gate-and-just-ready-stays-the-rust-gate.md) defines the definition of done by the README of the directory. The other five files are the root `README.md`, the spec's [§31](../spec/31-milestones.md) and [how to read it](../spec/00-how-to-read.md), the guide's index and the UI design README. `cargo xtask links`, which is part of `just ready`, fails on every link whose target does not exist, so deleting the directory fails the gate until all 33 files are changed. `AGENTS.md` and `DEFERRED.md` name the directory in prose without a link.

## Decision

- **`docs/milestones/` stays, as a static archive of the delivered roadmap.** It holds the plan of each milestone, the record of what was decided while it was built and the status each ended in. Its two uses are the citations of the accepted ADRs, which stay true because their targets stay, and the record of what was planned and what was delivered differently.
- **The archive stops changing.** No work package, milestone or plan is added to it, and nothing in it is edited except to correct a statement that is false of the repository. What remains to be done is in [`DEFERRED.md`](../DEFERRED.md), which is not part of the archive and which every later change keeps true, as before.
- **`AGENTS.md` drops its pointer line** (`Roadmap work in progress: read docs/milestones/README.md before implementing a work package`): there are no work packages left, so the instruction would be false although the files remain. The README of the directory says it is an archive, and the root `README.md` links it as one.
- The clauses of [0020](0020-documentation-layout.md), [0040](0040-delivery-workflow.md) and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) that delete the directory are replaced by this decision; every other clause of the three stands.

## Consequences

- The 28 ADRs keep their evidence and stay immutable; `cargo xtask links` keeps checking every link into the archive.
- A reader meets a directory of plans for work that is finished. Its README, the root `README.md` and the spec say so at the first line they mention it.
- A new roadmap, if there is one, needs its own decision on where it lives; this ADR does not make the archive the home of future plans.

## Alternatives considered

- **Delete the directory and rewrite the 28 ADRs to drop their citations.** Rejected: an accepted ADR is immutable except its Status line, and a citation that is removed takes with it the evidence the ADR gives for what it says.
- **Delete the directory and exempt its links from the link check.** Rejected: it makes the check that M10 built (a broken intra-repository link fails the gate) say a broken link is acceptable where it is inconvenient, and 28 ADRs would then point at nothing.
