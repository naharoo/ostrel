# 0176. The Clock port also waits, so that a test holds every duration a node waits on

- Status: Accepted
- Date: 2026-12-08

## Context

The `Clock` port was `fn now(&self) -> Ts`. A node waits on durations that decide what it does (the backoff of an
admission retry, the `retry_after` of a throttle) with the runtime's timer, so a scenario that moves the injected
clock cannot make such a wait end, and a scenario that wants it to end waits real time. End-to-end scenarios that were reduced to what every
schedule gives (a throttle waited out at admission, a retry that avoids the Session that failed, a token's
lifetime) have the same root: the time a node reads and the time it waits on are not the same clock.

## Decision

The `Clock` port gains `fn sleep_until(&self, until: Ts) -> Sleep<'_>`, where `Sleep<'a>` is
`Pin<Box<dyn Future<Output = ()> + Send + 'a>>`. A sleeper completes once the clock reads `until` or later, and at
once when it already does.

- `SystemClock` never runs slower than the monotonic clock: a reading is the later of the wall clock and the
  previous reading plus the monotonic time since it (the process-wide previous reading is kept under a lock). A
  wall clock stepped back cannot lengthen the budget of an admission or a wait, which were accounted on a
  monotonic clock before this port existed, so no guarantee weakens; one stepped forward is followed. It sleeps
  once on the runtime's timer for the span from its reading to `until`, so the sleep ends once a reading is at
  `until` or later. The floor serves waits and whatever orders by the clock; a reading that is compared with the
  outside world's wall time (a token's expiry, a CEL `now`, the cancel authorisation) is `Clock::wall_now`, which
  is the wall clock as it is, so a wall clock stepped back is followed at once and never holds those checks
  ahead for the life of the process (the other clocks read it as `now`). The stored monotonic time never goes
  back, so two readings sampled out of order do not count the span between them twice. It does not re-read the clock after the timer fires: a runtime whose timer is paused finishes
  the sleep while the clock stands still, and a loop on the clock would spin forever there.
- `ManualClock` registers the waker of a polled sleeper under `(until, creation number)`. `advance` and `set` move
  the time first and then wake the sleepers whose instant was reached, in the order of their instants (creation
  order within one instant), with the lock released. A sleeper created after the move past its instant completes
  at once. A dropped sleeper leaves the registry. Real time never completes a manual sleeper.
- The method is object safe and the future is `Send`, so a node holds `Arc<dyn Clock>` and spawns tasks that wait
  on it.
- Nothing narrower works: a method that only returns "the time until" would make the caller sleep on the runtime's
  timer again, and a callback registered with the clock would give every caller its own cancellation.

## Consequences

Every implementor of `Clock` (the e2e file clock, the doubles of the tests) states how it waits. A double whose sleeper
races an answer (the auto clock of the core tests) ends its sleep when the runtime's paused timer is idle, as a real
timer would, never at once.

Moved onto the port: the admission's reads, the bound of each try, the backoff and `retry_after` waits, the checks of a
token's expiry, the resubscription wait of the stop-notice follower, the recheck interval of the in-memory waiters of a call
(`dispatch/waiters.rs`). A wait that would end past the largest time
there is counts as no wait: the admission ends as the rule's or the node's own refusal of that wait does.

Still on the runtime's timer, by name, each a rule's duration that a later change moves with its own red and green
tests and an end-to-end run (nothing about them is decided: they were not reached):

- the heartbeat of a node's lease (`node_lease.rs`): moving it was tried, and with it on the clock the end-to-end
  scenario "the deadline reaches the handler on another node long before its next heartbeat" stalls in a run of its
  module and of the whole suite (the handler is never told to stop) and passes with the heartbeat on the runtime's
  timer; its cause is not found, so it was reverted. The move was applied again, locally and never committed, and the
  module run with the nodes' logs at debug: the scenario stalled on "the handler told to stop" in each of two runs (the
  module, and the scenario alone), where the tree without the move passed with the same logging. In the stalled runs
  no reaper pass of any of the ten kinds on any of the three nodes claimed an entry in the twenty seconds after the
  advance (every pass said `claimed: 0`, about 590 of them), every reaper loop kept passing, and no node logged a warn
  or an error other than the unencrypted-Redis notice, so the stall is not an entry claimed and left unhandled, and no
  pass was stuck. The call-deadline entry was simply never claimed, where the tree without the move claimed it less than
  a millisecond after that Session's end was logged. The responder's Session ended in both trees at the advance ("the Session's access
  token has expired"), so that is not what differs. Without the move the node leases lapse at the advance and are
  claimed a third of a second later; with it they never lapse, so the stop is not delivered by a lapsed node lease
  (the tree without the move delivered it before the lease claim). Ruled out by those logs: a pass that claimed and
  did not finish, a handler failure, a deferral. Not found: why the call-deadline entry is not claimable with the
  heartbeat on the clock; a lost wake-up of the manual clock is not shown by them either way, because they hold no
  line of a sleeper being woken or not. The next attempt starts from the node's lease entry and the call-deadline
  entry as the Backend holds them after the advance;
- the attachment poll (`attachments/mod.rs`, whose `wait` only tests call, and the gateway's stream in
  `accepted_call.rs`, which sleeps the poll itself);
- the tick of the reapers and sweepers and the claim time of a reaper (`reapers.rs`, `sweepers.rs`): moving the
  tick was tried, and 40 end-to-end scenarios (every one that needs a reaper pass) stall on a node clock that stands
  still, so it was reverted until a scenario can pass a reaper interval explicitly;
- the credit and heartbeat timings of a responder's registration (`responders/mod.rs`, `responders/credits.rs`);
- the cancel authorisation's reading of the wall clock (`cancellation.rs`) and the registry pipeline's (`ostrel-registry`
  `pipeline`), and the poll of the latest revisions (`latest_revisions`);
- the keepalive and claim intervals of the gateway's streams (`ostrel-edge-grpc` `accepted_call.rs`,
  `session/conversation.rs`);
- the refresh cadence of the node clock and its failed-read delay (`node_clock.rs`).

Left on the runtime's timer for good, because each only bounds a failure or feeds a metric: the bound on a Backend
subscription of a call watch (`attachments/call_watch.rs`, after which a party polls instead), the drain bounds
(`node/drain.rs`), the readiness probe cadence (`node/housekeeping.rs`), the metric timing of the metered Backend, the
evaluation budget of CEL, the reconnect delay of the Redis notifications and the event wait of the conformance suite.
The SDK's own timers (its heartbeat, renewal and resume waits) are the SDK's: they run on the caller's runtime. `ostrel-backend` depends on `tokio` unconditionally (for the system
clock's timer); the dependency was already optional behind `conformance`.
