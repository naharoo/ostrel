# 0518. A heartbeat step the Backend has not answered when the next heartbeat is due is given up, and the stalled renewals of the completeness scenario were responders the harness had killed

- Status: Accepted. Amended by [0558](0558-a-heartbeat-step-asks-the-renewal-of-the-leases-and-the-pass-of-the-attempts-at-once-each-kept-or-given-up-on-its-own-and-config-check-warns-of-a-heartbeat-interval-not-above-the-redis-command-timeout.md)
- Date: 2026-12-15

## Context

In one saved run of the completeness scenario, the registrations of two real-time responders stopped being renewed and expired together one lease later, while the free-credit gauge of each stayed at its capacity less its claims. The responders were taken for alive. A Session had one heartbeat step at a time, with no bound on its Backend calls, so one call that is never answered would have held every later heartbeat of the Session behind it for good: the SDK does not end a Session until a whole lease of silence.

## Decision

A run with the scenario's old order, instrumented (the `renew` count and error count of each node, the lease, credits of each registration, and a line for every heartbeat frame a Session read, began and finished), settled the observation: nodes 0 and 1 read no heartbeat frame at all after the scenario's helper functions returned. The responders of the announcers and of the standby warehouse were values local to those functions, and the harness kills a responder process when its handle is dropped. Both nodes were healthy and nothing was refused. With the two handles kept alive the same run renewed on all three nodes, the lease of every registration moved with the clock, and the gauge returned to the capacity. The stalled renewals were the harness's, not a delivery defect. A test that holds the live case open passes on arrival (a responder that served a call and stays up keeps its registration and all its credits across two leases of moved clock).

The code the finding suspected is as it read, though, so it is fixed at its cause: the heartbeat step races a wait of its own, one heartbeat interval long on the node's clock, handed to the gateway as `Waits::heartbeat_deadline` and announced as an instance named by the Session (`session-heartbeat-deadline`). At the deadline the step ends with both answers lost: no lease is told gone, the reports of the pass are kept to go again with their ids, no acknowledgement is written, and the next heartbeat renews. An answer the step already holds when the deadline comes is the step's answer. The interval is the right bound because the next heartbeat is due then, and the configuration keeps it to a third of the lease at most.

## Consequences

One unanswered Backend call costs a Session one heartbeat, not its registrations. A Backend that answers more slowly than the heartbeat interval gets no acknowledgements for its heartbeats, but the lease it applied still stands. A call dropped part-way is harmless: renewals and progress reports are idempotent. The nodes of a cluster on a manual clock announce one more kind of wait. Master has the unbounded step.
