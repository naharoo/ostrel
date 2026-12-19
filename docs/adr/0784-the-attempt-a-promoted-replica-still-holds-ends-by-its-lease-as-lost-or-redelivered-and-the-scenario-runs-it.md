# 0784. The attempt a promoted replica still holds ends by its lease, as lost or redelivered, and the scenario runs it

- Status: Accepted. Amends [0555](0555-a-call-whose-writes-were-replicated-in-part-is-the-call-as-the-promoted-primary-has-it.md)
- Date: 2026-12-18

## Context

[ADR 0555](0555-a-call-whose-writes-were-replicated-in-part-is-the-call-as-the-promoted-primary-has-it.md) decides that a call whose result the replica never got is the running call the promoted primary holds, and that its attempt ends as the failure table says of a lost attempt. It said that no scenario runs the case. `m8_failover` runs it on real Redis containers, with the replica cluster on the manual clock.

## Decision

The decision of 0555 stands and is now shown end to end. After the failover the cluster's clock moves past the lease of the attempt: on an op that does not retry the call ends `RESPONDER_LOST` with `executed: UNKNOWN` after one attempt on every node, and the handler is not started again; on an op that retries a lost attempt the call is redelivered, the handler is started a second time and the second attempt answers. A caller that was told the result before the failover is told a result the call no longer holds: the record of the call says `RESPONDER_LOST` or holds a second execution.

## Consequences

The sentence of [ADR 0555](0555-a-call-whose-writes-were-replicated-in-part-is-the-call-as-the-promoted-primary-has-it.md) that "no scenario runs the in-between case" is no longer true, and the guide says what the scenarios show.
