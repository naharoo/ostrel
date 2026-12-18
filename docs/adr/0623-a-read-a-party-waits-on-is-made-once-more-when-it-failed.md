# 0623. A read a party waits on is made once more when it failed

- Status: Accepted. Amends [0552](0552-a-nodes-connection-to-a-replaced-primary-fails-once-per-pool-slot-a-result-reported-into-a-failover-is-delivered-again-at-the-next-heartbeat-and-a-partys-window-is-the-outage.md). Amended by [0781](0781-a-party-may-be-refused-once-for-a-slot-of-the-pool-a-failover-left-dead-and-zero-refusals-is-not-promised.md)
- Date: 2026-12-17

## Context

A party whose read of the Backend failed during a Redis failover was told `INTERNAL`, though the call is intact on the promoted replica.

## Decision

The node repeats **once, in its use cases**, never in an adapter and never in the SDK: the reads of the call, of its result and of its branches behind a status read, an attach and the polls of an attachment are made once more when the first failed, and the second answer is the answer. A read is never made a third time. An admission is not repeated by this rule: the node already repeats an admission the Backend says was not executed, within its budget, and an ambiguous admission stays `BACKEND_AMBIGUOUS` with the call id.

## Consequences

A pool of N slots that all point at the lost primary costs the second read a slot too, so the repeat answers where the pool has already replaced a connection and not for the whole of an outage that outlasts every slot. The failover scenarios of `m6_acceptance`, which need real Sentinels, were not run in this package: the orchestrator's gate runs them, and the row of `DEFERRED.md` stays until they read no `INTERNAL`.
