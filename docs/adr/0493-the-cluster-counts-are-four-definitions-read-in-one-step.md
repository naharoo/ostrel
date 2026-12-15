# 0493. The cluster counts are four definitions read in one step

- Status: Accepted. Amended by [0508](0508-the-free-credits-of-a-group-are-what-its-registrations-advertised-less-what-claims-have-used-since.md)
- Date: 2026-12-15

## Context

The port needs one read that answers what the four sampled gauges report, from one instant, without a walk of every call that exists.

## Decision

`cluster_counts() -> ClusterCounts` answers four maps; an entry is present only for something that exists.

- `calls_in_flight` by op: the calls admitted and not terminal. A call is in flight from its admission, whether it waits, backs off, is queued or runs, until it is terminal; a call that is stopping stays in flight until its result or the loss of its lease ends it. A Broadcast is one call. A call whose record has expired is not in flight.
- `queue_depth` by op and queue: the invocations dispatched and not yet claimed that the queue holds. The unassigned queue is reported apart (`QueueGroup::Unassigned`, shown as group `*`). An invocation whose queue expiry has come counts until the transition that removes it. A queue that holds none has no entry.
- `registrations` by op and group: the live registrations that serve the op (lease not ended at Backend time, with no sweep needed); a registration that serves several ops counts for each.
- `free_credits` by op and group: the sum of the credits the live registrations of the op in the group last advertised. A group with live registrations has an entry even at zero credits.

Conformance F394 to F400: the empty Backend; a unicast call through admit, dispatch, claim, result, cancel of an unclaimed and of a running call, the deadline and the loss of an attempt lease; the queues through dispatch, claim, cancel, queue expiry and deadline, the unassigned queue apart; registration, renewal, credit changes, deregistration and the passing of a lease with and without a sweep; a Broadcast as one call with one invocation per branch.

## Consequences

Counts that exist only for something that exists make the exposition drop an op or group the moment it has none. The queue depth is a count of what the queue holds, so one that waits only for its reaper is still counted: the gauge never reports less than there is.
