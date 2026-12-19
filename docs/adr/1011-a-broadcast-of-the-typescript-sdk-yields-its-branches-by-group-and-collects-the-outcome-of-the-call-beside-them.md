# 1011. A broadcast of the TypeScript SDK yields its branches by group and collects the outcome of the call beside them

- Status: Accepted
- Date: 2026-12-19

## Context

The generated stubs return `Promise<sdk.Branches<…>>` from `branches` and `Promise<sdk.Collected<…>>` from `collect`. The Rust `Collected` carries the outcome of the call as a whole (the response the collect rule chose, or why there is none) beside its branches, and a `BranchStream` can be collected after it was read in part and cancelled; the first draft of the TypeScript types had neither. A branch is named after the group that served it, and the Rust SDK follows a broadcast with the `broadcast` capability and re-attaches through whatever breaks it, yielding a branch a new stream repeats once.

## Decision

- `BranchResult.responder` is the group of Responders that served the branch. `Collected` gains `outcome: Result<R, E>` (the call as a whole) and its `callId` is `string | undefined`, nothing where the call was never accepted. `Branches` gains `collect()`, `cancel(reason)` and `detach()`: `collect` and `cancel` are the Rust `BranchStream::collect` and `BroadcastHandle::cancel`, and `detach` stands for the drop JavaScript has no counterpart of.
- `decided` is true only where Ostrel sent its decision and the branches received agree with those it lists; a call the SDK ended because it could not be followed any further (a stream that cannot be attached again, a protocol violation, a deadline) is not decided and keeps the branches received.
- `branches` rejects with `OstrelCallError` where the call fails before it is accepted, since no stream exists; `collect` answers a `Collected` with no branch and the failure as its outcome, and throws only where `throwOnError` is `true`.
- A broadcast is submitted, followed and re-attached as a unary call is, listing `attach,broadcast,cancel_by_key,moved,progress`, so it keeps the rules of a unary call about a request proved never written. A branch repeated on one stream, a branch that changed, one the decision does not list, one that differs from the decision and one with no outcome are protocol violations, as in Rust.
- Stopping an iteration of the branches early leaves the call followed.

## Consequences

A caller that wants the outcome of a broadcast reads `outcome`; one that stops reading calls `collect` or `detach`. A stub is unchanged.

## Alternatives considered

Leaving `Collected` without an outcome was rejected: a collect rule that fails (`RESPONDER_FAILED` with the branches that explain it) would be indistinguishable from a decision.
