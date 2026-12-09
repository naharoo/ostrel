# 0186. A registration is woken by the notifications of its queues and polls where it has none

- Status: Accepted
- Date: 2026-12-09

## Context

A call queued for a Responder that is idle with credits waited for the next claim poll of its Session, so a call took a poll interval. [§18.5](../spec/18-responders.md) says a node claims when a dispatch notification for one of the registration's queues arrives, and is silent on how that wake is built, what happens when the subscription cannot be had, and what a wake does to a Session that drains.

## Decision

- A registration holds a watch of the Backend's notifications of its group's queue and of the unassigned queue of each of its ops. The watch is opened before the registration reaches the Backend, so a call queued right after cannot be missed.
- Opening waits at most 250 ms. A registration whose subscription is refused, not made in time or later ended is served without it: it claims at its poll interval, and the node says so once per outage in a warning. Each claim of such a registration subscribes it again (again bounded by 250 ms) until it is open, and says in an info line that it is woken again. A Backend that publishes nothing is never subscribed to.
- One poll of the watch reads at most 64 notifications and asks to be polled again, so a subscription that never runs dry gives the rest of the Session's work a turn. Every notification that waits is read before the claim, so a burst of calls makes one claim.
- A wake claims for the one registration it names; the registrations of a Session are woken in turn, starting after the one woken last, so a registration with a call always queued cannot starve the others.
- A Session whose responder sent `Drain` makes no claim on a wake.
- Every registration of a group with credits claims on each notification for its queues. They race for the call and the claim script settles it; the registrations that lose spend a claim that takes nothing.

Both Backends publish `Enqueued` on the `(op, group)` channel for every invocation they queue (the call's own, each branch of a Broadcast, a retry), and both hold at most `INBOX_CAPACITY` undelivered notifications per subscription, dropping the oldest and never blocking the publisher; a dropped notification is what the poll covers.

## Consequences

- A call queued for an idle Responder reaches it in about one Backend round trip, not a poll interval ([`benchmarks/m2.md`](../benchmarks/m2.md)).
- With many idle registrations of one group, each enqueue makes each of them claim: a thousand registrations are up to a thousand claim scripts per enqueue. This is not measured under that population; the row in `docs/milestones/M2.md` keeps it.
- A refused subscription costs up to 250 ms at each claim of its registration until the Backend subscribes it, and the Backend that refuses is likely failing the claim too.

## Alternatives considered

- Wake one registration of a group per notification: the node does not know which of them has credits and capacity for the op without asking the Backend.
- Re-subscribe on a timer of its own: the claim tick already exists and is the cadence the poll runs at.
