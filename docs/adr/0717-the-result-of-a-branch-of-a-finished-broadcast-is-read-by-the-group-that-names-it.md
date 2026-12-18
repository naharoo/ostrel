# 0717. The result of a branch of a finished Broadcast is read by the group that names it

- Status: Accepted
- Date: 2026-12-19

## Context

`Inspection::inspect` refuses the result of a Broadcast, which is the results of its branches, and nothing showed a branch. The read an operator needs is one branch of a call that is over.

## Decision

- `Inspection::inspect_branch(call_id, group, clearance)` is a read of its own beside `inspect`, which keeps its signature (`CallId`, `PayloadPart`, `Clearance`): a group is an argument of one part only, and a part enum that carries a string would stop being `Copy` for every reader of it.
- It applies the rules of every inspection first (admin before anything is read, an op `inspectable` in the revision the call ran under), then refuses a call that is no Broadcast (`NotABroadcast`) and a Broadcast that has not ended (`ResultPending`: the snapshot of its branches is fixed by the decision, and a branch that has ended is not shown ahead of it), and a group the Broadcast has no branch for (`NoSuchBranch`).
- The branch is read from `Backend::branch_results` and opened as the answer of a call is: a declared error with its type, a response as the JSON of the revision the call ran under, and a branch that ended with neither is `NoResult`. The code that tells an answer is one, shared with the result of a call.
- The un-branched result of a Broadcast stays refused as `Broadcast`; its text now tells the asker to name a branch, where it said that no branch is shown.
- The control route answers `NotABroadcast` `409` and `NoSuchBranch` `404`.

## Consequences

The core can show every branch. The route's `branch` query key and the reveal on the call page are not built: `ostrel-control` is where they go.
