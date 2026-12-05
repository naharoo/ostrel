# 0090. A draining node keeps its housekeeping until its connections are gone

- Status: Accepted
- Date: 2026-12-05

## Context

The shutdown order of [§6.5](../spec/06-deployment-runtime.md) waits for the open connections, then stops the reapers and deregisters the node. A node's housekeeping (its reapers, sweepers, Backend probe and the heartbeat of its lease) cannot run in tasks of its own, because the reapers borrow a jitter and a draw that are not `Sync`; the loops interleave on the node's own task instead.

That task polled the loops only until shutdown fired. During the wait for connections, which lasts up to `node.drain_timeout` (30 s by default), nothing renewed the lease, and a lease lasts 15 s. On a cluster of more than one node a drain that outlived the lease let the other nodes' reapers treat a node that was still serving as dead and reap its sessions and attempts as `RESPONDER_LOST`. The loops observed their stop only after the lease was given up, and the drain recorded that housekeeping had stopped by joining a switch that held no tasks. After the drain the node waited a second `node.drain_timeout` for the loops, so a stuck drain could take twice the time the deployment sizes `terminationGracePeriodSeconds` for.

## Decision

- The drain polls the housekeeping loops itself. Whoever holds them polls them: the node's run until shutdown, its drain from then on, so the loops never stop being polled between the two.
- The drain takes the steps in the order of the spec: not ready, no new connections, call streams moved, the wait for connections with the housekeeping running, then the housekeeping stopped, and only then the lease given up.
- `StoppedHousekeeping` is recorded after the loops ended. Loops that were still running when the budget ended are dropped and recorded as `AbandonedHousekeeping`; the lease is given up all the same, because a node that leaves the cluster promptly never weakens a guarantee, and a reaper dropped mid-call is a Backend call like any other that did not finish.
- The connections and the housekeeping share one `node.drain_timeout`, counted from the start of the drain. The wait for the loops after the drain is gone, so a node never takes more than one `node.drain_timeout` to leave, which is what `terminationGracePeriodSeconds ≥ drain_timeout + 5 s` assumes.
- The drain tests build the topology `run` creates: the real housekeeping loops, a connection that does not close, and a clock that advances with paused time. A test fails if the lease is missing from the cluster at any point of the drain.

## Consequences

- A drain that waits for connections the whole `node.drain_timeout` leaves no time for the loops to stop, and the loops are dropped where they stand. A node whose connections close in time stops its loops with the whole of the rest of the budget.
- The loops stay on the node's task, so a loop that blocks stalls the others during the drain as it does while serving. The row about one task per reaper and sweeper kind in `DEFERRED.md` still stands.
