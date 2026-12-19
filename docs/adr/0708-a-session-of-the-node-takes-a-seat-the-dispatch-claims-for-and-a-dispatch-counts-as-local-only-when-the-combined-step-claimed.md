# 0708. A Session of the node takes a seat the dispatch claims for, and a dispatch counts as local only when the combined step claimed

- Status: Accepted. Amended by [0827](0827-a-seat-claims-only-with-a-credit-it-took-from-its-registration-and-a-claim-in-flight-holds-the-credits-it-asked-for.md)
- Date: 2026-12-18

## Context

[ADR 0702](0702-a-call-is-dispatched-and-claimed-for-a-local-registration-in-one-backend-step-that-never-jumps-a-queue.md) built `dispatch_and_claim` in the Backend, and nothing on the node called it: the node's dispatch does not know which registrations its own Sessions hold, and the claimed `Invocation` has to reach the Session loop of the edge that owns the registration, which `ostrel-core` cannot reach.

## Decision

- `ostrel-core` gains `LocalSeats`, one per node: a Session enrols each registration it holds as a *seat* (registration id, Session id, group, ops) with the sending end of a bounded channel of `LocalDelivery` (registration id and `Invocation`), and its `Enrolment` withdraws the seat on drop. Enrolling a registration again replaces its seat; an older enrolment's drop then withdraws nothing. The hub holds no credits: the Backend decides credits, liveness and queue order inside the step.
- A `Dispatcher` given the seats (`dispatching_locally`) reserves, for a unicast call it has selected a group for, a slot in the channel of the next seat in turn (registration id order, wrapping) that serves the op in that group *and has room*, and only then calls `dispatch_and_claim` with a fresh claim id and the node's lease. A call with no such seat, a Broadcast and a branch retry dispatch as before. `Claimed` puts the invocation in the reserved slot; every `NotClaimed` is the plain dispatch it applied, answered `Queued`, the slot is given back, and the claim path takes over.
- **Never claim what cannot be handed over.** A seat whose channel is full, whose Session stopped reading, or that was withdrawn is passed over, and where no seat can take the call the dispatch is exactly the plain dispatch with no claim made. A claim is an attempt with a lease, and the redelivery of a lapsed lease is only for at-least-once calls, so a claim no Responder ever received would end an at-most-once call `RESPONDER_LOST`, and would cost an at-least-once call a whole lease and one of its redeliveries. The one window left is the Session dropping its receiver after the slot was reserved; that is the Session dying after it took a delivery, which the lease already covers, and it is logged in the call's trace.
- **A lost answer of the combined step is repeated.** The step is idempotent by its claim id, so a node that got no answer (`Ambiguous`) sends the same step again, up to three sends in all: if the Backend applied it the repeat answers the claim and the invocation goes to the reserved slot; if it did not, the step applies now. A step the Backend never applied (`NotExecuted`) is not repeated. Where all three answers are lost the error is the Backend's, as for a plain dispatch, and a claim the step made stays the attempt of a lease that lapses; that is the one case left, which needs the Backend unreachable for the whole recovery.
- `ostrel_dispatch_local_total{op,node}` counts a call the combined step claimed; `ostrel_dispatch_remote_total{op,node}` counts every other call queued in a group's queue (the degrades included), so local over their sum is the hit rate of the steering. A dispatch that queued nothing counts as neither. The counters sit in the `Dispatcher`, beside the answer that decides them, and the admission and the waiting calls' dispatcher both count.
- The edge owns the other half: its Session loop enrols a seat for each registration, reads `LocalDelivery`, books the claimed invocation against the registration's credits as it books a claim's answer, and delivers it to its Responder.

## Consequences

The node's Sessions take their seats: the gRPC edge enrols one for each registration a Session holds, on one
bounded channel of the Session (`LOCAL_DELIVERIES_PARKED`), reads it beside its frames and books a delivery as a
claim's answer is booked (a credit spent, the attempt in flight, no claim made: `SessionRegistrations::delivered_locally`).
A seat lives as long as its registration: it is given up on a deregister, on a lease the Backend lost, by a
responder that drains and by a node that drains. A seat is picked in turn, not by credits, so a seat with none
is a degrade (one wasted step, then today's path); an edge that tracks credits may enrol and withdraw seats to
match. A Session that drains or ends does not settle while a slot is reserved or a delivery is unread: it
sends `Drained`, or concludes, only once every invocation the node claimed for it was written to its Responder (or
its slot was given back unused). Seats are withdrawn first, so the wait is bounded by one Backend step and its repeats.
Only a Session that dies (a broken stream, a stopped reader) leaves what the node claimed to the lease.

## Alternatives considered

- A `LocalRegistry` trait the edge implements: a second abstraction seam beside the three ports, for one implementation.
- Giving the hub the credits: a second copy of what the Backend decides, stale by the time it is read.
- Re-queueing an invocation no seat takes: the lease already does it, and a second path would have to be as idempotent as the first.
