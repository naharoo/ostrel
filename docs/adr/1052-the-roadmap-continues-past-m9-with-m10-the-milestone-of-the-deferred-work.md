# 1052. The roadmap continues past M9 with M10, the milestone of the deferred work

- Status: Accepted. Amends [0040](0040-delivery-workflow.md): `docs/milestones/` lives until M10 is delivered. Amended by [1200](1200-the-roadmap-continues-past-m10-with-m11-the-milestone-that-measures-ostrel-on-aws.md): it lives until M11 is delivered
- Date: 2026-12-20

## Context

[`DEFERRED.md`](../DEFERRED.md) requires every row to say who should take it, and to have an owner before the milestone it belongs to is decomposed. M8 closed every row it inherited. M9 leaves rows of its own, and **three of them name their owner as a milestone**: *the milestone that first has a published version to consume*, *the milestone that next changes the wire enums*, and *the milestone that adds such a scenario to the suite*.

[Spec §31](../spec/31-milestones.md) ends at M9. Against that roadmap those three owners are **vacuous**: they name something that will never exist, and a row whose owner cannot exist is a row nobody will ever take. The deferral then reads as a decision to do the work later while nothing can ever be later — which is the shape of a document asserting what the repository does not do, the defect [rule 8](../../AGENTS.md) exists to prevent.

Two of M9's acceptance clauses are in the same position for a different reason. Clause 5 (each test kit against the released image) and clause 6 (all four packages installed from their real registries, running M1's first acceptance criterion) are provable in full only after the maintainer pushes the first tag, by design: before it there is no `ghcr.io/naharoo/ostrel:<version>` and no published version to resolve. Every pull request proves them up to the registry; the rest has no milestone to be proven in.

[ADR 0040](0040-delivery-workflow.md) states that `docs/milestones/` is transient and is deleted once the roadmap is delivered. A milestone after M9 keeps the directory alive past the date that clause was read to fall due, which is worth recording where the clause can be read rather than leaving a reader to reconcile the two.

## Decision

The roadmap continues past M9 with **M10**, decided by the maintainer on 2026-12-20. Its **entire content is the work M9 and its predecessors deferred**: the rows of `DEFERRED.md` it inherits and the two acceptance clauses the first tag makes provable. It adds no protocol, no frame, no capability and no product behaviour, and nothing enters it that no row and no struck clause names.

- A row whose owner names a milestone is owned by **M10**, and says so in the row itself, before M10's packages are decomposed.
- Each row stays the source of truth for what is missing and what waiting costs. [`docs/milestones/M10.md`](https://github.com/naharoo/ostrel/blob/2d0968ab6/docs/milestones/M10.md) references each row and adds only decomposition, order, dependencies and acceptance; **the change that does the work deletes the row**, as before. The rows are not copied into the plan: `DEFERRED.md` lives outside `docs/milestones/` precisely because the rows outlive that directory.
- §31 carries M10's scope and acceptance, as it does for every milestone.
- M10 starts once M9 merges, and the packages that need a real registry or the released image start only after the first tag — an ordering of the plan, not a new gate. It is **not** gated on M9's acceptance clauses, which is the rule for a milestone of §31: the clauses M9 leaves open are the ones M10 closes, so gating on them would reproduce inside this decision the vacancy it exists to remove.
- **`docs/milestones/` is deleted when the roadmap is delivered, as [0040](0040-delivery-workflow.md) says; the roadmap now ends one milestone later.** The clause is unchanged in substance and later in date. `DEFERRED.md` keeps its own home outside the directory for the same reason it always had it.

## Consequences

Every deferred row has an owner that exists, and the owner is one a reader can look up rather than a description of a future that was not planned. The two acceptance clauses M9 could only half-prove have a milestone in which they are proven, so the delivered figures and the unprovable remainder stop being the same sentence. `docs/milestones/` survives one milestone longer, which costs the repository a directory it was going to delete and buys M10 the same planning shape every milestone before it had.

The risk is that a milestone of deferred work becomes a place to put anything, and the stated scope is the answer to it: nothing enters M10 that a row or a struck clause does not already name. A second risk is that M10 defers in its turn; a row it writes names an owner that exists, and if that owner is another milestone, this decision is the precedent for how it is made, not a licence to name one that is not planned.

## Alternatives considered

- **Leave the rows as they are.** Rejected: three owners name nothing, and the cost each row records — a package caught by its first user, a wire divergence reaching a user through an SDK upgrade — is paid by whoever is surprised rather than by a plan.
- **Rewrite those owners as "whoever next touches X".** Rejected for the two that name a condition no change satisfies incidentally: a published version to consume and a change of the wire enums are events, not files someone touches, so the row would wait on a trigger that may never fire while reading as though it had an owner. It is the vacuous owner with its vacancy hidden.
- **Fold the work into M9.** Rejected: M9 is delivered, and two of the items cannot be proven before the first tag, which is the maintainer's action after the merge. Holding M9 open for them would hold a delivered milestone open on an action outside it.
- **Keep the plan out of `docs/milestones/` so that 0040's deletion clause needs no amendment.** Rejected: it would put one milestone's plan somewhere no other milestone's plan lives, to protect the wording of a clause rather than its intent, and `README.md` would have to describe two homes for the same thing.
