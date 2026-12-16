# 0507. The sampler's deadline is a wait of its own that runs through every wait, and a turn the Backend does not answer by the deadline of its ask is dropped

- Status: Accepted. Amends [0500](0500-a-holder-shows-its-reading-for-ten-seconds-after-it-asked-for-its-lease-whatever-the-backend-has-not-answered.md). Amended by [0523](0523-the-backend-error-of-the-completeness-scenario-is-a-redis-that-cannot-be-reached-so-no-step-waits-out-a-command-timeout-and-what-0507-did-not-fix-is-said.md)
- Date: 2026-12-15

## Context

[0500](0500-a-holder-shows-its-reading-for-ten-seconds-after-it-asked-for-its-lease-whatever-the-backend-has-not-answered.md) hid a holder's reading at ask + 10 s only while a turn was running. Two gaps remained: between turns the shown reading was hidden only when the next turn started, so a turn that took 7 s left a reading shown until ask + 12 s, and the same held between the node's first sample and its loops; and a turn is `acquire_sampler` and `cluster_counts` awaited in sequence, so a Backend call that never answers (an adapter with no command timeout, a held call of the end-to-end harness) stopped the loop for good: no turn after it, no hiding after it, and a stop request waiting behind it.

## Decision

- The deadline of what is shown is a wait of its own, which follows the reading shown: it starts at each `Held` answer that is read in time (ask + `SHOWN_FOR` on the node's monotonic clock), is replaced by the next, and ends in hiding. It runs next to the turns and the waits between them (`run_until` races it with both) and, from the node's first sample, as a task of its own that ends with the node.
- A turn is dropped at the deadline of its own ask: a call that has not answered by ask + `SHOWN_FOR` could show nothing anyway, so the turn ends, hides, logs a warning, and the loop takes its next turn after its interval. A stop is no longer held back by a turn.
- A Backend call dropped part-way is harmless here: the lease is idempotent per node and ends with its ttl, and a release that was dropped ends with it too.

Bounds: a holder shows only until ask + 10 s at every instant, the "only" of [0500](0500-a-holder-shows-its-reading-for-ten-seconds-after-it-asked-for-its-lease-whatever-the-backend-has-not-answered.md) now being true; a Backend that answers nothing for ever costs the node its turns for 10 s each, not for good.

## The stall of a node's sampler after its relay was held and released

The acceptance stage saw a wait on a node's sampler stall twice after the harness held and released that node's Redis relay. Its cause was not found by reading, and the relay's hold could not be made to stall it again: three nodes each held, a clock move woken the sampler, repeated waits on every node, and the full workload with the held-relay step before the waits, three runs, all passed. The one mechanism found by holding open is the never-answering call above (the harness's `hold` of a Backend method never answers), which stops the loop for good and is fixed. Ruled out by those runs: a turn dropped by the old deadline arm and not re-armed, a release that failed, a lock kept. Not ruled out: a call of the Redis adapter that outlasts `command_timeout` after a reconnect while the harness bounds its wait at the same duration. The completeness scenario keeps its held-relay step where it can be followed by waits.

## Consequences

A Backend whose calls take more than 10 s never shows the gauges: as in 0500, by design. The deadline wait is announced under its own label and the turn's bound under another, so a test that waits on the sampler counts two waits on the clock where it counted one.
