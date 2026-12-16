# 0077. Core reapers, sweepers, the node lease and the housekeeping loops

- Status: Accepted. Amended by [0511](0511-each-reaper-kind-and-each-sweeper-family-runs-on-a-task-of-its-own-because-the-jitter-draw-is-sync.md), [0530](0530-adrs-0512-to-0514-amend-what-0077-says-of-the-loops-of-a-node.md)
- Date: 2026-12-04

## Context

Expiry is what makes Ostrel's guarantees hold without anyone watching: a call whose admitting node died is
dispatched anyway, an invocation nobody claimed ends, a call ends at its deadline, an attempt whose responder
went away ends, and a node that stopped heartbeating is given up. [§22.2](../spec/22-clustering-reapers.md)
makes each of these a **reaper** — one per `ExpiryKind`, looping every `housekeeping.reaper_interval` with ±20%
jitter, claiming `reaper_batch` entries — and [§19.4](../spec/19-backend-abstraction.md) makes the claim a
visibility timeout: a claimed entry is hidden for `claim_ttl`, the transition removes it atomically, and an
entry whose node died reappears. [§22.3](../spec/22-clustering-reapers.md) adds **sweepers**, which delete what
nothing reads any more, and [§22.1](../spec/22-clustering-reapers.md) the node's own heartbeat.

Four of the six handlers the core loop needs already exist with their own rules and their own ADRs
([0074](0074-core-dispatch-and-group-selection.md), [0076](0076-core-attachments-deadlines-cancel-and-stopping.md)):
`dispatch_due`, `expire_unclaimed`, `deadline_due` and `give_up_stopping`. What this work package adds is the
runtime that drives them, the two handlers that were missing, and the loops for sweeping and heartbeating.

Several points are `[SD]`, silent, or cannot be carried out as written with the port the spec defines:

- the claim ttl (`[SD: 30 s]`), the heartbeat cadence and lease ttl (`[SD]`, 5 s and 15 s) and the shape of the
  jitter have no configuration key, so they need a home;
- [§22.3](../spec/22-clustering-reapers.md) lets a Backend with `native_expiry` sweep on a 10× longer interval
  but does not say whether to;
- [§22.2](../spec/22-clustering-reapers.md)'s `NodeLease` handler is to "publish membership refresh", for which
  [§19.3](../spec/19-backend-abstraction.md)'s normative `Event` has no variant;
- [§22.3](../spec/22-clustering-reapers.md) lists "revisions beyond retention" among the sweepers, but `sweep`
  is not given a retention and both Backends refuse `SweepKind::Revisions`;
- `ostrel-core` is the domain and the `ostrel` binary the only composition root
  ([§3.4](../spec/03-architecture.md)), so who owns the tasks the loops run in has to be settled.

## Decision

**The core exposes loops, the binary owns the tasks.** `Reapers`, `Sweepers` and `NodeLease` each expose one
pass (`pass`, `handle`, `renew`) and a loop that takes a cancellation signal (`run_until(stop)`,
`hold(stop)`), where `stop` is any future — a shutdown token, a timer, `std::future::pending()` for a loop
that never stops. Nothing in the domain spawns: `ostrel-core` keeps tokio's `macros` and `time` features and
acquires no runtime, and the binary decides how many tasks there are and when they end. A pass is the unit the
tests drive, so every rule is testable without a scheduler, and `tokio`'s paused time makes the loops
deterministic.

**One reaper per expiry kind, and only for the kinds the core loop creates.** `Reapers::KINDS` is the six
kinds of an at-most-once unicast call without retries: `NodeLease`, `Dispatch`, `AttemptLease`, `StopGrace`,
`Queue`, `CallDeadline`. A node starts one loop per kind, and each loop draws its own jitter, so the kinds do
not align either. An entry of one of the five kinds the core loop never creates — `AttemptTimeout`,
`Progress`, `Wait`, `RetryDue`, `StreamIdle` — is refused loudly with
`ReaperError::OutsideTheCoreLoop`, rather than silently acknowledged: a node that cannot carry a rule out must
not delete the record that says the rule is owed.

**A pass fails one entry at a time.** A handler that fails is logged and counted, and the pass goes on with
the rest of its batch; the entry stays claimed and comes due again after the claim ttl. Only a claim that
fails ends a pass, because there is nothing to handle then. One stuck call can therefore never keep a batch of
others from being handled.

