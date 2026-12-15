# 0479. An attempt that ended unclaimed carries the group of its queue

- Status: Accepted. Amends [0472](0472-a-call-that-ends-describes-each-attempt-that-ended-unclaimed.md)
- Date: 2026-12-15

## Context

[0472](0472-a-call-that-ends-describes-each-attempt-that-ended-unclaimed.md) left the span of an attempt that ended
unclaimed without `ostrel.group`, because the record kept no group for it. These spans are the ones that show a group
with no Responder (`NO_RESPONDERS`, `OVERLOADED` after a queue expiry), so the group is their most useful attribute,
and the transition that writes the end already holds it.

## Decision

- `UnclaimedEnd` gains `group`: the group whose queue held the invocation, none for the op's unassigned queue. Memory
  takes it from the queue place it removes the invocation from; Redis writes it into the same `dse:` JSON from the
  group the call hash holds, nothing more to read.
- Redis answers it after the outcome in the row of the call, empty for none. The member is optional in the JSON, so an
  older reader ignores it and the layout version does not move.
- The span of an unclaimed attempt carries `ostrel.group` from it (a Broadcast branch keeps its own name, which is the
  same group). The unassigned queue honestly has none.
- The conformance case F386 pins the group of each end, and none for the unassigned queue, on both adapters.

## Consequences

- The limit of 0472 that no group is shown for a unicast unclaimed attempt is closed; nothing is left for
  `DEFERRED.md`.
