# 0455. One instant dates the end a transition answered, for the metric and for the span

- Status: Accepted. Amends [0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md)
- Date: 2026-12-15

## Context

The metered Backend described the spans of an end by reading the call's record, and only afterwards dated the metric, so
a call's duration and an attempt's end were one Backend read later than the answer, and the span and the metric dated
one end with two estimates. §28.3 ends a call's duration when the node read the answer of the transition that finished
it.

## Decision

The node reads Backend time once, when it has the answer of a transition and before any read of a record, and that
instant dates the call span's end, the call duration, the attempt ends and the retry and redelivery counts alike. A test
holds the record read open while Backend time moves and asserts that neither the metric nor the span grows by the hold.

## Consequences

Whatever the span read costs, it never changes a measured duration.
