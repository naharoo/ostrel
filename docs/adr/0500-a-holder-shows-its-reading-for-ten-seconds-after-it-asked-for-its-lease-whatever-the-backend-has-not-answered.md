# 0500. A holder shows its reading for ten seconds after it asked for its lease, whatever the Backend has not answered

- Status: Accepted. Amends [0492](0492-a-node-samples-every-five-seconds-on-a-lease-of-fifteen-and-a-holder-that-cannot-read-removes-its-series.md). Amended by [0507](0507-the-samplers-deadline-is-a-wait-of-its-own-that-runs-through-every-wait-and-a-turn-the-backend-does-not-answer-by-the-deadline-of-its-ask-is-dropped.md)
- Date: 2026-12-15

## Context

[0492](0492-a-node-samples-every-five-seconds-on-a-lease-of-fifteen-and-a-holder-that-cannot-read-removes-its-series.md) says a scrape never sees two nodes' readings of one fact. That held only while each Backend call of a turn ended within a few seconds: the holder hid when an answer arrived (refused, failed, not holder) and not while a call was pending, so with a `command_timeout` above five seconds a hung acquire left the old reading shown past the end of the lease, and the standby, taking the lease, showed its own. A Backend with no timeout at all (a later adapter) could hang for good. It also said a holder that loses the lease during a long turn is hidden at once; it is hidden when the turn ends.

## Decision

The holder keeps a local deadline: what it shows ends `SHOWN_FOR` = 10 s after the turn that showed it asked for its lease, read on the node `Clock`'s monotonic reading. `SHOWN_FOR` is the lease's ttl less one sample interval. The margin has to cover the skew between the node's monotonic clock and the Backend's, and the time between asking and the Backend applying the ask; the lease it holds ends at the Backend's time of the last answered ask plus the ttl, which is never before the instant the node asked plus the ttl.

- Each turn races its Backend calls against the deadline of what is shown: the deadline passing, with the turn not finished, hides the four gauges and clears the deadline. The turn goes on; a turn that then answers `Held` and reads shows only if the deadline of its own ask (ask + `SHOWN_FOR`) has not passed, else hides.
- A turn that ends refused, failed or not holder hides at once, as before.
- A scrape reads under the lock a reading is shown under (`ClusterSeries::render_into`), so it sees one whole reading or the previous whole one; removing a series and setting its replacement were two visible steps.

Bounds: at no instant do two nodes show, for any `command_timeout` or none: a holder shows only until ask + 10 s, and the lease passes to another node no earlier than ask + 15 s of Backend time. A dead holder's successor shows within ttl + one interval (20 s), a drain's gap is at most one standby interval (5 s), as before. A holder that loses the lease during a long turn is hidden by its deadline, at most 10 s after its last ask, not at once.

## Consequences

A holder whose turn (acquire and read together) takes more than 10 s shows nothing for that interval, however healthy the lease: the price of a rule that does not depend on a timeout the Backend adapter may not have. With the defaults (2 s `command_timeout`, turns of milliseconds) it never occurs.
