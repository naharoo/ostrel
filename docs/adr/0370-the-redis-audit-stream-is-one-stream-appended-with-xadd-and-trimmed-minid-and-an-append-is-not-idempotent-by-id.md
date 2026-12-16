# 0370. The Redis audit stream is one stream appended with XADD * and trimmed MINID ~, and an append is not idempotent by id

- Status: Accepted. Amends [0355](0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md). Supersedes [0362](0362-the-audit-stream-follows-the-time-of-its-events-and-never-goes-back.md). Amended by [0396](0396-the-two-audit-adapters-trim-to-the-future-bound-and-count-a-bounded-page-by-append-time.md)
- Date: 2026-12-14
- Relation: Amends [0355](0355-an-audit-listing-is-newest-appended-first-and-pages-by-a-position-cursor.md) and supersedes [0362](0362-the-audit-stream-follows-the-time-of-its-events-and-never-goes-back.md)

## Context

The `P audit` row of the Redis spec reads: one stream, `XADD *`, trimmed `MINID ~`. Stage 1 replaced it with event-time ids, a second key (`audit:ids`) and an exact trim, to make an append idempotent by event id. Nothing sends an audit append again: a failed append is reported on the log and never retried, so the idempotence bought nothing and cost a key, a raised id that stalled both trims behind a future-dated event, and a disagreement between the adapters about an id whose event had expired.

## Decision

The row is back to its text: one stream, entries added with `XADD *`, so ids are the Backend's time at the append and never go back. An entry holds the encoded event (`p`), its action (`a`) and its own time in microseconds (`t`). The second key and the raised ids are gone. **An append is not idempotent by id**: an event appended twice is kept twice, in append order; the id stays the identity of the record and is unique by construction (a UUID version 7). F366, which asserted the idempotence, is retired with the rule, and the memory adapter follows the same rule so that the two agree.

The order is append order. Retention and `since` are by the event's own time, which a listing reads from `t` and hides on read as [0356](0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md) says. An append trims `MINID ~` the millisecond of `now - audit.retention`, which can only delete an entry whose own time is past retention (its id is not before its event's millisecond), and deletes from the head, by the entries' own time, up to a budget of entries, so that what retention has ended does not wait for a sweep. The `Audit` sweep stays as it is.

A cursor is a stream id and follows the stream. After a failover to a primary that lost the tail of the stream, new entries reuse ids below an old cursor, so the next page of a listing that began before the failover can contain entries appended after its first page; the listing is for an operator reading the log, and the page is never wrong about what an entry holds. This is the failover caveat of the Redis Backend in general.

## Consequences

One key fewer, and no stalled trim. An operator who wants "this event once" gets it from the id, which is never reused. The cost is that a duplicate append (none exists today) would show twice.
