# 0074. Core dispatch: group selection, pre-claim outcomes and the reaper-driven path

- Status: Proposed
- Date: 2026-12-04

## Context

The core dispatches a unicast call to one group of its op's membership: group selection
([§11.4](../spec/11-call-lifecycle.md)) picks the group, the dispatch algorithm
([§11.5](../spec/11-call-lifecycle.md)) enqueues the invocation of the attempt or ends the attempt with a
pre-claim outcome, and the `Dispatch` watchdog runs the same algorithm on any node when the admitting node dies.
The core loop's calls wait no time for a responder, so only the `W = 0` branches apply.

Five points are not settled by the spec, or not reachable with the state the Backend port exposes:

- The weighting of `ANY` is marked `[SD]`, with "uniformly random" as the spec's own suggestion.
- A pre-claim outcome "always goes through the retry algorithm ([§13.3](../spec/13-retries-redelivery.md)), via
  `resolve(Fail{…}, next)`", and the in-memory Backend takes such a failure of a unicast call as
  `ResolveTarget::Call` with `Next::Final`; a branch target is Broadcast-only.
- [§11.4](../spec/11-call-lifecycle.md) pins a `TARGETED` call to the group its admission computed, from the
  op's CEL target or the caller's `target_group` option, and [§11.5](../spec/11-call-lifecycle.md) has a reaper
  run the same algorithm for a call whose node died. The call record of
  [§11.7](../spec/11-call-lifecycle.md) keeps neither the pinned group nor the `target_group` option, and the
  policy snapshot keeps only the op's target expression, so a reaper cannot learn the group: the CEL target
  would have to be re-evaluated (a second home for the rule), and a group that came from the caller's option is
  gone for good.
- [§11.5](../spec/11-call-lifecycle.md) step 4 decides the outcome of an unclaimed invocation from "the group"
  it waited in. `CallRecord` does not expose the group of a queued invocation, only the group of a claimed
  attempt.
- [§11.1](../spec/11-call-lifecycle.md) leaves a `dispatch` that fails after a successful `admit` to the
  `Dispatch` watchdog, while [§19.5](../spec/19-backend-abstraction.md) has a node retry every mutating method
  three times within a window the Backend's configuration sets.

## Decision

**`ANY` draws uniformly among the candidate groups, through a plain function parameter.** `GroupDraw` holds one
function, `below`, which answers a number below the bound it is given; its production value draws uniformly
(`rand`). The draw is not a port: a test passes its own function, as the audit established for `SecretSource`,
and `GroupSelection::candidates` stays a pure query a test can assert on its own.

**A pre-claim outcome is applied as `resolve(Fail{outcome}, Call(call_id), Next::Final)`.** The outcome carries
its code alone — `NO_RESPONDERS` or `OVERLOADED` — because the Backend fills in the call id, the attempts made
and whether the call executed (`NO`, as nothing was claimed). `Next::Final` is honest while an op's
`max_attempts` is 1, which the admission enforces; the retry decision of
[§13.3](../spec/13-retries-redelivery.md) replaces it where a second attempt is possible. The outcome keeps its
own type, `PreClaimOutcome`, so that it stays the attempt's outcome rather than the call's.

**Group selection is re-run for every dispatch of an attempt, and the core loop never redelivers**, so the
`[SD]` choice of [§11.4](../spec/11-call-lifecycle.md) — re-select per retry attempt, keep the group for a
redelivery — is recorded here but not yet implemented: retries and redelivery are out of the core loop's scope.

**The reaper-driven dispatch of a `TARGETED` call is refused, loudly.** `DispatchableCall::of_record` answers
`GroupSelectionError::TargetGroupUnknown`, the `Dispatch` entry is left due, and the call ends at its deadline
through the `CallDeadline` reaper, which [§11.8](../spec/11-call-lifecycle.md) names as the second handler of an
`ADMITTED` call. Guessing the group, or re-evaluating the target expression from the record, could send the call
to a group the caller's tenant may not use, which pinning exists to prevent. Every other mode is dispatched by
the watchdog from the record alone. Letting a call reach its deadline is a delay, not a wrong delivery; the fix
is a pinned group on the call record, which needs the record's protobuf and so the maintainer.

**The outcome of an unclaimed invocation is decided from the op's whole membership**: `OVERLOADED` while any
group of the op has a live registration, else `NO_RESPONDERS`. Both are pre-claim outcomes of the attempt with
`executed: NO` and both are retry-safe, so the approximation can only name the wrong one of the two; the
alternative — having the core keep the group of a queued invocation per node — would be state the Backend owns.

**A `dispatch` the node cannot write is left to the watchdog**, without a retry loop in the core. The retry
budget of [§19.5](../spec/19-backend-abstraction.md) has one home, the admission's, and it is parameterised by
a Backend configuration the core does not hold; duplicating it for the dispatch would duplicate the rule. The
call keeps its `Dispatch` entry, so a reaper finishes the dispatch within `dispatch_grace` plus a reaper
interval, and the caller keeps waiting, exactly as [§11.1](../spec/11-call-lifecycle.md) describes.

**The admission hands the dispatch what it decided.** `AdmittedCall` carries the op, the Backend time the call
was admitted at — the instant its deadline and its `Dispatch` watchdog are measured from — and the group
selection with the group a `TARGETED` op pinned it to, in place of the former `target_group`. With `W = 0` the
wait of [§11.5](../spec/11-call-lifecycle.md) ends at the admission, so the queue expiry is
`max(admitted_at, now + claim_grace)`, computed with checked arithmetic that refuses an unrepresentable
instant instead of saturating.

## Consequences

- A test asserts the distribution of `ANY` by injecting the draw, and the production draw is one line.
- `PreClaimOutcome` is the single home of the `NO_RESPONDERS`/`OVERLOADED` mapping, which M1-29's retry work
  reuses: only the `Next` it passes changes.
- A `TARGETED` call whose admitting node dies between `admit` and `dispatch` ends `DEADLINE_EXCEEDED` instead of
  being dispatched, and its `Dispatch` entry is handled again every reaper interval until then. Calls of the
  other two modes are unaffected.
- A queue expiry may report `OVERLOADED` where the spec's reading of "the group" would report `NO_RESPONDERS`,
  for a `TARGETED` call whose own group lost its registrations while another group kept one.
- A transient Backend failure during a dispatch costs the call up to `dispatch_grace` plus a reaper interval
  instead of a few jittered retries.
- Every consumer of `AdmittedCall.target_group` reads `AdmittedCall.selection` instead, which also tells it how
  the group of a non-targeted call is chosen.

## Alternatives considered

- **A `Draw` or `Random` port.** Rejected: the ports are `Backend`, `Clock` and `KeyProvider`, and a test that
  must replace a function passes a function.
- **Re-evaluating a `TARGETED` call's CEL target in the reaper.** Rejected: it gives the rule a second home, it
  needs the caller's identity and the request rebuilt from the record, and it still cannot recover a group that
  came from the caller's `target_group` option.
- **Dispatching a `TARGETED` call whose group is unknown to any live group.** Rejected: it breaks the tenant
  pinning the mode exists for.
- **Keeping the group of every queued invocation in the dispatching node's memory.** Rejected: another node's
  reaper handles the expiry, so the memory would be lost exactly when it is needed.
