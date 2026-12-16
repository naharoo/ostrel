# 0505. A node publishes its connections and Sessions with every renewal of its lease, and the node record answers them with the end of the lease

- Status: Accepted
- Date: 2026-12-15

## Context

`GET /nodes` showed what the Backend holds of a node: its id, version and start. A node counts its connections (on every Listener and the control port) and its Responder Sessions in gauges of its own registry, but the Backend did not hold them, so the list could neither say whether a node is alive nor how loaded it is. The Backend lists only the nodes whose lease has not ended (F9: a node whose lease ends now is absent without a sweep).

## Decision

`NodeInfo`, which a heartbeat carries and `nodes()` answers, gains two optional members. `counts: Option<NodeCounts>` is what the node published with the renewal: `connections` in all and `sessions`, each a count of zero or more; a renewal replaces the counts of the one before, and a renewal that carries none leaves none, never the counts of the renewal before. `lease_ends_at: Option<Ts>` is the Backend time at which the lease ends, which the Backend computes from the ttl and answers (a heartbeat does not carry it and the Backend ignores it).

Redis writes `connections` and `sessions` into the node hash, deletes them in a renewal that carries none, and the `nodes` script answers them with the score the node has in the lease index; the memory adapter stores the record and answers it with the lease's end. Both are additions: a record written without them reads as none, and the layout version stays.

`NodeLease` publishes what a source of counts answers at each renewal (`with_counts`); the `ostrel` binary binds the source to the node's gauges, the connections being the sum over every Listener and the control port (`Metrics::open_connections`). No metric changes.

The existing node scenarios (F9, F108, F62) are about membership, not about the end of a lease: they compare the list without it, and F405 pins the end.

## Consequences

The counts are as old as the last renewal (at most one renewal interval, 5 s). A node that cannot renew shows its last counts until its lease ends and it is no longer listed. The list does not show a node whose lease has ended, so `lapsed` ([0506](0506-a-node-is-alive-while-its-lease-has-not-ended-at-the-backend-time-of-the-read-and-has-lapsed-from-the-instant-it-has.md)) is only seen for a lease that ended between the Backend's listing and its clock being read.
