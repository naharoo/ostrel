# 0074. Core dispatch: group selection, pre-claim outcomes and the reaper-driven path

- Status: Accepted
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
  [§11.7](../spec/11-call-lifecycle.md), whose protobuf shape is `[SD]`, kept neither the pinned group nor the
  `target_group` option, and the policy snapshot keeps only the op's target expression — so a reaper could not
  learn the group: the CEL target would have to be re-evaluated (a second home for the rule, needing the
  caller's identity and the request rebuilt), and a group that came from the caller's option was gone for good.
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

**The group a `TARGETED` call is pinned to is kept on its record**, as `CallRecordInit.pinned_group` (field 20,
empty for the other modes). Refusing a reaper-driven dispatch instead would weaken a delivery guarantee — a call
a live group could serve would end `DEADLINE_EXCEEDED`, and its `Dispatch` entry would be re-claimed and
re-refused every reaper interval until then — and [§11.7](../spec/11-call-lifecycle.md)'s record shape is
`[SD]`, so the rule of the repository's own instructions (pick what never weakens a delivery, safety or
security guarantee) decides it. It is also cheap: both adapters store the record as one encoded blob, so
neither changes, and prost ignores a field it does not know, which keeps a rolling upgrade readable both ways.
The port parses the field once (`pinned_group`, carried as `ValidatedCall::pinned_group`) and `admit` rejects a
record whose pinned group is not a group name, so no unreadable group reaches a dispatch.
`GroupSelectionError::TargetGroupUnknown` stays for a record that claims `TARGETED` and names no group, which
is now a corrupt record rather than a normal path; such a call ends at its deadline through the `CallDeadline`
reaper, which [§11.8](../spec/11-call-lifecycle.md) names as the second handler of an `ADMITTED` call.

**The outcome of an unclaimed invocation is decided from the membership of the group it could have been claimed
from**: the pinned group for a `TARGETED` call, and every group of the op for the modes whose record does not
say which group the invocation waits in. `OVERLOADED` while such a group has a live registration, else
`NO_RESPONDERS`. For a pinned call this is exactly [§11.5](../spec/11-call-lifecycle.md) step 4's "the group";
for `ANY` and `PREFERRED` the op's groups still stand in for it, and both outcomes are pre-claim outcomes of
the attempt with `executed: NO` and retry-safe, so the remaining approximation can only name the wrong one of
the two.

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
- A `TARGETED` call whose admitting node dies between `admit` and `dispatch` is dispatched by any node's
  `Dispatch` reaper, to the group its admission pinned it to, so no mode can leave a call `ADMITTED`.
- The record carries one more field, which every reader of `ostrel.internal.v1` must keep locked and never
  renumber; a node of an older version ignores it, and a call it admits has no pinned group, so a reaper of a
  newer node refuses that call's dispatch as a corrupt record. The window is one rolling upgrade.
- A queue expiry of a `TARGETED` call names the outcome of its own group. `ANY` and `PREFERRED` still read the
  op's whole membership, which closing would need the group of a queued invocation on `CallRecord`.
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
- **Refusing the reaper-driven dispatch of a `TARGETED` call and letting it reach its deadline.** Rejected: a
  call a live group could serve must not end `DEADLINE_EXCEEDED` because the node that admitted it died, which
  is exactly the failure the watchdog exists for.
- **Keeping the group of every queued invocation in the dispatching node's memory.** Rejected: another node's
  reaper handles the expiry, so the memory would be lost exactly when it is needed.
