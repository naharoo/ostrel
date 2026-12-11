# 0223. A local rate decision is made at the latest Backend time the node has read

- Status: Accepted
- Date: 2026-12-10

## Context

A node enforcing a `local` quota decides each call at the Backend time it read, taken as no earlier than the latest arrival its ledger has seen: arrivals are in time order whatever order the node's tasks reach the ledger in, and the time never goes back inside the ledger. A reading that jumped ahead (Backend time stepped forward, or an offset the node read once) becomes the latest and holds: when the readings return to the true time, every call is still decided at the jumped instant, so a rate whose arrival time was pushed there refills nothing until readings pass it. The spec's bound for `local` quotas (the cluster is held to at most its share) never fails; the node under-admits, for as long as the jump was long.

## Decision

- **The rule stays.** A rate is decided at the latest Backend time the node has read, which only moves forward. After a reading that jumped ahead and came back, no refill is credited until readings pass that high-water mark again.
- **Why no correction hands time back.** A correction that moves the rates back by the lag (an earlier decision of this ADR did) credits time the node already spent. With a rate of 1 per second and a burst of 10, drained at t = 0, a reading 20 s behind shifts every rate back by 20 s, and the next reading at 0.5 s then refills the whole lag: about twenty calls are admitted in half a second where the rate allows 10.5. Any shift that lets the node's own later readings refill what the jump consumed over-admits by the same span times the rate, which the bound of a `local` quota forbids.
- **What is guaranteed.** The node never admits more than its share because Backend time came back. It admits less only while its readings are behind the high-water mark, by at most the size of the jump times the rate. Concurrency slots do not depend on time and are untouched.
- **An operator can see the jump.** A reading more than `LATE_READING` (10 s) behind the high-water mark is logged once at WARN, and again only after a reading that is not behind it has ended the episode.

## Consequences

- Tests on injected readings pin that a reading 20 s behind refills nothing (the sequence above admits 10.5 calls' worth, not 20), that readings oscillating across a jump admit no more than one clock's worth, and that the warning is logged once per episode and not at exactly `LATE_READING`.
- The row of `DEFERRED.md` that this ADR deleted is not restored: what it named is a bounded under-admission, not a defect.
