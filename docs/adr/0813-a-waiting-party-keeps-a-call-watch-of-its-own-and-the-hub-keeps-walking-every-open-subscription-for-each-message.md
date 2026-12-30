# 0813. A waiting party keeps a call watch of its own, and the hub keeps walking every open subscription for each message

- Status: Accepted. Superseded by [1562](1562-the-notification-hub-keeps-the-subscriptions-of-each-channel-and-hands-a-message-only-to-them.md) where it keeps the hub walking every open subscription
- Date: 2026-12-19

## Context

Every party waiting on a call opens a watch of the call, which on Redis is a pub/sub subscription, and the Redis
adapter's notification hub hands each published message to every open subscription that holds its channel, walking
all of them (`Hub::publish` in `ostrel-backend-redis`). [ADR 0646](0646-a-party-whose-call-is-not-over-is-not-held-for-its-watch-to-open.md)
stopped a party from waiting for its watch to open, and
[ADR 0704](0704-a-change-to-the-channels-of-the-redis-pubsub-connections-takes-the-turn-of-each-connection-it-names-not-one-turn-of-the-node.md)
gave each pub/sub connection a turn of its own instead of one turn of the node. The row of `DEFERRED.md` asked for the
latency of a `subscribe` at 64 calls in flight, with 8 000 calls held and on the one connection that carries 1 001
streams.

What M8 measured ([`benchmarks/m8.md`](../benchmarks/m8.md), "The call watch" and "Held connections"):

- `--only watch`, two series of five runs a side, on the tree before the fix of
  [ADR 0827](0827-a-seat-claims-only-with-a-credit-it-took-from-its-registration-and-a-claim-in-flight-holds-the-credits-it-asked-for.md):
  delivery to 1 000 parties, p50, 95.8 and 103.2 ms before M8 against 73.2 and 74.1 ms after, a result; to 100
  parties 14.1 and 12.3 against 10.9 and 10.3 ms; the open of the watch within noise (1 000 parties: 74.4 and
  66.4 ms before, 68.5 and 63.1 after).
- `--only connections --connections 8000` on the shipped code (`a369bc67`): 8 000 held in three runs of three, the
  last result 3.8, 3.5 and 3.6 s after the release, with 812 to 854 pub/sub channels.

Not measured: the time of one `subscribe` at 64 in flight, with 8 000 held, or on the connection of 1 001 streams.

## Decision

- A party keeps a call watch of its own, and the hub keeps handing each message to the open subscriptions by walking
  them all. No index of the subscriptions by channel is built: the measurements above give delivery to 1 000 parties
  in about 73 ms and the release of 8 000 held calls in under 4 s, and none of them shows which share of either the
  walk is, so nothing measured says what an index would save.
- The three latencies the row asked for are not taken. A party no longer waits for its subscription (ADR 0646), so the
  time of a `subscribe` reaches a call only through the delivery and the release measured above.
- The row of `DEFERRED.md` is deleted. A measurement that shows the walk as a share of delivery or of a release is
  what would reopen it, by a new ADR.

## Consequences

The cost of a message on a node grows with the subscriptions the node holds open. `--only watch` and
`--only connections` are the benchmarks that would show a regression.
