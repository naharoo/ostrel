# 0055. Admission, dispatch and claim in the Backend

- Status: Accepted; amended by [0059](0059-completion-resolution-progress-and-cancel-in-the-backend.md), [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md)
- Date: 2026-12-03

## Context

[§19.3](../spec/19-backend-abstraction.md) gives `admit`, `dispatch` and `claim_invocations` as signatures with comments, and [§11.5](../spec/11-call-lifecycle.md) the unicast dispatch algorithm. The [conformance catalogue](../spec/f-conformance-catalogue.md) names F17, F25–F27, F31–F33, F72, F74, F76 and F80 by title only. M1 calls are AT_MOST_ONCE unicast request-response with `wait_for_responder = 0` and no retries, dedup or quotas ([M1 scope interpretation](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M1.md)). Several behaviours both adapters must share are left open: where the `Dispatch` watchdog's time comes from, what admit checks, which targets dispatch rejects, how a claim chooses among queues, what a claim for a registration the claimer does not hold returns, and how long a claim is replayable.

## Decision

**Dispatch watchdog time.** `NewCall` carries `dispatch_grace: Duration` (`housekeeping.dispatch_grace`), and `admit` schedules the `Dispatch` entry at Backend `now + dispatch_grace`. The watchdog is relative to `admitted_at`, which only the Backend knows, so the core passes a duration as it does for lease ttls; the Backend applies it and decides nothing. A grace that is zero, not whole microseconds or beyond the `Ts` range is `Invalid`, like every other ttl ([ADR 0052](0052-contracts-nodes-and-membership-in-the-backend.md)).

**Admission.**

- `admit` stores the call `ADMITTED` with one unicast branch whose `current_attempt` is 1 and that has no attempts, `admitted_at` at Backend time, no `wait_until`, and creates the `Dispatch` and `CallDeadline` entries. It publishes nothing: no party waits for a call that does not exist yet.
- The record must describe the call it is admitted as: a record naming another `call_id` or op, revision 0, an unknown exchange pattern, no policy snapshot, an unknown dispatch, or a zero `attempt_timeout`/`progress_interval` is `Invalid`, and nothing is stored. The Backend reads these values later (to deliver invocations and schedule attempt entries), so it parses them once here.
- A replay is an `admit` with a `NewCall` equal to the admitted one: it returns `Admitted` and changes nothing, whatever the call's state now. An `admit` with an admitted `call_id` and any other content is `Conflict`, as a `reg_id` re-registered with another definition is.
- A deadline already passed is admitted; its `CallDeadline` entry is due at once. Deadlines are re-checked in the Backend, never rejected for clock skew.

**Dispatch.**

- `dispatch` of an `ADMITTED` unicast call into `Target::Group { branch: Unicast, group }` moves the call and its branch to `QUEUED` at the dispatched attempt, enqueues the invocation, removes the `Dispatch` entry, schedules a `Queue` entry at `queue_expires_at`, and publishes `Enqueued` on `queue:{op}:{group}` and `CallChanged{QUEUED}` on `call:{call_id}`. [§19.3](../spec/19-backend-abstraction.md) says transitions that change call state publish `CallChanged`; dispatch and claim do so too.
- An unknown call, or one in any other state, is `Stale`. A Broadcast target, a Broadcast branch, or a Collect Policy for a unicast call is `Invalid`, checked before the call is looked up.

**Claim.**

- A claim takes from the queues of the registration's ops in its group only if the registration is live and bound to the claiming Session; otherwise it takes nothing (an empty claim, not an error), as the Session learns that it lost the registration from `renew`.
- Fairness: invocations are taken in rounds. Each round takes the oldest claimable invocation of each of the registration's ops, oldest first, until `max` is reached. A busy op cannot starve another, and claims of one serve every op in turn of age. Age is enqueue order across all queues.
- An invocation whose queue expiry has come (`queue_expires_at ≤ now`) is not claimable and stays queued for its `Queue` reaper; claim does not resolve it.
- A claim moves the call and branch to `RUNNING`, records the attempt (group, reg_id, Session and labels of the registration, the claiming node, `claimed_at`, `lease_expires_at`), removes the `Queue` entry, schedules `AttemptLease` at the lease end, `AttemptTimeout` at `claimed_at + attempt_timeout` and `Progress` at `claimed_at + progress_interval` when the stored policy sets them, and publishes `CallChanged{RUNNING}`. An attempt timer that would end beyond the `Ts` range never comes due and gets no entry.
- `max` of 0 and an unusable `lease_ttl` are `Invalid`.
- A claim is replayable by `claim_id` for 60 s [SD] from when it was made, including a claim that took nothing: the replay returns the same invocations and changes nothing. A `claim_id` reused within that window for a different request is `Conflict`. After the window the `claim_id` is a new claim.

**Deadline of an unclaimed call.** `resolve(Deadline, Call, Final)` is `Stale` while Backend time is before the deadline and for an unknown or completed call. For a call none of whose attempts was claimed (`ADMITTED`, `QUEUED`) it completes the call and its branch `DEADLINE_EXCEEDED`, executed `NO`, `attempts` counting the dispatched attempts (0 before the first dispatch), deletes its queued invocation and its `Queue`, `Dispatch` and `CallDeadline` entries, and publishes `CallChanged{COMPLETED}`. A call with a claimed attempt is stopped instead ([§11.9](../spec/11-call-lifecycle.md)), which the completion, resolution and cancel work implements with the rest of `resolve`.

**In-memory Backend.**

- A transition that makes a queued invocation stale (completion, and later cancel and retries) deletes it, so a claim never meets a stale invocation and needs no stale check of its own.
- Methods and parameters beyond M1 fail loudly rather than being ignored: deduplication (`NewCall::dedup`), EXACT quotas, `group_max_in_flight` limits, Broadcast dispatch, the unassigned queue (`Target::Unassigned`) and `avoid_session` fail with `BackendError::Internal` whose source is `MemoryBackendError::Unsupported { feature }`. `Internal` is not retried. `wait` and the other `resolve` cases stay `NotImplemented`.
- `CallRecord::expires_at` stays unset on completion until sweeping and lazy expiry of call records are implemented.

**Catalogue.** F115–F118 specify the behaviours above that the earlier catalogue entries do not cover: admission rejections, dispatch preconditions and targets, claim scope and arguments, and the content of a claimed invocation and attempt.

## Consequences

- Both adapters share one reading of admission, dispatch and claim; the Redis scripts must order claims by rounds of op heads with a global enqueue order, keep claim results for 60 s by `claim_id`, and compare a replayed `admit` with the stored request.
- The core must pass `dispatch_grace` with every `admit`.
- An empty claim does not tell a Session that it lost its registration; `renew` does.
- Until the M2 features land, an in-memory Backend refuses calls that use them, so `ostrel dev` reports them as internal errors instead of silently dropping dedup, quotas or group limits.

## Alternatives considered

- **`NewCall::dispatch_at: Ts` computed by the core**: rejected; the watchdog is relative to Backend admission time, which the core only approximates.
- **Global FIFO across the registration's queues**: rejected; a claim of several invocations would take them all from the busiest op.
- **Rejecting a claim for a registration the Session does not hold**: rejected; it races with a resume that re-binds the registration, and `renew` already reports the loss.
- **Dropping invocations whose queue expiry has come at claim time**: rejected; the `Queue` reaper resolves them with the outcome [§11.5](../spec/11-call-lifecycle.md) prescribes (`OVERLOADED`/`NO_RESPONDERS`), which claim cannot decide.
