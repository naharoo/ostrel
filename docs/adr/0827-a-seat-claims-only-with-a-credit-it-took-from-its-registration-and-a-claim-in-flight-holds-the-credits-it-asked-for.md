# 0827. A seat claims only with a credit it took from its registration, and a claim in flight holds the credits it asked for

- Status: Accepted. Amends [0708](0708-a-session-of-the-node-takes-a-seat-the-dispatch-claims-for-and-a-dispatch-counts-as-local-only-when-the-combined-step-claimed.md)
- Date: 2026-12-19

## Context

[ADR 0708](0708-a-session-of-the-node-takes-a-seat-the-dispatch-claims-for-and-a-dispatch-counts-as-local-only-when-the-combined-step-claimed.md) gave the seats no credits: the Backend was to decide them inside `dispatch_and_claim`. The Backend's count is the registration's advertised credits less what was claimed since, and it is not the responder's: the advertised credits come from the Session's `renew` on each heartbeat, and each `renew` resets what was claimed since. Two spenders then draw on one credit without either seeing the other:

- the Session's claim asks for as many invocations as the registration has credits, and books what it took only when the answer comes back; a combined step for the same registration in the meantime takes one more;
- a combined step's invocation waits in the seat's channel until the Session reads it, and a claim the Session begins meanwhile asks for the credit that invocation already spent;
- a heartbeat's renewal, read before either is booked, advertises the credits again and resets the Backend's count, so the Backend's check passes for credits already spent.

`SessionRegistrations::delivered_locally` then took the credit with a saturating subtraction, so the overspend was silent on the node. The responder's SDK is not silent: it ends its Session ("the node sent an invocation the responder granted no credit for"). The benchmark of held connections met it on every run at 8 000 held calls (`benchmarks/m8.md`). The credit guarantee is the node's: credits are node-local, and the Session is the only place that knows them.

## Decision

- A registration's credits that no claim asked for and no seat took are one ledger, `UnpromisedCredits` in `ostrel-core`, which the Session holds and its seat shares (`SeatTerms::credits`). Both spend from it under one lock.
- `LocalSeats::reserve` takes a credit with the slot: a seat with room and no credit is passed over, as a full one is. A reservation dropped unused (the step only dispatched, or failed) gives the credit back, unless the responder's credits stopped; one that delivered has spent it. The Session books the delivery without spending a second credit.
- A claim the Session begins is promised every unpromised credit it asks for (`pending_claim`), which the seat cannot take while the claim is in flight or its answer is unknown. Its answer settles the promise in one step: what it took is spent, the rest is free again. A claim the Backend proves not made, and one given up past its replay window, give back their whole promise.
- What a registration advertises, and what makes it claim on a wake or continue, is what it holds unspent: the unpromised credits and the promised ones. A grant is bounded by the capacity left by the attempts in flight, the promise and the credits seats took for invocations not yet booked. A registration given up, and every registration of a responder that drains, stop their ledger: no credit is held or given back after that, and a registration taken again after it was given up starts a new one. A claim of the registration given up that is still in flight, or whose answer is unknown, keeps the ledger it was promised from: its promise is not the new registration's (it is neither advertised nor given room), it settles on that stopped ledger, and each invocation it takes spends a free credit the responder granted the new registration; one no credit is free for is not delivered and its lease ends the attempt.
- A credit a reservation gives back wakes its registration, which claims as if a call had been queued for it: the step
  that gave it back has queued the call (or failed), and the wake of that call may have reached the registration while
  the seat held its only credit and been passed on or dropped. A credit spent, or given back to a stopped ledger, wakes
  no one.
- A delivery names the ledger its seat spent from. A registration given up and taken again under the same id has a new
  ledger, whose credits the responder granted the new registration: an invocation a seat of the old one took spends a
  free credit of the new ledger, and where none is free it is not delivered and its lease ends the attempt. A
  registration no longer held keeps the attempt as a re-homed one, as before.
- An invocation not delivered for want of a credit of the new registration, by a seat or by a claim, ends by its
  attempt's lease as any invocation claimed and not delivered does: an `AT_LEAST_ONCE` call is redelivered; an
  `AT_MOST_ONCE` call, the default, ends `RESPONDER_LOST` with executed `UNKNOWN`, although its invocation was never
  sent, and is not redelivered, even to the responder that registered again. That is the shipped behaviour, accepted
  because the alternative it replaces sent the invocation to a responder that had granted no credit for it, which ends
  that responder's whole Session; holding the invocation re-homed until the new registration grants a credit is not
  built, and is the maintainer's to decide.
- A call whose record is `WAITING` takes no combined step: the Backend claims only an admitted call in it, so the step
  could only degrade to a plain `dispatch`, and it would hold a seat's credit meanwhile. The dispatcher of the waiting
  calls dispatches plainly.
- The Backend's check in `dispatch_and_claim` stays as it is: an approximate second refusal, never the guarantee.

## Consequences

An invocation the node hands a Responder, by a claim or by a seat, is one the Responder granted a credit for, whatever the order of claims, combined steps, deliveries, heartbeats, and a deregister and register of the same id; an invocation that order leaves with no credit is not handed over and ends by its lease, as above. A combined step is not tried while the registration's credits are all promised to a claim in flight: such a call is dispatched plainly and claimed by the next claim, which the hit rate counts as remote. Tests in `ostrel-edge-grpc` hold a claim open and a reservation open to pin both orders, hold a give-back on either side of the wake of the call it queued, and hold a reservation across a deregister and a register of the same id, delivered with and without a credit of the new registration; tests in `ostrel-core` pin the ledger, a claim in flight or unanswered across a deregister and a register of the same id, and the waiting call's plain dispatch. A scenario that needs a call claimed in the combined step admits it once its registration's claims have settled with every credit held by the seat (`Cluster::until_claims_settled`).

## Alternatives considered

- Bounding a claim by the Backend's count: it is renewed on the heartbeat, so the credits a responder grants between two heartbeats would wait for the next one, and the count is reset from a renewal that can be stale.
- Subtracting the deliveries parked in the seat's channel from the claim: a combined step still in flight is not yet in the channel, and a claim in flight is not visible to the seat.