**`CLAIM_TTL` is 30 s, in the core.** It is `[SD]` in [§19.4](../spec/19-backend-abstraction.md) and has no
config key, and inventing one would make an operator responsible for a value whose only effect is how long an
entry waits when a node dies mid-handling. 30 s is far above the time any handler needs (one or two Backend
calls) and far below the shortest call deadline an operator would set, so a claim neither expires under a
working node nor strands a call under a dead one.

**The node's lease is 15 s, renewed every 5 s, and `node_lease.rs` owns both ends of it.** The values are
[§22.1](../spec/22-clustering-reapers.md)'s, kept as constants beside the renewal rather than as configuration:
the ratio is the invariant that matters (a lease outlives two heartbeats it could not deliver), and an operator
who could set one of them could break it. `NodeLease::hold` renews at once and then every interval, so a node
that has just started is in `nodes()` before its first interval has passed, and a renewal that fails is logged
and left to the next one. `NodeLease::leave` gives the lease up at a drain, so the cluster never waits out the
lease of a node that stopped on purpose.

**The jitter is uniform over ±20% of the interval, drawn afresh for every wait, through a function
parameter.** `IntervalJitter` is a draw answering a number below a bound, exactly as `GroupDraw` is for group
selection, so randomness stays replaceable in tests without a new trait or a new port. Drawing per wait rather
than once per node is what makes two nodes drift apart instead of settling into one rhythm, and the first wait
comes *before* the first pass, so the reapers of a cluster whose nodes started together spread out before they
first claim. A draw at or above its bound wraps, so no draw can move a wait outside the jitter, and an
interval no jitter fits around saturates rather than wrapping into a spin.

**Sweeping is per record family, independent, and ten times less frequent where the Backend expires its own
records.** `SWEPT` is `Calls`, `Results`, `Registrations` and `Nodes`: the families an at-most-once unicast
call leaves behind. A family whose sweep fails is reported in the pass and the others are still swept. On a
Backend with `native_expiry` the interval is ten times `housekeeping.sweep_interval`, which
[§22.3](../spec/22-clustering-reapers.md) allows and [§19.1](../spec/19-backend-abstraction.md) rule 5 makes
safe: every read already treats an expired record as absent, so deleting is an optimisation and a node there
sweeps only to collect what native expiry does not reach.

**Revisions are not swept.** [§22.3](../spec/22-clustering-reapers.md) lists them, but `sweep(kind, batch)` is
not given the retention they would be measured against and both M1 Backends refuse the kind, so a node that
asked for it would log a failure every interval and delete nothing. Leaving the kind out of `SWEPT` weakens no
guarantee — a revision past its retention is a disk-space concern, never a correctness one — and the gap is
reported to the maintainer rather than papered over.

**A `NodeLease` expiry is acknowledged, and announces nothing.** The dead node's record is left to the `Nodes`
sweeper, and the registrations of the responders that were connected to it are left to their own leases, which
[§22.2](../spec/22-clustering-reapers.md) requires because such a responder may have reconnected to another
node already. The "membership refresh" of that row is not published: the only event that could carry it,
`MembershipChanged`, names one op, and a node's death changed no op's membership — a node that re-read one
would find the same registrations. Nothing is lost, because every consumer of membership polls
([§19.1](../spec/19-backend-abstraction.md) rule 7); the streaming calls the node held are interrupted where
streams are served.

**A lost attempt lease is the one expiry whose entry is not acknowledged when the Backend answers `Stale`.**
Every other handler acknowledges a stale entry, because its subject has moved past the transition for good. An
attempt's lease is different: a heartbeat renews it and moves the entry, so a `Stale` can mean "the lease was
renewed" as easily as "the attempt is over". Acknowledging it would delete the entry that watches a live
attempt, and the attempt would then run to the call's deadline unwatched. `lease_lost` therefore reads the
call and acknowledges the entry only once no live attempt of that number is left, which is the only `Stale`
that will never need the entry again.

**The lost lease of an attempt needs no retry decision in the core loop.** The continuation is always
`Next::Final`. An attempt that was stopping ends without one by [§22.2](../spec/22-clustering-reapers.md), and
its call takes the outcome it already had pending ([§11.10](../spec/11-call-lifecycle.md) step 5, applied by
the Backend); a running attempt ends `RESPONDER_LOST`, which an at-most-once call may not retry on — the
registry refuses a contract that asks it to — and the core loop has no retries at all.

