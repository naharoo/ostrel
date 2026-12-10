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

The same stage moved the other timers that a node can wait on its own clock: the heartbeat of a node's lease
(`NodeLease::hold`), the poll of an attachment that waits (`Attachments::wait`), the poll of the latest revisions
(`LatestRevisions::follow`, which counts its next poll from the instant the previous one fired, so a notification
does not move it), the repeat of the single-replica warning of the in-memory Backend (`node/housekeeping.rs`; the
in-memory adapter holds no clock of the node and logs nothing, the warning is the node's loop) and the pause of a
port after an accept error that belongs to no connection (`node/serving.rs`). Each waits through `wait_on`, which
lives beside the `Clock` port in `ostrel-backend` and is re-exported by `ostrel-core`, and each ends at once when
its loop is stopped. The scenario that stalled when the lease heartbeat was first moved did not stall again.

The stage after it moved the two readings of the wall clock and the last timer that could move with the node's own
clock. The cancel authorisation (`Cancellations`) and the registry pipeline's ownership rule (`ContractPipeline`) read
`Clock::wall_now` of the clock they are given, the node's local clock in the node and the system clock in
`ostrel contract`, and the token endpoint's limiter takes its time from the closure the composition root hands the
routes, which reads the node's clock. The freshness window of `/readyz` and the probe that stamps it are on one
clock: `Readiness` holds the node's clock, stamps and judges on its monotonic reading (ADR 0224), and the probe loop
waits on it through `wait_on`, announced as `backend-probe`; the probe interval is shorter than the window, which a
constant assertion pins. This overrides the item of ADR 0176 that leaves the readiness probe cadence on the runtime's
timer for good: the cadence is on the Clock port. ADR 0224 records the decisions of that stage.

Still on the runtime's timer after this decision, each with the reason or the stage that takes it: the responder
credit timings and the claim hold; the claim replay window of the responders and the handling window of a reaper
pass (`HANDLING_WINDOW`, measured on the monotonic clock), which a branch rewriting the claim loop owns; the keepalive
and claim intervals and the poll sleep of the gateway's streams (`ostrel-edge-grpc`), which cannot be moved before
the crate is given a way to wait on the node's clock that does not name the `Clock` port (the architecture rules
keep the crate off `ostrel-backend`) and its tests, which assert exact elapsed time of tokio's paused clock, are
moved to a clock they hold; the node clock's refresh cadence and its failed-read delay, which bound the real-time
drift between the node's clock and the Backend's, so a cadence counted on the clock being corrected never fires
while that clock stands still, which is when the drift cannot be seen. The timers ADR 0176 leaves on the runtime for
good are unchanged.

## Consequences

A scenario can hold every pass of every reaper and sweeper until it moves the clock, which makes the order of a pass
and an event a fact and not a race against a one-second tick. A barrier costs a move of the clock of up to
24 s on the default interval, which a scenario with an exact clock reading must account for.
