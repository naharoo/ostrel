# 0502. The cost of the Redis read is one hash read per registration and op, it writes, and the node label is the code's choice

- Status: Accepted. Amends [0494](0494-the-memory-adapter-counts-by-a-walk-and-redis-by-a-counter-and-two-indexes-never-a-scan-of-every-call.md), [0495](0495-the-four-sampled-gauges-live-in-a-registry-of-their-own-with-no-node-label-and-a-node-that-does-not-hold-the-lease-exposes-none-of-them.md)
- Date: 2026-12-15

## Context

[0494](0494-the-memory-adapter-counts-by-a-walk-and-redis-by-a-counter-and-two-indexes-never-a-scan-of-every-call.md) says the Redis read "reads each live registration once" and that its cost is bounded by the responders connected. The script reads the hash of a registration once per op it serves: R live registrations of O ops each cost R times O `HMGET`s, one `ZREMRANGEBYSCORE` per indexed op and one `ZCARD` per indexed queue, in one script while Redis serves nothing else: 2 000 registrations of 30 ops are 60 000 commands every five seconds, tens of milliseconds. The read also writes: it prunes `members:{op}` as `members` does, removes empty queues and ops from both indexes, and since [0499](0499-the-calls-in-flight-are-an-index-the-reads-reconcile-so-a-drift-of-the-count-lasts-one-round.md) repairs `calls:by_op` a batch at a time. So it is not a read of a replica.

[0495](0495-the-four-sampled-gauges-live-in-a-registry-of-their-own-with-no-node-label-and-a-node-that-does-not-hold-the-lease-exposes-none-of-them.md) says the table of metrics "says every metric carries the `node` label as a constant of the registry". It does not: it lists the labels `op`, `group`, `exchange_pattern`, `outcome` and `node` as the call metrics' subset "as listed", and the four sampled gauges list none of `node`. That the other metrics carry it as a constant of their registry is the code's choice, and the four gauges leaving it off departs from no sentence.

## Decision

The statements above replace those two sentences. The cost is accepted as it is: a per-registration read through `regs:membership` (which maps a registration to its group and ops) would cut it to R and is left for a measurement that shows the read matters, not built now. The port's documentation (`Backend::cluster_counts`) says what the adapters promise: an adapter that keeps calls outside the process never walks every call per read, one that keeps them in the process may walk what it stores, and a read may repair the adapter's bookkeeping.

The free credits of a group are what its registrations last advertised, at their last renewal, as §11 defines `members(op)`; they lag a claim by up to one renewal interval. The queue depth counts invocations whose queue expiry has passed and no reaper has yet taken, in both adapters, so it over-reports and never under-reports.

## Consequences

An operator sizing Redis reads 60 000 commands for 2 000 registrations of 30 ops once per sample interval, and the node that holds the sampler lease is the one that pays.
