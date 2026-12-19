# 0646. A party whose call is not over is not held for its watch to open

- Status: Accepted. Amended by [0816](0816-the-wait-loop-of-a-party-begins-at-its-first-read-and-the-change-stays-though-no-benchmark-shows-its-gain.md)
- Date: 2026-12-18

## Context

A party that waits on a call opens a watch of it (a pub/sub subscription on Redis) before its first read, so that a
change between the read and the subscription cannot be missed. The first read already ran beside the opening,
bounded by `CallWatch::OPEN_BOUND`, so an answer that was there was never delayed. But the wait loop began only
once the opening had ended, so a call that was not yet over at its first read and ended before the subscription
did was told after it. On Redis at 64 calls in flight the subscription takes 37 ms of a call's 43 ms.

## Decision

- The conversation's wait loop begins when the first read has answered. A watch that is ready at once is taken
  first (the select is biased towards the opening), so a watch that opens immediately behaves as before. A watch
  still opening is polled by the loop itself, and when it ends the party reads the call again, which is the read
  that closes the window between the first read and the open watch.
- Until the watch is open the party is read at the poll its first read asked for, as a party whose watch never
  opened is, and the first read is not repeated before the watch is open: the read that follows the opening is
  the one that closes the window.
- When the watch opens, the party's call stream is forwarded as well as the call read: an item the Responder wrote
  before the subscription was open woke nobody, and on a clock nobody moves its poll never comes.
- The mark the node keeps for a party with a live subscription is taken when the watch opens, as before.

## Consequences

- Measured on Redis, before and after on the same tip, three alternating series of five runs each on a quiet
  machine (`docs/benchmarks/m7.md`): **no difference shown**, at one call in flight or at 64, in p50 or in calls a
  second (1 in flight 1.408 to 1.614 ms before and 1.399 to 1.565 after; 64 in flight 37.641 to 41.987 before and
  37.649 to 40.176 after). The first measurement recorded here, a 7 % lower p50 at one call in flight, was a
  comparison of two days of a busy machine with a loop that made three reads, and a 9.4 % loss at 64 in flight was
  read past in the same table; neither stands under one standard for gains and losses. The change is not supported
  by a measured gain: it removes a wait the code shows and no run here can see. Keeping it, or reverting it, is the
  maintainer's decision.
- A call that ends before its subscription does costs one subscription the party no longer waits for, which is
  dropped with the party.
