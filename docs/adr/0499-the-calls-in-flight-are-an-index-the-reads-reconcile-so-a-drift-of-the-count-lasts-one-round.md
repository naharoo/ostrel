# 0499. The calls in flight are an index the reads reconcile, so a drift of the count lasts one round

- Status: Accepted. Amends [0494](0494-the-memory-adapter-counts-by-a-walk-and-redis-by-a-counter-and-two-indexes-never-a-scan-of-every-call.md)
- Date: 2026-12-15

## Context

[0494](0494-the-memory-adapter-counts-by-a-walk-and-redis-by-a-counter-and-two-indexes-never-a-scan-of-every-call.md) kept the calls in flight of the Redis adapter as a counter (`count:in_flight`, op to count) moved by `admit` and by the one step that ends a call. It said that during a rolling upgrade the gauges are "low, never high". That is not so: a call admitted by a node that maintains the counter and ended by a node that does not leaves its +1 for good, because a field is deleted only when it reaches zero; and calls active when the counter first appears take 1 each from the count of calls admitted later, which a busy op never repairs. A counter that can be wrong for good is the stale gauge the milestone rejects.

No index the Backend already keeps holds exactly the non-terminal calls by op (`calls:active` holds them, but not by op; `calls:waiting:{op}` holds the calls someone waits on).

0494 also said the `ZADD NX` on `calls:active` is "so a replay adds nothing". No replay reaches it: an existing, unexpired record answers `exists` first, and an expired record was completed, so its end already removed it from `calls:active`. The guard matters only for an active entry that has no record.

## Decision

The counter is deleted. The calls in flight are a sorted set `calls:by_op` whose members are `{op}\x1f{call_id}`, all with score 0:

- `admit` adds the member in the script that adds the call to `calls:active`; the one step that ends a call removes it, in the script that removes the call from `calls:active`. No step costs more than the counter did.
- The count of an op is `ZLEXCOUNT` of the range of its prefix; the ops are found by hopping with `ZRANGEBYLEX ... LIMIT 0 1` past each prefix. Cost of the read: two commands per op with a call in flight, never a walk of calls, and no index of ops to prune.
- Every `cluster_counts` read first reconciles the index with `calls:active`, a fixed batch of 100 each way, each pass resuming from a cursor kept in the hash `reconcile:in_flight`:
  - **stale members**: `ZRANGEBYLEX` after the last member checked (`stale_after`); a member whose call is not in `calls:active` is removed (`ZSCORE`, then `ZREM`, in the one script, so no call that is admitted meanwhile is dropped: `admit` indexes in the script that makes it active);
  - **missing members**: `ZSCAN` of `calls:active` from `missing_cursor`; a call with a record gets its member added (`ZADD NX`), one without a record gets none.
  A pass that reaches the end of its structure starts again from the beginning.
- Each check and each repair is made in the script that reads the fact it acts on, so concurrent admits and ends cannot make it wrong; nothing is replaced wholesale, so there is no swap to keep exact.

Bound: with the nodes of one version, the index is exact at every read (the same scripts that change `calls:active` change it). A drift planted by anything else (a node of an older layout, a failover that lost one write) is gone after `ceil(max(members, active calls) / 100)` reads of the holder, which is that many sample intervals (5 s each). `ZSCAN` returns about the batch and may return more or fewer; the claim is an eventual one within that order, and the adapter test reads until exact within a generous limit.

The layout version stays 2. A node of an older release neither maintains nor reads `calls:by_op`: calls it admits are missing from the index and calls it ends stay in it, so a mixed cluster reads low for the former and high for the latter, for at most the bound above after the last such call, and exactly once every node is of this release (or once the older ones are gone, with the reads running at the holder).

The `NX` on both `ZADD`s stays, with its true reason: an active entry or member that exists is not touched.

Mutation: removing the `ZREM` of stale members fails the stale-member tests; not storing either cursor fails the resume test and the missing-members bound.

## Consequences

The in-flight gauge heals by itself. Every `cluster_counts` read writes to Redis (it already pruned members and queues), at most 100 `ZSCORE`s, 100 `HGET`s and their repairs on top. The read replica remark of the Redis adapter's cost note applies.
