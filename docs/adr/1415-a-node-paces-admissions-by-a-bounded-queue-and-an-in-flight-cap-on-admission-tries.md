# 1415. A node paces admissions by a bounded queue and an in-flight cap on admission tries

- Status: Accepted
- Date: 2026-12-27

## Context

A burst of admissions larger than a Backend can take at once ends every admission of the burst late, and the calls already running share the same Backend: their renewals, completions and claims can queue behind the admissions and a running call can be lost ([ADR 1222](1222-a-node-whose-backend-stopped-confirming-admissions-refuses-them-ahead-of-it-and-probes-once-an-interval.md) refuses only once the Backend has already stopped confirming). The roadmap of M13 asks for admission pacing: a bounded queue of admissions in each node, a cap on admissions in flight to the Backend, and a refusal `UNAVAILABLE` with `executed: NO`, before any Backend command, where the queue is full or the deadline of the call cannot be met. The planning round with the maintainer was replaced by the orchestrator, because the run is unattended; every point below is listed for the maintainer to confirm in the pull request.

The spec is silent on pacing [SD]. The refusal is the same outcome ADR 1222 gives, `UNAVAILABLE` with `executed: NO`, which every caller already handles and may retry whatever the delivery ([ADR 0033](0033-unavailable-retry-safe-for-at-most-once.md)); nothing here weakens a delivery, safety or security guarantee.

## Decision

- **What the pacing bounds.** Pacing touches admissions only. The renewals of leases, the completions of attempts and the claims never pass through the admission queue and are never counted against the admission cap. What is bounded is: at most `node.admission_max_in_flight` admission tries are in flight to the Backend; at most `node.admission_queue_bound` admissions wait; every other admission is refused before any Backend command. A burst therefore creates at most the cap plus the queue bound of admissions, and the transport sees at most the cap of admission commands ahead of a renewal.
- **What it does not bound.** The follow-up commands of an admitted call (opening, dispatch, claim and the rest) are not counted against the cap, and the transport is shared: the Postgres pool (`pool_size`, 16 by default) and the multiplexed Redis connections carry admissions, renewals, completions and claims alike. A renewal never waits behind the queue, but it can wait behind admission commands already on a shared connection, so an operator keeps `admission_max_in_flight` under the Backend's `pool_size`. Reserving transport for renewals, completions and claims is a deferral; the measurement at the end of the milestone shows whether the scoped guarantee suffices, and the pull request flags this for the maintainer.
- **A bounded First-In-First-Out admission queue per node.** An admission that arrives when `node.admission_queue_bound` admissions already wait is refused at enqueue. An admission is refused at dequeue, before any Backend command, when its deadline has passed; it is also refused the moment its deadline passes while it waits, as it leaves the queue and holds nothing. Admissions are peers: arrival order is the only fairness. No service time is estimated: "the deadline cannot be met" means "the deadline has passed", because predicting more needs a throughput model that this milestone does not build.
- **An in-flight cap.** At most `node.admission_max_in_flight` admission tries of a node are in flight to the Backend, from the first try to the end of the last: an admission keeps its slot through the retries and the backoff its policy asks for. The queue feeds the gap when an admission ends.
- **Order of refusals.** The check of ADR 1222 runs first, before enqueue: a node whose Backend stopped confirming refuses at once and lets no call age in the queue; a call it refuses occupies no slot and no place in the queue. It runs again when a queued admission is handed its place, before any Backend command, so a call that waited through the Backend's stopping is refused `BACKEND_NOT_CONFIRMING`. The probe of ADR 1222 goes past the queue and the cap, since it exists to reach the Backend. Then the queue, then the deadline at dequeue, and a call with no time left once it holds its place is refused `ADMISSION_DEADLINE_PASSED`.
- **Reasons.** The refusal has one outcome and names its reason in `detail_code`, in the metric and in the log: `BACKEND_NOT_CONFIRMING` (metric reason `backend_unconfirmed`), `ADMISSION_QUEUE_FULL` (`queue_full`) and `ADMISSION_DEADLINE_PASSED` (`deadline_passed`).
- **Config keys, per node.** `node.admission_queue_bound`, default 8192, and `node.admission_max_in_flight`, default 128. Both must be at least 1: a node must be able to hold a burst briefly, and refusing every admission is what ADR 1222 does, not a setting of this knob. They are independent: a bound under the cap is allowed. 128 is of the order of the Backend pipeline depth the adapters sustain, small enough that the refusals of a burst come fast and large enough not to throttle the steady state.
- **Metrics.** `ostrel_admission_queue_depth` (gauge: the admissions waiting), `ostrel_admission_queue_wait_seconds` (histogram of the time admissions waited, on the node's clock: it records only admissions that actually waited, whether they left the queue admitted, refused at dequeue or refused when their deadline passed; an admission refused at the door, never queued, and one dropped while it waited are not in it) and `ostrel_admission_refusals_total` labelled `reason` (the three reasons above). A refusal is also counted in `ostrel_calls_total` as every `UNAVAILABLE` admission is, and is said in the log at warn level, once an interval per reason with the count left unsaid, as the refusal of ADR 1222 is.
- The refusal carries no `retry_after`, as the refusal of ADR 1222 does not.
- Pacing is in the core and the node's wiring. The Backend port, its adapters and its conformance are untouched.

## Consequences

A burst beyond what a node takes is refused in microseconds, `executed: NO`, instead of aging in front of a saturated Backend, and calls already running keep their renewals. The cost is that an admission may wait in the queue for the time the cap and the Backend need to serve the ones before it, which is bounded by its own deadline.

An admission that holds its slot across retries and backoff keeps others waiting while it backs off; the backoff is bounded by the call's deadline and by the retry policy, and a slot taken per try would let an admission in the middle of its retries be refused as queue full, which is worse.

Not estimating service time means a call that can no longer finish is still sent when its deadline has not passed; the Backend refuses it by its own deadline.

## Alternatives considered

- **Reserved shares of one budget for renewals, completions and claims.** Deferred rather than rejected ([the deferred issue](https://github.com/naharoo/ostrel/issues/139)): reserving transport for them (a pool of their own, or a share of the connections) is the way to bound what the cap leaves open, and is built only if the measurement shows the cap alone does not suffice.
- **Refusing at enqueue by an estimate of the time to serve.** Rejected: it needs a throughput model, and a wrong estimate refuses a call the Backend would have served.
- **Priority between admissions.** Rejected: admissions are peers.
- **A per-op or per-tenant queue.** Rejected: the scarce thing is the node's share of the Backend, not an op's.
