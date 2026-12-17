# 0552. A node's connection to a replaced primary fails once per pool slot, a result reported into a failover is delivered again at the next heartbeat, and a party's window is the outage

- Status: Accepted. Amends [0550](0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md). Amended by [0623](0623-a-read-a-party-waits-on-is-made-once-more-when-it-failed.md), [0624](0624-a-result-the-node-asks-for-again-is-sent-again-after-a-backoff-and-not-at-the-next-heartbeat.md)
- Date: 2026-12-16

## Context

[ADR 0550](0550-a-call-survives-a-redis-failover-when-every-write-of-it-was-replicated-before-the-primary-was-lost-and-the-failover-scenarios-read-it-after-the-nodes-reach-the-promoted-replica.md)
found a party told `INTERNAL` after a failover and left open how many commands fail, who sees it, and whether a Responder's
result that meets a dead connection is delivered again or lost. Measured behind real Sentinels
([ADR 0551](0551-the-sentinel-failover-scenarios-run-three-real-sentinels-over-a-primary-and-a-replica-at-quorum-2-down-after-1000-ms-and-failover-timeout-3000-ms-wait-on-every-sentinel-naming-the-replica-and-leave-the-finding-of-it-to-the-nodes.md)),
pool size 3, two nodes:

- **One failure replaces one slot.** `PooledConnection::query` discards only the slot whose connection failed, and each command
  takes the next slot, so after a failover at most `backend.redis.pool_size` commands of a node fail: one per slot, whoever sends
  them. A failure does not replace the others.
- **The window is the outage, not the replacement.** With the primary killed, the first probe of each kind per node was
  refused: `GetCall` `INTERNAL`; `Attach` `INTERNAL`, `executed: UNKNOWN`; `Invoke` `INTERNAL`, `executed: UNKNOWN`
  (`the backend did not confirm the admission; attach with the call id`) on one node and `UNAVAILABLE`, `executed: NO`
  (`the backend is unavailable`) on the other. Every later probe, in the outage and after the Sentinels named the new primary,
  was answered. The nodes counted 33 and 42 Backend errors over the run, nearly all from their own loops while the outage lasted.
- **A failover of a live primary** (`SENTINEL FAILOVER`; the Sentinels close the old primary's connections as they reconfigure it)
  showed no refusal to any party in three runs of each kind, because the nodes' own loops (every 250 ms and up) replace the dead
  slots first. The window ADR 0550 saw, a party refused on a connection that is dead but not yet replaced, needs the
  connections to die and the party to be the first on them, which the relay scenarios of ADR 0549 arrange and a Sentinel
  failover does not.
- **A Responder's result is not lost.** A result reported while the primary is lost fails as "outcome unknown"
  (`ResultRefused::Backend`, retryable), the node answers `ResultAck::DELIVER_AGAIN`, and the SDK delivers it again at its next
  Session heartbeat (`Attempts::retry_due`, from `Session::beat`). The scenario shows the result recorded once, the caller
  attached by call id told the invoice, the handler started once. **The delay is up to `responders.heartbeat_interval`**:
  the scenario sets it to 1 s, the harness's default is 5 minutes, which is why a first run of the scenario with the default
  found the call unfinished after 30 s.

## Decision

The scenarios assert what holds in every timing: at most `pool_size` refusals to a party of a node after a failover and none
once `2 * pool_size` probes were answered (a mutation that stops replacing a dead slot fails the `Invoke` and `GetCall` ones); a
Responder's result reported into a failover is refused, delivered again and recorded once (a mutation that drops the redelivery
fails it). Nothing is fixed: how long a party is told `INTERNAL` is the outage, and repeating a read or an admission is the
decision ADR 0550 left to the maintainer.

## Consequences

A result delivered again waits for a heartbeat, so a call ends up to `heartbeat_interval` after the failover completes; the
call's own deadline keeps running. A result report that meets the outage after the Responder's Session ended is not covered:
the SDK's resume sends every result not accepted again (`Attempts::resend_all`), which no scenario here runs.

## Alternatives considered

- Asserting the measured counts (33 and 42, or zero after the failover): they are timings of the nodes' loops.
- A deliver-again at once instead of at the heartbeat: a change of the SDK, not asked for.
