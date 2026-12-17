# 0624. A result the node asks for again is sent again after a backoff, and not at the next heartbeat

- Status: Accepted. Amends [0552](0552-a-nodes-connection-to-a-replaced-primary-fails-once-per-pool-slot-a-result-reported-into-a-failover-is-delivered-again-at-the-next-heartbeat-and-a-partys-window-is-the-outage.md)
- Date: 2026-12-17

## Context

A result the node refused as retryable (a Backend failing during a failover) was sent again at the Responder's next heartbeat, up to the lease's third.

## Decision

The resend lives in the Responder's SDK, which holds the result until it is acknowledged. A result refused as retryable is sent again after 100 ms, the wait doubling each time the node asks and never passing the interval of the heartbeat the Session was welcomed with; the Session wakes on the earliest backoff and the heartbeat no longer makes a result due. A new Session starts the backoff again. A resend of the stream's appends through another writer is not touched, and the limit of [ADR 0579] stands.

## Consequences

A node that answers retryably for a long outage is asked about once per interval at most.
