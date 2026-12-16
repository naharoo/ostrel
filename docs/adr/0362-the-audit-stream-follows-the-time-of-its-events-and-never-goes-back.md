# 0362. The Redis audit stream follows the time of its events and never goes back

- Status: Superseded by [0370](0370-the-redis-audit-stream-is-one-stream-appended-with-xadd-and-trimmed-minid-and-an-append-is-not-idempotent-by-id.md)
- Date: 2026-12-14

## Context

A Redis stream refuses an id lower than its last, and the nodes of a cluster date their events by their own reading of Backend time, which two nodes may read a millisecond apart.

## Decision

An event's stream id is the millisecond of its own time, raised to the millisecond of the last id the stream generated when that is later, with the sequence left to Redis. The order of the stream is the order of appending whatever the times say; an event dated before the one before it is listed in the place it was appended. An index of event ids by time makes an event sent again a no-op and is pruned with the stream; it is a sorted set of the audit key, `audit:ids`.

## Consequences

An append never fails on a clock that went back, and a listing is by the order of appending as [0355](0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md) says. The index holds one entry per event for the retention window.
