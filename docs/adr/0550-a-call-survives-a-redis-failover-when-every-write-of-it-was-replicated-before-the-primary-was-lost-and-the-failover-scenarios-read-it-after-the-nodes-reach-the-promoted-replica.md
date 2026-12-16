# 0550. A call survives a Redis failover when every write of it was replicated before the primary was lost, and the failover scenarios read it after the nodes reach the promoted replica

- Status: Accepted. Amended by [0552](0552-a-nodes-connection-to-a-replaced-primary-fails-once-per-pool-slot-a-result-reported-into-a-failover-is-delivered-again-at-the-next-heartbeat-and-a-partys-window-is-the-outage.md), [0553](0553-a-redis-command-that-gave-up-waiting-replaces-its-connection-and-a-pub-sub-connection-that-stops-answering-is-reopened-so-a-node-leaves-a-primary-that-went-silent.md), [0555](0555-a-call-whose-writes-were-replicated-in-part-is-the-call-as-the-promoted-primary-has-it.md)
- Date: 2026-12-16

## Context

Acceptance clause 7 says a failover loses no call that the failure table of clustering says survives, and that table names only
what may be lost. Redis replication is asynchronous, so what survives has to be stated. `WAIT` alone cannot make it a condition:
a connection that wrote nothing is answered with every replica that is connected, whatever it has received.

When the first draft of the scenarios held a caller's stream open through the failover, the caller was told `INTERNAL` with
`executed: UNKNOWN`, and a `GetCall` made right after the nodes were pointed at the replica was answered `INTERNAL` where the
call exists. The nodes' logs say why: a node's command connections to the lost primary are dead, the first command on each
of them fails with "backend operation outcome unknown" (the pool replaces a connection after the command that found it dead,
`CommandPool::connection`), and a party whose read of the Backend fails is told `INTERNAL` (`CallRefused::Backend`), which the
SDK does not retry. How many commands fail is the node's `backend.redis.pool_size` (16 by default), and which ones depends on
what runs on the node at that moment, so a caller's read can be any of them.

## Decision

**A call survives a failover if every write of it was replicated before the primary was lost.** The scenario makes that a
condition: it writes a marker and sends `WAIT 1` on one connection after the call is claimed, so the marker, and by the order of
the replication stream every write before it, has reached the replica. A second scenario shows the loss: the replica's link is
cut, by a condition read from both servers, before the call is admitted; after the failover the call is unknown, `GetCall`
answers `NOT_FOUND` (`unknown call`) from every node and an attach is answered `REJECTED / NOT_FOUND`, `executed: NO`.

Both scenarios run the nodes on one command connection each, detach the caller before the primary is lost, and read the call
only after each node has answered about it with something other than `INTERNAL`: a bounded condition that says the node has
left the dead connection and reads from the promoted replica. No scenario retries a read to pass; the condition names what it
waits for and one connection makes it a single event per node.

§22.6 gains the first sentence, as `[SD]` after the maintainer's table.

## Consequences

The scenarios prove what survives: the record, the claim, the attempt and the result of a replicated call, completed once through
the promoted replica, and a call admitted after the failover. They do not prove that a caller attached *during* the failover is
told the truth: that caller can be told `INTERNAL` for a call that survives, and has to ask again by its call id. That is a
finding about the node, with a row in `docs/DEFERRED.md`; closing it is a decision (whether a read that fails on a connection the
node has not yet replaced is repeated, by whom, and what a party is told when it still fails), not a small fix.

## Alternatives considered

- Holding the caller's stream open through the failover and asserting its result: fails on today's node, intermittently by which
  command meets a dead connection first; not a test to bend.
- Replacing every pooled connection when one fails: shortens the window, does not close it, and changes the Backend adapter's
  reconnect behaviour, which the milestone does not ask for.
- A read retried by the test until it passes: a retry, which hides the window instead of naming it.
