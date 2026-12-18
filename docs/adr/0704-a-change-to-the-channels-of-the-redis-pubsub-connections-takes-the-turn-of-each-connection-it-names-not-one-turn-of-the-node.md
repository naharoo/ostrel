# 0704. A change to the channels of the Redis pub/sub connections takes the turn of each connection it names, not one turn of the node

- Status: Accepted
- Date: 2026-12-18

## Context

Every party waiting on a call opens a subscription to its call channel. On Redis each subscribe, unsubscribe and reopening of a connection took one `tokio` mutex of the node, so the commands of every subscription queued behind it, which is the suspected cause of the whole call taking about 38 ms p50 at 64 in flight (measured; no per-`subscribe` time was), and with 8 000 held calls 652 channels, because the other watches hit their open bound and their parties polled ([`benchmarks/m7.md`](../benchmarks/m7.md), the call-watch row of the deferred work). The mutex was there so that the channels Redis delivers always are the channels the open subscriptions hold.

## Decision

The turn is per pub/sub connection. A connection owns the channels whose name hashes to it, so that property is a property of each connection. `Turns` holds one turn for each connection; a subscribe or an unsubscribe takes the turns of the connections that own the channels it names, taken in the order of the connections, and a connection that is reopened takes its own alone. Two changes that share no connection are in flight at once; two on one connection take turns; two that name the same connections in other orders cannot wait for each other. The unsubscribe of a dropped subscription decides which of its channels no other subscription holds while it holds the turns of the connections that own them, which every addition of those channels also takes. `a_change_to_...` and its siblings in `turns_test.rs` pin each case: two subscriptions to channels of different connections are in flight at once.

## Consequences

The count of pub/sub connections (`backend.redis.pubsub_connections`) is now also the bound on how many subscriptions can be in flight at once. A change to channels of several connections holds the turn of the first while it waits for the next. What the milestone's benchmark finds of the 8 000-held and 1 001-stream cases is measured there, not here.
