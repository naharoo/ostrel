# 0825. The call page offers no reveal of a branch of a Broadcast, and the route and the logs give the branch payloads

- Status: Accepted. Amends [0682](0682-a-finished-broadcast-call-offers-no-reveal-of-a-result.md) in what it says is deferred
- Date: 2026-12-19

## Context

[ADR 0717](0717-the-result-of-a-branch-of-a-finished-broadcast-is-read-by-the-group-that-names-it.md) built the read of one branch of a finished, inspectable Broadcast (`Inspection::inspect_branch`) and the route `GET /calls/{id}/payload?part=result&branch=<group>` (admin only, audited with the branch like any reveal). What is not built is a reveal per branch on the call page, which [ADR 0682](0682-a-finished-broadcast-call-offers-no-reveal-of-a-result.md) leaves out because the page would show a control for each of a number of branches that nothing bounds.

## Decision

- The call page offers no reveal of a Broadcast's result, for good: not a button for the call, not one for each branch. The un-branched result stays refused (`InspectionRefused::Broadcast`) and its text tells an operator to name a branch through the route.
- An operator who needs the payload of a branch asks the route, or reads the logs of an op with `log_payloads`; both give the payload and both are audited.
- A control per branch is a design of the page: it reopens only with a visual design for a call that has many branches, and then by an ADR of its own. The row is deleted.

## Consequences

The page never offers a control the route refuses, and an operator is one request away from a branch. A Broadcast of many groups needs no scrolling list on the page.
