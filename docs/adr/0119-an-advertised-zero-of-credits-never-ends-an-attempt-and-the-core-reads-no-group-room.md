# 0119. An advertised zero of credits never ends an attempt, and the core reads no group room

- Status: Accepted
- Date: 2026-12-06

## Context

[§11.5](../spec/11-call-lifecycle.md) step 3 said that where the selected group advertises no credit and the call has no wait (`W = 0`, which a retry always has), the attempt ends `OVERLOADED` at once; otherwise the invocation is queued with a queue expiry of at least the claim grace, "the grace prevents spurious `OVERLOADED`". The two sentences disagree about the case the grace exists for: a registration advertises the credits it held at its last heartbeat ([§18.5](../spec/18-responders.md)), so a heartbeat between the claim of a responder's only credit and the grant that returns it advertises zero, and a dispatch in that window ended the call `OVERLOADED`, executed `NO`, though a credit was about to be free. A responder with one credit that failed an attempt made its retry end `OVERLOADED` about once in seven runs.

[§26.4](../spec/26-quotas-capacity.md) and [§11.5](../spec/11-call-lifecycle.md) also say a group at `group_max_in_flight` queues the invocation until a slot is free or its queue expiry. The Backend holds that limit exactly at the claim ([ADR 0107](0107-group-concurrency-is-a-set-of-running-attempts-counted-at-the-claim.md), conformance F28, F30, F71, F91, F164–F171). The question for the core was what it reads to know a group's room, and how stale that may be.

Two other rows were left for this part: a resume naming another client's registration, which the Backend refuses with a `Conflict` ([ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md)) and the core did not map, so the Session ended with an internal error; and the unassigned queue, which the waiting stage already dispatches to for `AT_LEAST_ONCE` calls.

## Decision

**An advertised zero never ends an attempt at dispatch.** The group is selected as before (groups with advertised credits are preferred when the selection mode picks among several, and a group without any is still selected when no other is) and the invocation is queued with the queue expiry `max(wait_until, now + claim_grace)`, for a first attempt, a retry and a call with no wait alike. `OVERLOADED` is only the outcome of the queue expiry, produced by the `Queue` reaper, and goes through the retry rule like every pre-claim outcome. A redelivery never passed this check: it is queued by the Backend with its queue expiry at the call's deadline. The spec sentence is corrected and marked `[SD]`. This is the choice that never weakens a delivery guarantee: an attempt that a claim could take within the claim grace is never ended on an approximate, possibly stale zero, and the price is that a group which truly has no credit ends `OVERLOADED` a claim grace later instead of at once, with `executed NO` either way.

**The core reads no group's room.** The `Backend` port carries no read of a group's running attempts, and none is added: a read would be stale by the time the invocation is queued, and the claim re-checks the limit and the credits exactly inside the Backend's step, so a group at its limit that the core did not avoid takes nothing past the limit. Selection therefore weighs the advertised credits only. A group at its limit is selected, the invocation waits queued until an attempt of the group ends or its queue expiry ends it `OVERLOADED`. What the Backend re-checks at the claim is pinned by F28 (the limit across parallel claimers, per group, a place given back by every end), F30 and F164–F166 (the unassigned queue and what a group with room takes), F71 and F169 (the places return, an expired lease counts for nothing), F91 (two ops of one registration with their own limits) and F171 (a stopping attempt holds its place). The unassigned queue is dispatched to where the waiting stage already does it, for an `AT_LEAST_ONCE` call that finds no group, one rule for both.

**A foreign resume is refused with a reason.** A `Conflict` from `register` becomes `RegisterRefused::RegIdTaken`, answered as `RegisterFailed{PERMISSION_DENIED}` with a violation that says the registration is live and belongs to another client or is defined with another group or other ops, and that only its owner re-binds it as it was defined. The Backend answers the same `Conflict` for a foreign client and for a redefinition by the owner, and the core does not guess between them; both are a refusal of a re-bind the Backend will not make, and an SDK that resumes sends the definition it registered. The Session holds nothing for the refused registration, the owner's registration is untouched, the other registrations of the resume are still re-bound, and the Session stays open. A Backend failure of any other kind still ends the Session.

## Consequences

- A call to a group whose responders are all busy, with no wait, now ends `OVERLOADED` after the claim grace (default 5 s) instead of at once. A caller that wants a faster answer lowers `housekeeping.claim_grace`; a retry no longer risks a spurious `OVERLOADED` on one credit.
- The end-to-end retry scenarios register their responder with one credit again.
- `PreClaimOutcome::Overloaded` is produced only where an invocation expires unclaimed.
- Core never learns a group's room, so a group at its limit still receives invocations that wait; a reaper or a claimer on any node holds the limit. If a later milestone wants load-aware selection it needs a port read and its own decision.
- The `PERMISSION_DENIED` of `RegIdTaken` also covers the owner redefining a live registration; a distinct reason would need the Backend to say which rule refused.

## Alternatives considered

- **Keep the immediate `OVERLOADED` for a retry and a call with no wait, and give the retry a second credit in the scenarios.** Rejected: it hides a stale read behind a test and weakens the delivery of a retry in production.
- **Queue only a retry on a zero.** Rejected: a first attempt with no wait is just as exposed to a stale zero, and two rules for one read is the duplication the spec sentence invited.
- **Add a group-room read to the port for selection.** Rejected for now: a read is stale before the invocation is queued, both adapters and the conformance suite would grow for a preference the claim already makes exact.
- **Tell the owner from a stranger by reading the registration after the `Conflict`.** Rejected: a second read to word a message, with a race, for a case the SDK never produces.
