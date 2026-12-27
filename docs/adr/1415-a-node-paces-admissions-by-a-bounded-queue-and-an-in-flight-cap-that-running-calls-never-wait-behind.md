# 1415. A node paces admissions by a bounded queue and an in-flight cap that running calls never wait behind

- Status: Accepted
- Date: 2026-12-27

## Context

A burst of admissions larger than a Backend can take at once ends every admission of the burst late, and the calls already running share the same Backend: their renewals, completions and claims queue behind the admissions and a running call can be lost ([ADR 1222](1222-a-node-whose-backend-stopped-confirming-admissions-refuses-them-ahead-of-it-and-probes-once-an-interval.md) refuses only once the Backend has already stopped confirming). The roadmap of M13 asks for admission pacing: a bounded queue of admissions in each node, a cap on admissions in flight to the Backend, and a refusal `UNAVAILABLE` with `executed: NO`, before any Backend command, where the queue is full or the deadline of the call cannot be met. The planning round with the maintainer was replaced by the orchestrator, because the run is unattended; every point below is listed for the maintainer to confirm in the pull request.

The spec is silent on pacing [SD]. The refusal is the same outcome ADR 1222 gives, `UNAVAILABLE` with `executed: NO`, which every caller already handles and may retry whatever the delivery ([ADR 0033](0033-unavailable-retry-safe-for-at-most-once.md)); nothing here weakens a delivery, safety or security guarantee.

## Decision

- **Two budgets, never shared.** Pacing touches admissions only. The renewals of leases, the completions of attempts and the claims go to the Backend on their own path: they never pass through the admission queue and are never counted against the admission cap. A burst of admissions therefore cannot take capacity from a running call, because there is no capacity in common to take.
- **A bounded First-In-First-Out admission queue per node.** An admission that arrives when `node.admission_queue_bound` admissions already wait is refused at enqueue. An admission is refused at dequeue, before any Backend command, when its deadline has passed; it is also refused the moment its deadline passes while it waits, as it leaves the queue and holds nothing. Admissions are peers: arrival order is the only fairness. No service time is estimated: "the deadline cannot be met" means "the deadline has passed", because predicting more needs a throughput model that this milestone does not build.
- **An in-flight cap.** At most `node.admission_max_in_flight` admissions of a node are with the Backend at once, from the first try to the end of the last: an admission keeps its slot through the retries and the backoff its policy asks for. The queue feeds the gap when an admission ends.
- **Order of refusals.** The check of ADR 1222 runs first, before enqueue: a node whose Backend stopped confirming refuses at once and lets no call age in the queue; a call it refuses occupies no slot and no place in the queue. Then the queue, then the deadline at dequeue.
- **Reasons.** The refusal has one outcome and names its reason in `detail_code`, in the metric and in the log: `BACKEND_NOT_CONFIRMING` (metric reason `backend_unconfirmed`), `ADMISSION_QUEUE_FULL` (`queue_full`) and `ADMISSION_DEADLINE_PASSED` (`deadline_passed`).
- **Config keys, per node.** `node.admission_queue_bound`, default 8192, and `node.admission_max_in_flight`, default 128. Both must be at least 1: a node must be able to hold a burst briefly, and refusing every admission is what ADR 1222 does, not a setting of this knob. They are independent: a bound under the cap is allowed. 128 is of the order of the Backend pipeline depth the adapters sustain, small enough that the refusals of a burst come fast and large enough not to throttle the steady state.
- **Metrics.** `ostrel_admission_queue_depth` (gauge: the admissions waiting), `ostrel_admission_queue_wait_seconds` (histogram of the time admissions waited, on the node's clock, for the ones that left the queue admitted or refused at dequeue) and `ostrel_admission_refusals_total` labelled `reason` (the three reasons above). A refusal is also counted in `ostrel_calls_total` as every `UNAVAILABLE` admission is.
- The refusal carries no `retry_after`, as the refusal of ADR 1222 does not.
- Pacing is in the core and the node's wiring. The Backend port, its adapters and its conformance are untouched.

## Consequences

A burst beyond what a node takes is refused in microseconds, `executed: NO`, instead of aging in front of a saturated Backend, and calls already running keep their renewals. The cost is that an admission may wait in the queue for the time the cap and the Backend need to serve the ones before it, which is bounded by its own deadline.

An admission that holds its slot across retries and backoff keeps others waiting while it backs off; the backoff is bounded by the call's deadline and by the retry policy, and a slot taken per try would let an admission in the middle of its retries be refused as queue full, which is worse.

Not estimating service time means a call that can no longer finish is still sent when its deadline has not passed; the Backend refuses it by its own deadline.

## Alternatives considered

- **Reserved shares of one budget for renewals, completions and claims.** Rejected: the guarantee depends on a schedule that every new kind of command has to keep; two budgets make it hold by structure.
- **Refusing at enqueue by an estimate of the time to serve.** Rejected: it needs a throughput model, and a wrong estimate refuses a call the Backend would have served.
- **Priority between admissions.** Rejected: admissions are peers.
- **A per-op or per-tenant queue.** Rejected: the scarce thing is the node's share of the Backend, not an op's.
