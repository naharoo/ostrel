# 0186. A registration is woken by the notifications of its queues and polls where it has none

- Status: Accepted; amended by [0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md)
- Date: 2026-12-09

## Context

A call queued for a Responder that is idle with credits waited for the next claim poll of its Session, so a call took a poll interval. [§18.5](../spec/18-responders.md) says a node claims when a dispatch notification for one of the registration's queues arrives, and is silent on how that wake is built, what happens when the subscription cannot be had, and what a wake does to a Session that drains.

## Decision

- A registration holds a watch of the Backend's notifications of its group's queue and of the unassigned queue of each of its ops. The watch starts closed: registering, and resuming, wait for no subscription, so a Session with many registrations whose subscriptions hang still serves its heartbeats, results and cancels.
- The Session asks the Backend to subscribe each closed watch beside its frames: as soon as the registration (or the resume) is answered, and again at each claim tick until it is open. The request is bounded by 250 ms. A call queued between the registration reaching the Backend and the subscription opening is not missed: the claim for the registration follows the moment its subscription opens, and it reads the queue. A registration whose subscription is refused, not made in time or later ended is served without it: it claims at its poll interval, and the node says so once per outage in a warning and, in an info line, when it is woken again. The request never runs inside a claim, and a refused subscription makes no claim, so a call queued while the watch was closed waits for neither the next tick nor a stalled Backend connection. A Session that has been told to drain asks for none. A Backend that publishes nothing is never subscribed to.
- One poll of the watch reads at most 64 notifications and asks to be polled again, so a subscription that never runs dry gives the rest of the Session's work a turn; a burst larger than 64 makes more than one wake and so more than one claim. Every notification that waits is read before the claim, so a burst of calls makes one claim.
- A wake claims for the one registration it names; the registrations of a Session are woken in turn, starting after the one woken last, so a registration with a call always queued cannot starve the others.
- A Session whose responder sent `Drain` makes no claim on a wake.
- Every registration of a group with credits claims on each notification for its queues. They race for the call and the claim script settles it; the registrations that lose spend a claim that takes nothing.

Both Backends publish `Enqueued` on the `(op, group)` channel for every invocation they queue (the call's own, each branch of a Broadcast, a retry), and both hold at most `INBOX_CAPACITY` undelivered notifications per subscription, dropping the oldest and never blocking the publisher; a dropped notification is what the poll covers.

## Consequences

- A call queued for an idle Responder reaches it in about one Backend round trip, not a poll interval ([`benchmarks/m2.md`](../benchmarks/m2.md)).
- With many idle registrations of one group, each enqueue makes each of them claim: a thousand registrations are up to a thousand claim scripts per enqueue. This is not measured under that population; the row in [`docs/milestones/M2.md`](https://github.com/naharoo/ostrel/blob/305a5155d/docs/milestones/M2.md) keeps it.
- A refused or stalled subscription costs its registration a request of up to 250 ms at each claim tick until the Backend subscribes it; it holds no registration, heartbeat, result, cancel or `Drain` of the Session, which the loop serves meanwhile. The Backend that refuses is likely failing the claim too.
- On Redis a subscription that is "open" is not necessarily acknowledged by the server: when the pub/sub connection is not current the adapter restores the subscription later, so a notification published in between is not delivered and the registration's poll covers it.

## Alternatives considered

- Wake one registration of a group per notification: the node does not know which of them has credits and capacity for the op without asking the Backend.
- Re-subscribe on a timer of its own: the claim tick already exists and is the cadence the poll runs at.
