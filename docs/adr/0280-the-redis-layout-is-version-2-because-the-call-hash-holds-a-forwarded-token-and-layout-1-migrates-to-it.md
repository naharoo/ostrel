# 0280. The layout is version 2 because the call hash holds a forwarded token, and layout 1 migrates to it

- Status: Accepted. Confirmed by the maintainer on 2026-12-13. Amends [0191](0191-layout-1-is-unreleased-so-its-fields-change-freely.md). Amended by [0291](0291-the-consequences-of-adrs-0267-0268-0271-0273-and-0280-are-corrected-here-and-not-in-place.md)
- Date: 2026-12-13

## Context

[0267](0267-a-forwarded-token-is-a-field-of-the-call-record-of-its-own-and-the-backend-deletes-it-when-the-call-becomes-terminal.md) added the field `forwarded_token` to the call hash, and a script that ends a call deletes it. A node that runs an ending script of before that change, on a call a node of this release admitted, would not delete the field: the raw user token would stay in the hash until the call expires. [0191](0191-layout-1-is-unreleased-so-its-fields-change-freely.md) kept `LAYOUT_VERSION` at `1` because nothing was deployed, and said the rule of the port ([§19.3](../spec/19-backend-abstraction.md): a change of layout provides forward migrations, or makes a node refuse to start) binds from the first release. The maintainer decided on 2026-12-13 to bump the version now: it costs nothing while nothing is deployed, and it removes the hazard for good, because a node of the earlier layout refuses to start on a Backend at layout 2.

## Decision

1. **`LAYOUT_VERSION` is `2`.** A node that finds layout 1 refuses to start (`the backend layout 1 is older than layout 2 this node requires: run ostrel migrate`); a node of the earlier release that finds layout 2 refuses to start (`newer than … upgrade the node`). The memory adapter's only layout follows the constant.
2. **Layout 1 migrates to layout 2 by rewriting the version and nothing else.** Layout 2 only adds a field a layout 1 hash never holds, so there is no data to convert. `ostrel migrate` on a layout-1 Redis writes `2`; the script writes only when the layout it finds is the one just before the target, and it still never downgrades. A layout further back has no migration path, and `migrate` says so (`no migration leads from layout N to layout M`), as before.
3. The migration is the step `N−1 → N`: `migrate.lua` takes the target and the layout it migrates from, so the next bump adds a step to the script and a case to the function that judges the outcome, with a test of each.
4. Conformance code F114 is written against `LAYOUT_VERSION`, not a literal, so the next bump does not edit it.

## Consequences

- A Redis that a development machine holds at layout 1 is migrated by `ostrel migrate`; one at an unreadable layout is still refused.
- A node of the earlier release still running when the Job migrates keeps its connection (it checks the layout at start only) and may end a call without deleting the token of a call an M4 node admitted. The rollout order of [§6](../spec/06-deployment-runtime.md), the Job before the nodes, with the nodes of the earlier release stopped, is what closes that window; nothing is deployed on layout 1.