**A node subscribes to nothing on a Backend that publishes nothing.** `Subscriptions` answers with the
channels of [§22.4](../spec/22-clustering-reapers.md) — `Contracts`, `Membership` and `Node(self)` always, the
call's channel while a party on this node waits on it, and a registration's group queue and its op's
unassigned queue — and with none of them where `Capabilities::notifications` is false, because a subscription
nothing feeds buys nothing. The polling fallbacks are unconditional either way, which is what
[§22.6](../spec/22-clustering-reapers.md)'s "notification loss" row asks of a node.

**Each polling fallback stays with the component that waits.** `Attachments::poll` already reads a call every
`housekeeping.poll_interval` for the parties waiting on it, and `LatestRevisions::follow` already syncs
contracts every `housekeeping.contracts_poll_interval` whether or not its subscription works; this work
package drives them rather than duplicating them. The one fallback of
[§22.4](../spec/22-clustering-reapers.md) that gets no loop here is a registration's claim polling: the
Session's registrations and credits are state its owner holds and mutates, so the cadence belongs to it
(`housekeeping.poll_interval`) and the loop to the Session on the gRPC edge, which already has to interleave
claiming with the frames it reads. The remaining fallbacks — stream reads, blocked senders and `AMO` waiters
polling `members` — belong to milestones that serve streams and waiting.

## Consequences

- M1-34 wires the housekeeping of a node: `Reapers::new(backend, dispatcher, &housekeeping,
  IntervalJitter::UNIFORM)` and one task per `Reapers::KINDS` running `run_until(kind, shutdown)`; one task
  running `Sweepers::run_until(shutdown)`; `NodeLease::renew()` once during startup, before readiness, so an
  unreachable Backend fails the start, then one task running `NodeLease::hold(shutdown)`; and
  `NodeLease::leave()` at the end of the drain. The loops borrow the backend, the clock and the node's
  configuration, so the composition root keeps them alive for as long as the process runs.
- A shutdown stops every loop between passes. An entry a pass had claimed but not transitioned stays hidden
  until the claim ttl, exactly as if the node had died; the transitions are idempotent and stale-checked, so
  the node that picks it up next makes it, or finds it was already made.
- Two reapers that hold the same entry — the normal case after a node dies mid-handling — produce exactly one
  transition, and the other is told `Stale`. The property is the Backend's to keep, and the core's tests prove
  it over one Backend from two threads.
- `tokio`'s paused time makes every loop deterministic in tests, and nothing in the suite waits on a wall
  clock. A test that needs Backend time to move with tokio's advances the `ManualClock` from a task of its own.
- The core still holds no retry logic, no progress rule, no wait rule and no stream rule; when those arrive,
  each adds its kind to `Reapers::KINDS` and its handler, and the `OutsideTheCoreLoop` refusal narrows.
- A housekeeping pass is logged as one value (`?pass`), not as separate fields, so the gate's coverage reaches
  the log line.

## Alternatives considered

- **Spawning the loops inside `ostrel-core`** (approved by the maintainer as a dependency change). Rejected:
  the drivable shape needs neither `tokio`'s `rt` feature nor a task of its own, and the binary is already the
  only place that knows how many nodes, listeners and backends there are. Keeping the domain free of a runtime
  also keeps every rule testable as a single pass.
- **One reaper loop over all kinds.** Rejected: [§22.2](../spec/22-clustering-reapers.md) specifies one per
  kind, and a shared loop would let a slow kind delay the rest and make a batch mean something different.
- **Acknowledging an entry of a kind the core loop does not serve.** Rejected: the entry is the record that a
  transition is owed, and a node of a later milestone will serve it. Refusing loudly leaves it for a node that
  can.
- **A `claim_ttl` configuration key.** Rejected: it has no effect an operator can observe except how long an
  entry waits after a node dies, and a value set too low would make two nodes handle every entry.
- **Publishing `MembershipChanged` for the ops a dead node's registrations serve.** Rejected: it would announce
  a change that did not happen, cost a full `registrations()` listing per dead node, and buy nothing — a node
  that re-read the membership would find the same registrations, which is what polling already does.
- **Sweeping `Revisions` and tolerating the failure.** Rejected: it would log a failure on every node every
  sweep interval for a kind no Backend implements.
- **Asserting the jitter of `IntervalJitter::UNIFORM` by sampling two loops.** Rejected as a flaky test: the
  bound is asserted over many samples, and non-alignment is asserted with scripted draws, which is
  deterministic.
