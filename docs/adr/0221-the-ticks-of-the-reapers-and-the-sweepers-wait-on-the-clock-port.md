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

The gateway's streams were the last of these. `ostrel-edge-grpc` may not name the `Clock` port (the architecture
rules keep the crate off `ostrel-backend`), so it is handed its waiting like everything else it gets from the node:
`GatewayService::waits` holds one `Wait` per loop (`keepalive`, `claim`, `attachment_poll`), each a closure that
sleeps for a duration. Each loop instance (the stream of one call, one Session) asks its `Wait` for a wait of its
own, named by the call or Session id (`Wait::for_instance`); the composition root binds that wait to the node's local
clock and announces it under the label of the loop and the id (`keepalive:<call id>`, `session-claim:<session id>`,
`attachment-poll:<call id>`), registered while the instance lives and gone when it ends, so a scenario orders a clock
move on one instance being asleep, or on every live instance of a kind being asleep. A sleep fixes its instant when it
is made, not when it is first polled. The edge keeps one sleep alive across the iterations of a loop and arms it again
when it fires, so the cadence is the interval counted from the tick, as the interval it replaces was; the poll sleep is
asked afresh on each iteration, as before. The edge's own tests bind every wait to the runtime's timer
(`Wait::on_runtime`), which also fixes its instant when the sleep is made, so those that assert exact elapsed time on
tokio's paused clock are unchanged, and bind a held wait where a test orders a wake.
No other timer of `ostrel-edge-grpc`'s production code is on the runtime: the token and expiry checks read the
injected wall clock, and a per-rpc I/O bound guarding a peer does not exist in the crate.

The last stage moved the timings that were counted on the runtime's monotonic timer. The claim replay window of a
responder's registration (`CLAIM_REPLAY_WINDOW`) and the handling window of a reaper pass (`HANDLING_WINDOW`) are spans
between two readings, so they are counted on `Clock::monotonic_now` of the node's local clock, which no step of the wall
clock moves, and not on `Clock::now`. A clock that only moves when it is moved reads its own time there, so a scenario
that moves the node's clock moves both windows. The credits of a registration are counts and the hold of a wake
(`QueueWakes::WAKE_HOLD`) was already on the clock: the responders hold no other timer. The two loops that
[ADR 0220](0220-a-notification-wakes-one-registration-per-op-and-group-and-a-claim-that-took-something-wakes-the-next.md) and
[ADR 0222](0222-the-node-that-ends-an-attempt-with-a-retry-times-it-on-the-clock-port-and-the-reaper-stays-what-guarantees-it.md) put on the clock are announced as the others are:
the hub's wait for a held wake under `queue-wake-hold` (`QUEUE_WAKE_HOLD_LABEL`), and each retry timer as an instance
`retry-timer:<call id>/<branch>` (`RETRY_TIMER_KIND`), registered while the timer lives and removed when it fires, is
replaced by a later arming or stops with the node. Every instance is an entry of its own in the announced loops, keyed
by its label and an id the registry hands it, so that two live instances of one label (a duplicate stream of one call on
a node, a replaced timer dropped after its replacement began to wait) never take each other's entry away; a scenario
that names a label means every live instance of it, asleep. A scenario that moves the clock to fire a retry timer orders the move on the timers of the node being asleep
(`Cluster::until_every_instance_asleep(node, RETRY_TIMER_KIND)`).

Still on the runtime's timer after this decision, each with its reason, none of them a duration a scenario ends by
moving the clock:

- the bound on a Backend subscription of a call watch (`attachments/call_watch.rs`) and of a queue watch
  (`responders/queue_wakes.rs`, `QueueWatch::OPEN_BOUND`), after which a party or a registration polls instead: it
  bounds a call to the Backend that a clock which stands still would never end;
- the drain bounds (`node/drain.rs`, `ends_by` in `node/mod.rs`): they bound a shutdown in the real time the process
  has;
- the metric timing of the metered Backend (`node/metered_backend.rs`): it measures how long a call took;
- the evaluation budget of CEL (`ostrel-auth` `cel/budget.rs`): a bound on the work of an evaluation;
- the reconnect delay of the Redis notifications (`ostrel-backend-redis` `notifications.rs`) and the event wait of the
  conformance suite (`ostrel-backend` `conformance/events.rs`): a real connection and real events;
- the connection and response timeouts of the Redis connection (`ostrel-backend-redis` `connection.rs`) and the fetch
  timeout of a JWKS (`ostrel-auth` `client/jwks_fetcher.rs`): each is an I/O bound the client library applies to a
  real peer, which a clock that stands still would never end, so a hung peer would hang the call that waits on it;
- the refresh cadence of the node clock and its failed-read delay (`node_clock.rs`), which bound the real-time drift
  between the node's clock and the Backend's, so a cadence counted on the clock being corrected never fires while that
  clock stands still, which is when the drift cannot be seen;
- the system clock's own timer (`ostrel-backend` `clock.rs`), which a node on the system clock sleeps on, and
  `Waits::on_runtime` of `ostrel-edge-grpc`, which only the edge's own tests bind the gateway's waits with.

Every other timer of a node's production code waits on the `Clock` port.

## Consequences

A scenario on a manual clock that needs a pass of a reaper, a sweeper or a stream's loop makes a counted move of the
clock, ordered on the loop being asleep: each move injects exactly the wait it names, which every instant the scenario
asserts on must account for. A barrier costs the clock time it moves (two moves of the longest wait for the reaper and
sweeper barriers); a scenario whose arithmetic reads the clock subtracts it. No helper moves the clock a number of
times that follows real-time scheduling. A stream or Session that ends leaves nothing behind in the announced loops,
and a node on the system clock announces and registers nothing.

The streams' loops no longer count from the first time they are polled, so the claim cadence of a Session under a slow
handler is the longer of the interval and the handling, as the timer it replaces gave. Waits still on the runtime's
timer are the ones listed above; a scenario that depends on one stays on real time.

The announcement is a test seam behind `test-clock`: a build without it only awaits the wait. The end-to-end scenario
of a call that starts waiting after a registration's notification is gated on the keepalive of the earlier call's
stream and not on the notification (see `docs/DEFERRED.md`).

## Alternatives considered

- One label per kind of loop, shared by every instance. Rejected: the asleep flag of the label is the last writer's,
  so a barrier can stall a correct build or open while the loop that matters is awake.
- A helper that moves the clock each time a loop re-arms until a condition ends. Rejected: the clock time it injects
  follows real-time scheduling.
- A sleep whose instant is read at its first poll. Rejected: the cadence becomes the interval plus the handling time,
  and the first keepalive counts from the first select, not from the start of the stream.
