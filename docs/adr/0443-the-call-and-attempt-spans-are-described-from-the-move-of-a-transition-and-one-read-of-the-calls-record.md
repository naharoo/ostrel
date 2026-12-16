# 0443. The call and attempt spans are described from the move of a transition and one read of the call's record

- Status: Accepted. Amended by [0455](0455-one-instant-dates-the-end-a-transition-answered-for-the-metric-and-for-the-span.md), [0456](0456-the-read-that-describes-an-end-runs-in-a-bounded-unit-the-answer-does-not-wait-for.md), [0458](0458-an-attached-duplicates-admit-span-links-to-the-call-it-joined-from-the-record-the-attach-already-read.md), [0461](0461-a-re-attach-by-call-id-has-its-own-admit-span-a-trace-of-its-own-linked-to-the-call-span-it-joined.md), [0471](0471-the-record-dates-the-queueing-of-an-attempt-and-the-end-of-one-nobody-claimed.md)
- Date: 2026-12-15

## Context

The call and attempt spans are emitted by the node that made the transition that ended them. The move a transition
answers names the op, the pattern, the states and the outcomes, but no span id, no trace context, no start time of
an attempt, no client and no tenant. All of them are in the call record.

## Decision

A transition that made something (never a replay) and ended an attempt or the call is followed by one read of the
call's record, off the path that decides the transition; the spans are built from the move and the record and handed
to the span sink. A record that cannot be read, or whose trace context is unusable, describes nothing and never fails
the transition. An attempt that ended unclaimed (no responder, queue expiry) has a span id in the record but no start
or end time, so it is not described. The end of a call is dated by the finishing node's estimate of Backend time, as
the call duration metric is.

## Consequences

One Backend read per ended call or attempt. A Backend that put the trace context, the span ids and the times in the
move would remove it, at the price of a port change with conformance tests on both adapters; the DEFERRED row names
the unclaimed attempt as the gap that remains.
