# 0221. The ticks of the reapers and the sweepers wait on the Clock port

- Status: Accepted
- Date: 2026-12-10

## Context

[ADR 0176](0176-the-clock-port-also-waits-so-that-a-test-holds-every-duration-a-node-waits-on.md) moved the waits of an
admission onto the `Clock` port and listed the tick of the reapers and sweepers among the timers left on the runtime's
timer: moving it was tried and 40 end-to-end scenarios stalled, because a node on [ADR 0177](0177-a-cluster-on-a-manual-clock-can-stand-still-between-its-advances.md)'s
clock that stands still never reaches its tick unless a scenario moves the clock past it. The stage that moves
the tick first made the scenarios name the move.

## Decision

Every pass of a reaper (one loop per expiry kind) and of the sweepers waits for its jittered interval on the node's
local clock: the loop reads the clock, draws the jitter through the injected draw, and sleeps until that instant
with `Clock::sleep_until`. A node on the system clock sleeps on the runtime's timer as before, so nothing changes
for it. A stop is raced against the wait, so a stopping reaper or sweeper ends without a tick. A wait that would end
past the largest time never ends.

The tick is counted from the reading of the clock when the loop returns to its wait, so on a clock that stands still
the next pass needs the clock moved by a whole wait after the previous pass.

The end-to-end harness's two barriers, `Cluster::until_reapers_passed` and `Cluster::until_sweeps_passed`, are
what the scenarios that rely on a pass use. On a manual clock each moves the clock twice by the longest wait of the
loop (the interval and a fifth of it; ten intervals and a fifth of them for a sweeper on a Backend that expires its
own records) before it waits for two more passes in the counters. A scenario whose exact arithmetic reads the clock
(a rate quota's retry-after) subtracts what the barrier moved. A scenario that advances the clock for another reason
and expects a pass without a barrier names its reaper interval and advances to it.

Still on the runtime's timer after this decision, each moving in its own stage: the attachment poll; the heartbeat of
a node's lease; the responder credit timings; the claim hold and the handling window of a reaper pass
(`HANDLING_WINDOW`, measured on the monotonic clock); the claim replay window of the responders; the cancel
authorisation's and the registry pipeline's readings of the wall clock; the registry poll; the keepalive and claim
intervals of the gateway; the single-replica warning of the in-memory Backend; the freshness window of `/readyz`; the
node clock's refresh cadence and failed-read delay; the pause of a port after an accept error. The timers ADR 0176
leaves on the runtime for good are unchanged.

## Consequences

A scenario can hold every pass of every reaper and sweeper until it moves the clock, which makes the order of a pass
and an event a fact and not a race against a one-second tick. A barrier costs a move of the clock of up to
24 s on the default interval, which a scenario with an exact clock reading must account for.
