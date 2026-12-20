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
- `Ostrel.attachBranches` joins a broadcast another stream or process started, listing the broadcast capability, and answers its branches as they end. Where the call had ended already the node sends the branches it owes and the final, with no `Accepted`, and the attach answers every branch: those the final lists, or those sent before it where it lists none, checked against each other as for a broadcast that is followed. A final that failed with no branch is the failure of the attach; a branch repeated, one the final does not list or lists as another, and an `Accepted` after a branch are protocol violations (`branch_repeated`, `branch_not_in_final`, `branch_differs_from_final`, `accepted_after_branch`) that reject the attach. This is Rust's `Client::attach_broadcast` (`joined`, `finished_after`, `into_broadcast`) and `decided`; the Java port agrees (its `BranchesTest` reads a branch back from an attach whose stream sends the branch and the decision, with no `Accepted`). An attach that ended with no branch first drafted here, which answered the decision alone, was a defect and is not a divergence: it dropped what the caller cannot ask for again.
- Stopping an iteration of the branches early leaves the call followed.
- A protocol violation of a broadcast carries a typed kind (`ProtocolViolation.kind`, such as `branch_repeated`), which the internal `Failure` keeps in `interruption.cause`. Rust (`Failure::interruption()`) and Python let a caller read it; the TypeScript public `OstrelFailure`, a plain object built by `failureOfCompletion`, drops the interruption, so TypeScript is less capable than the other ports. That is a parity gap, not a design choice.
- The public failure exposes the interruption as Rust and Python do, additively: `OstrelFailure.interruption` is `{ kind, cause }`, where `kind` is the interruption kind (`before_accepted`, `reattach`, `deadline_passed`, `protocol`, `unauthenticated`, `stream_lost`...) and `cause` is `{ kind, code }` for a break of the stream (`code` only where the gateway ended it with one) or a protocol violation, and nothing for any other cause; it is nothing where a final frame of the gateway decided the call. The violation tests of a broadcast read the kind from it. `BroadcastRun.endedAs()`, which was a test-only route to the internal failure, is removed.
- What would change it: a spec decision that callers must not branch on violations, which is judged unlikely.

## Consequences

A caller that wants the outcome of a broadcast reads `outcome`; one that stops reading calls `collect` or `detach`. A stub is unchanged.

## Alternatives considered

Leaving `Collected` without an outcome was rejected: a collect rule that fails (`RESPONDER_FAILED` with the branches that explain it) would be indistinguishable from a decision.
