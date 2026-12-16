# 0506. A node is alive while its lease has not ended at the Backend time of the read, and has lapsed from the instant it has

- Status: Accepted
- Date: 2026-12-15

## Context

The nodes list is to show a node's health. The Backend holds no health; it holds a lease, and the reader decides what a lease means.

## Decision

The nodes read answers the page with the Backend time it was listed at (`NodesAt`); the Admin API derives `health` from each record: `alive` while `lease_ends_at` is later than that time, `lapsed` when it is equal or earlier, and no health for a record that names no end of lease. A node's `connections` and `sessions` are shown when it published them and left out of the item when it did not, never as zero; `leaseEndsAtUnixUs` is shown with them. A record read from an older node has none of these members and shows as before.

A draining node is not distinguished: the record has no draining member, so a node that drains keeps renewing its lease and shows `alive` until it leaves, when it is no longer listed. Publishing a draining state would be a further optional member of the record and is not built.

## Consequences

An operator reads liveness from the Backend's own clock and not from the clock of the node that answers. A node that is listed is alive but for the instant between the two reads; a node that is gone is absent, not `lapsed`.
