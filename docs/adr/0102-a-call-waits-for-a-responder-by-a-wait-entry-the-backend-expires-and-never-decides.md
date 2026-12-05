# 0102. A call waits for a responder by a `Wait` entry the Backend expires and never decides

- Status: Accepted. Amends [0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md)
- Date: 2026-12-05

## Context

[§11.5](../spec/11-call-lifecycle.md) lets a call that finds no responder wait for one, in two forms: an `AT_MOST_ONCE` call is `WAITING` and a node holds it, and an `AT_LEAST_ONCE` call is queued with a queue expiry at the end of its wait. [§19.3](../spec/19-backend-abstraction.md) names the transition, `wait`, and the resolution that ends a wait, `WaitExpired`; both adapters refused them as unsupported ([ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) lists which answers say what they made). Making them work leaves what the spec leaves open: what `wait` refuses and when it is stale, what makes a second `wait` a replay, when `WaitExpired` applies, what a waiting call holds, and which transitions end a wait.

## Decision

**What `wait` is.** `wait(call, until, recheck_at)` takes a call from `ADMITTED` to `WAITING`, or re-schedules a call that is `WAITING`, in one step with its entries. The call keeps `until` as its `wait_until`. Its `Wait` entry is due at `recheck_at`, or at `until` if there is none, and replaces the `Dispatch` watchdog. A call in any other state, or an unknown or expired one, is `Stale`. Entering `WAITING` publishes `CallChanged`; a re-schedule publishes nothing.

**What it refuses.** A re-check after `until`, an `until` beyond the times scripts hold exactly and an `until` after the call's deadline are `Invalid`, and nothing changes. The first two are refused before the call is looked up, the third once the call is found `ADMITTED` or `WAITING`: a wait that outlasts its deadline can never be honoured, because [§11.5](../spec/11-call-lifecycle.md) sets `wait_until` to the earlier of the wait and the deadline, so it is the core's mistake and is reported as one. An `until` equal to the deadline is allowed, and the deadline decides.

**What it reports.** [ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) said that `wait` reports no move. The port's answer to `wait` is a `Transition`, which carries a `Moved` when it applies, and the call does change state: so `wait` reports it, `ADMITTED` to `WAITING` or `WAITING` to `WAITING`, with no outcome and no attempt. A node still counts an outcome only from a `Made::New` that carries one, so nothing it counts changes. `claim_invocations`, `progress` and `register` still report no move.

**What a replay is.** A `wait` for a call that is `WAITING` with the same `until` and the same due time of its entry is a replay: `Made::Replay`, left and entered `WAITING`, and nothing changes, so it never brings back an entry a reaper holds. Any other `wait` of a waiting call is a new transition, `WAITING` to `WAITING`, and moves the entry even while a reaper holds it hidden. The due time is stored with the call, apart from the entry, which a claim moves to the end of its visibility timeout.

**What ends a wait.** `dispatch` takes a `WAITING` call to `QUEUED` and removes the `Wait` entry with the `Dispatch` watchdog; a dispatch sent again is `Stale`, so of racing dispatchers exactly one wins. `resolve(WaitExpired)` takes a call target and `Next::Final`; it applies only to a `WAITING` call, only once Backend time has reached `wait_until`, and only while Backend time is before the deadline, and then completes the call `NO_RESPONDERS`, executed `NO`, with no attempt made. At or after the deadline, and before `wait_until`, it is `Stale` and changes nothing, and the deadline handling decides, as it does for a queue expiry. A re-check that is due before `wait_until` is therefore never an expiry, and the reaper that claims it re-schedules the call or dispatches it. Every transition that completes a call (`cancel`, `Deadline`, `Fail`, `WaitExpired`) removes the `Wait` entry with the other entries of the call. `WaitExpired` takes no outcome: a wait ends for want of a responder only, as `AttemptLost` is always `RESPONDER_LOST`; a retry continuation is the retries' work and is refused as such.

**What a waiting call holds.** Its concurrency slot and its Dedup Record, in flight, as every non-terminal call does ([ADR 0101](0101-quotas-are-checked-by-admit-and-a-slot-is-a-call-that-is-not-terminal.md), [ADR 0098](0098-dedup-records-are-claimed-by-admit-and-settled-by-the-call-that-owns-them.md)). `NO_RESPONDERS` executed nothing, so the call's end releases the record.

**The queued form needs nothing new.** An `AT_LEAST_ONCE` call that waits is dispatched into the target group's queue with a queue expiry at `wait_until`; a responder that registers before then claims it, and the `Queue` expiry ends it at `wait_until` as it ends any unclaimed invocation. The unassigned queue it needs for `ANY` and `PREFERRED` is the next work package's.

**The record.** The `call` answer reports `wait_until`. The Redis call hash gains `wait_until` and `wait_due`; the layout version stays 1, as fields were added and none changed.

## Consequences

- A node that waits holds a lease it re-schedules and a reaper that finds it due either re-schedules it, dispatches it or lets the wait end, each a transition the Backend stale-checks; the core's reaper and the rule of when to wait are the next milestone's, and `supported_semantics` still refuses `wait_for_responder` above zero.
- A re-schedule that is the same request twice with a frozen clock reads as a replay: harmless, as it changes nothing.
- The attempt count of a call that ended `NO_RESPONDERS` while waiting is zero, as for any call that never reached a queue. A retry of that attempt belongs to the retry algorithm.
- A Broadcast call that waits needs the membership snapshot and is the next work package's.

## Alternatives considered

- **`WaitExpired` carrying the core's outcome, as `QueueExpired` does.** A queue expiry has two outcomes depending on the membership of the group, which only the core reads. A wait has one, so carrying it would only allow a wrong one.
- **Treating any `wait` of a waiting call as new.** Then a lost answer could not be told from a re-schedule, and the replay of [ADR 0097](0097-a-transition-says-what-it-made-and-a-registration-names-its-owner.md) would have no meaning for `wait`.
- **Accepting an `until` after the deadline.** It would let a waiting call outlive the deadline's entry, and make a mistaken core invisible.
