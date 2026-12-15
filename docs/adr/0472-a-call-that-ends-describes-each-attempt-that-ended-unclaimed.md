# 0472. A call that ends describes each attempt that ended unclaimed

- Status: Accepted. Amended by [0479](0479-an-attempt-that-ended-unclaimed-carries-the-group-of-its-queue.md)
- Date: 2026-12-15

## Context

[0471](0471-the-record-dates-the-queueing-of-an-attempt-and-the-end-of-one-nobody-claimed.md) dates the queueing of
each attempt and the end of one nobody claimed. A move lists only claimed attempts, so nothing ends the span of
the other kind at the transition that ended it.

## Decision

When a move completes the call, its node describes, before the attempt spans of the move and the call span, one
`ostrel.attempt` span for each dispatched attempt whose record says it ended unclaimed: from `queued_at` to the end,
a producer span under the call span, with the span id the dispatch drew, the attempt number, the outcome the record
holds and the attributes the claimed attempt spans share. They are in the order the attempts were queued.

The record keeps the group of an unclaimed attempt only as the name of a Broadcast branch, so the group attribute is
on the span of a branch and not on that of a unicast attempt. An attempt that was never dispatched has no span id
and no span, as before.

## Consequences

- The span of an attempt a retry followed is exported when the call ends, not when the attempt did; the trace is
  whole once the call span is.
- `ostrel_attempts_total` is not changed: it counts attempts a move names.
