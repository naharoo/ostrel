# 0121. A node's local quota bookkeeping is bounded work beside an admission, and a call's timeout is whole milliseconds

- Status: Accepted. Amends [0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md) in how a node's local quota bookkeeping is bounded
- Date: 2026-12-06

## Context

The slots a node holds for a local concurrency quota ([ADR 0117](0117-quotas-are-the-clusters-and-the-ops-own-held-exactly-by-the-backend-or-for-their-share-by-each-node.md)) are given back when their call is found ended. Two reads did that inside whichever admission came first: a sweep once per ten seconds that read the first 1,024 settled holders in a fixed order, so ended calls behind 1,024 long-running ones were never found, and a prune of the holders of a quota whose slots were all taken, which read every one of them, up to the limit. Both were awaited before the caller's own admission. Two admissions of one call id (a resend while the first was still in flight) shared one flag, so the first to be dropped cleared it for the second.

A caller's timeout kept its fraction of a millisecond in the deadline while the policy snapshot, the wait for a responder and the reapers count whole milliseconds, so a timeout under a millisecond gave `timeout_ms = 0` and a deadline that was not the snapshot's timeout after the admission.

## Decision

**The sweep resumes where it stopped, drops as it reads and runs beside the admission.** A sweep reads at most 1,024 settled holders, from the one after the last it read and wrapping once, so every holder is read within `ceil(holders / 1,024)` sweeps. A slot is dropped the moment its call is read ended and the cursor moves after every read, so a sweep that is abandoned keeps what it did. The sweep is polled beside the Backend's admission and abandoned when the answer comes: it never delays a caller. An abandoned sweep is not a finished one: the batch keeps the reads it has left, the next admission goes on with it at once, and only a batch that has read its 1,024 holders, or the whole ledger, is followed by the ten seconds before the next, counted from the end of that batch. Reads that each take a round trip, against a Backend that answers an admission as fast as a read, therefore still cover every holder within the admissions it takes, and not one or two holders every ten seconds.

**The prune is bounded and resumes.** An admission whose quota has every slot taken reads at most sixteen of its holders, from the one after the last the previous prune of that quota read, and decides on what it found. The price is that a caller can be throttled while ended calls hold slots the next admission would have found; a throttle is an answer the caller retries, the quota is never exceeded, and no caller waits for a long read. Local mode is approximate by definition.

**Admissions of one call id are counted.** `in_flight` is a count: what a call took is settled by its deadline only when no admission of it is in flight.

**A call's timeout is whole milliseconds.** The caller's timeout is rounded down to a millisecond and capped by the policy; the deadline is that many milliseconds after the admission, which is the snapshot's `timeout_ms`. A caller timeout under a millisecond is refused as `INVALID_ARGUMENT` (`TimeoutUnderAMillisecond`) rather than floored to one, so a call never lives longer than the caller asked for.

## Consequences

- A node with thousands of settled slots pays at most a constant number of reads per admission and per interval.
- A very large local limit whose slots are all taken, with ended calls behind running ones, throttles up to `limit / 16` admissions before they are found.
- A timeout of 999 µs that was admitted with a zero timeout is now refused, and 1.5 ms is 1 ms.
- The attach path's own timeout is the attachment's wait, not the call's, and keeps its fraction.
