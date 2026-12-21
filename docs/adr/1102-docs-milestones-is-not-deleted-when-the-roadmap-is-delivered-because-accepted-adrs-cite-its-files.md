# 1102. `docs/milestones/` is not deleted when the roadmap is delivered, because accepted ADRs cite its files

- Status: Accepted. Amends [0020](0020-documentation-layout.md), [0040](0040-delivery-workflow.md) and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md): the clause that deletes `docs/milestones/` once the roadmap is delivered is set aside
- Date: 2026-12-22

## Context

[0020](0020-documentation-layout.md) made `docs/milestones/` transient, to be deleted together with the pointer line in `AGENTS.md` once the roadmap is delivered; [0040](0040-delivery-workflow.md) repeated it and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) moved the date it falls due to the delivery of M10. M10 is delivered, and the clause cannot be carried out as written, now or at the end of any later milestone.

A markdown link into `docs/milestones/` is carried by 33 files outside the directory, 28 of them accepted ADRs. The citations are substantive, not decorative: [0110](0110-an-advance-of-the-manual-clock-reaches-every-node-before-the-harness-returns.md) says the row of M2's plan is closed, [0085](0085-observability-in-m1-what-is-measured-what-is-logged-and-what-waits.md) cites M1's scope for what it leaves out, and [0909](0909-each-sdk-language-has-its-own-quality-gate-and-just-ready-stays-the-rust-gate.md) defines the definition of done by the README of the directory. The other five files are the root `README.md`, the spec's [§31](../spec/31-milestones.md) and [how to read it](../spec/00-how-to-read.md), the guide's index and the UI design README. `cargo xtask links`, which is part of `just ready`, fails on every link whose target does not exist, so deleting the directory fails the gate until all 33 files are changed. `AGENTS.md` and `DEFERRED.md` name the directory in prose without a link.

## Decision

- **`docs/milestones/` is not deleted when the roadmap is delivered.** The files that accepted ADRs cite stay where they are, with the names they have, so those ADRs keep their evidence. The clauses of [0020](0020-documentation-layout.md), [0040](0040-delivery-workflow.md) and [1052](1052-the-roadmap-continues-past-m9-with-m10-the-milestone-of-the-deferred-work.md) that say the directory and its pointer line in `AGENTS.md` are deleted are replaced by this decision; every other clause of the three stands.
- This decision says nothing about whether the roadmap continues or about what the directory holds next. A milestone added to the roadmap is added to the directory as before.

## Consequences

- The 28 ADRs keep their evidence and stay immutable; `cargo xtask links` keeps checking every link into the directory.
- The README of the directory no longer says it will be deleted.
- A directory of plans accumulates the plans of finished milestones beside those of milestones to come; the status column of its README tells them apart.

## Alternatives considered

- **Delete the directory and rewrite the 28 ADRs to drop their citations.** Rejected: an accepted ADR is immutable except its Status line, and a citation that is removed takes with it the evidence the ADR gives for what it says.
- **Delete the directory and exempt its links from the link check.** Rejected: it makes the check that M10 built (a broken intra-repository link fails the gate) say a broken link is acceptable where it is inconvenient, and 28 ADRs would then point at nothing.
