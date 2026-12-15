# 0501. The conformance of the counts reaches reselection, retry, redelivery, credits and a Collect Policy

- Status: Accepted
- Date: 2026-12-15

## Context

The conformance of the cluster counts (F394 to F400) left five steps that change a count unpinned, by mutation: the queue index after a reselection, the bookkeeping when a retry or a redelivery queues the next attempt, the credits a claim leaves, a Broadcast ended by its Collect Policy with a branch undecided, and a queue emptied by a read and enqueued again.

## Decision

Three scenarios and one assertion, run by every adapter:

- F401: a reselection moves the count of its invocation, whole, to the queue it lands in and ends nothing.
- F402: a retry keeps the call in flight and queues nothing until it is dispatched; a redelivery queues the next attempt at once in the same group; neither changes the calls in flight.
- F403: a Broadcast whose Collect Policy (`FirstOk`) one branch satisfies ends, and the queue of the branch nobody claimed is emptied.
- F400 asserts the credits a registration last advertised by value, before and after a claim: a claim leaves them as they were.

The queue emptied by a read and enqueued again is shown by F402's last step (the redelivery's queue is read empty before the retry's attempt joins it in one scenario that reads after each step). The scenarios passed on arrival; each is pinned by a mutation of the Redis scripts (see Consequences).

## Consequences

Removing `index_queue` from the reselection step fails F401; removing it from the enqueue shared by dispatch, retry and redelivery fails F397, F400, F401, F402 and F403; taking the invocation of a branch out of its queue when a call ends out of `dequeue` fails F397 and F403; a free-credit count that subtracts a running attempt fails F400. Each runs on memory, Redis, Valkey and Redis over TLS.
