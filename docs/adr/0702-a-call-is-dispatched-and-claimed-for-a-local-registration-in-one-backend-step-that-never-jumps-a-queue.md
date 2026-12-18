# 0702. A call is dispatched and claimed for a local registration in one Backend step that never jumps a queue

- Status: Accepted. Amended by [0709](0709-the-combined-step-follows-the-claims-rules-for-every-op-every-path-and-every-repeat.md)
- Date: 2026-12-18

## Context

A call whose caller and Responder are served by one node pays a `dispatch`, a queue notification and a `claim_invocations` race to hand the invocation to a Session on the same node. Every guarantee (dedup, quotas, re-attach, redelivery, the reapers, audit) is a property of the transitions happening in the Backend, so the combination must be one Backend transition that leaves exactly what the two leave, and must not let a call overtake an older one ([spec §11.5](../spec/11-call-lifecycle.md), [§19](../spec/19-backend-abstraction.md)).

## Decision

`Backend::dispatch_and_claim(call, spec, claim)` dispatches a unicast call to the queue of the group of the registration `claim` names and claims that one invocation for the registration, atomically. It answers `DispatchedClaim::Claimed { moved, invocation }` (the call went `ADMITTED` to `RUNNING`, ending no attempt) or `DispatchedClaim::Dispatched { transition, because }`, the plain `dispatch` it applied instead and why.

- **The refusals are decided inside the step**, on the state it reads, in this order: `CallNotAdmitted` (any state a dispatch applies to but `ADMITTED`; a call a dispatch finds stale is `Transition::Stale` with the same reason), `RegistrationNotLive` (unknown, removed, held by another Session, past its lease), `NoCredits` (advertised credits not used by claims since), `GroupAtLimit` (the call's `group_max_in_flight` counted as a claim counts it), `KeptFromTheRegistration` (the previous attempt's Session within a second, instance labels the registration lacks within the preference wait), `OlderInvocationWaits` (an invocation the registration may claim, by the claim's own rules, waits in the group's queue or the unassigned queue, or the check cannot show none within the claim's pass bound).
- **Idempotent by claim id** as `claim_invocations` is: a repeat within the replay window answers the invocation as `Made::Replay`; a claim id that was made for another call or another registration is a `Conflict`. A degrade is not remembered: its repeat is the plain `dispatch`'s own, stale.
- **Loud misuse**: a target that is not the queue of one group of a unicast call (a Broadcast, a branch, the unassigned queue), a group that is not the registration's, an op the registration does not serve, a queue expiry or a lease the Backend cannot represent are `Invalid` and write nothing.
- **No notification**: the step publishes `CallChanged` `RUNNING`, never `Enqueued`: nobody is woken to race a claim that is already made.

Redis runs it as one script that shares the claim script's machinery (the scan of the queues, `has_room`, `start_attempt`) and the dispatch script's `leave_for_dispatch` and `record_dispatch`, so the claim rules have one home. The memory adapter reuses the claim's `Taker`, `group_has_room` and `start_attempt`.

## Consequences

The node can steer a call to a registration it holds with no queue race and no second round trip. A caller that holds a registration with credits but sees an older invocation waiting gets today's path. The refusals are conformance rows F432 to F443 on every adapter. A claim script change must keep the combined script's use of its machinery working, which the same rows pin.

## Alternatives considered

- Doing the claim in the node after a `dispatch` and accepting the race: the claim could take an older invocation, and the queue notification still wakes every registration.
- Claiming through `claim_invocations` with a pinned call id: a claim that names a call is a second claim API with the herd rules of the first.
- Remembering a degrade for replay: a plain dispatch already answers its repeat as stale, and a remembered degrade would have to carry the first answer's `Moved`.
