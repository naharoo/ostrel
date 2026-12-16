# 0066. Expiry, sweeping, results and notifications in the Backend

- Status: Accepted; amended by [0069](0069-redis-expiry-sweeping-results-notifications-and-calls.md). Amended by [0409](0409-the-adapters-are-given-the-retained-count-and-the-one-summed-age-at-construction.md)
- Date: 2026-12-03

## Context

[§19.1](../spec/19-backend-abstraction.md) makes lazy expiry the rule for correctness and claimable expiry entries the way expiries cause actions. [§19.4](../spec/19-backend-abstraction.md) and [§22.2–§22.4](../spec/22-clustering-reapers.md) describe claiming, acking, sweeping and notifications from the nodes' side. [§11.5](../spec/11-call-lifecycle.md) step 4 gives the queue expiry's outcome and its precedence over the deadline. The [conformance catalogue](../spec/f-conformance-catalogue.md) names F59–F68, F73, F99 and F103 by title only. [ADR 0059](0059-completion-resolution-progress-and-cancel-in-the-backend.md) left `resolve(QueueExpired)`, `ack_expired`, `sweep`, `unsubscribe`, `notify`, `result` and a completed call's `expires_at` to this work. Several behaviours both adapters must share are left open:

- how the core passes a queue expiry's outcome;
- what a completed call keeps, and until when;
- what each sweep kind deletes, and how many per call;
- what `notify` accepts;
- what `unsubscribe` means when a node has several subscriptions.

## Decision

**Queue expiry (maintainer decision).** `ResolveReason::QueueExpired` carries an `outcome`, as `Fail` does. The core decides `OVERLOADED` when a group the invocation may go to has live registrations, else `NO_RESPONDERS`, and computes `Next` from that code. [§11.5](../spec/11-call-lifecycle.md)'s general rule routes pre-claim outcomes through `Fail`. Its step 4 has `resolve(QueueExpired)` defer to the deadline, but the variant had no outcome.

- `QueueExpired` takes the attempt the invocation delivers as its target and `Next::Final` (or a retry continuation, from M2).
- Another target, `Next::Stop`, or an outcome other than `OVERLOADED` or `NO_RESPONDERS` is `Invalid`.
- It applies only to the current attempt of a `QUEUED` call, once that invocation's queue expiry has come, and only while Backend time is before the call's deadline. Otherwise it is `Stale`, and the reaper acks the entry and leaves the outcome to the deadline handling.
- Applied, it completes the call with the core's outcome, executed `NO`, the dispatched attempt counted. It deletes the invocation and the call's `Queue`, `Dispatch` and `CallDeadline` entries, and publishes `CallChanged{COMPLETED}`.

**Acking.** `ack_expired(kind, ids)` removes the entries of `kind` with those ids, claimed or not. Unknown ids, ids of another kind and an empty list change nothing, so an ack retried after a lost reply is harmless. Acking acts on no subject. An entry the Backend schedules again later, such as a node heartbeating again, is a new entry.

**Result retention and lazy expiry of calls.**

- Every completion sets `CallRecord::expires_at` to `completed_at + result_retention`, from the policy snapshot. Without dedup in M1 there is no dedup window to extend it.
- A retention that would end beyond the `Ts` range never expires.
- With a retention of zero, the call expires as it completes.
- A completed call keeps a `StoredResult` for attachments: its final outcome, with the response payload of an `OK` (a declared error travels in the outcome). `result` returns it; an unknown, unfinished or expired call has none.
- From `expires_at` on, every method treats the call as absent, without a sweep: `call` and `result` return none, `complete` is `Gone`, `cancel` is `NotFound`, `resolve` and `dispatch` are `Stale`, `progress` is `Gone`. Its call id is admitted again as a new call.

**Sweeping.** `sweep(kind, batch)` deletes up to `batch` records of `kind` that have expired by Backend time and returns how many it deleted; a `batch` of 0 is `Invalid`. Sweeping is only an optimisation, as every read already treats expired records as absent.

- `Calls` deletes expired calls, and `Results` drops the stored results of expired calls; each kind counts only its own records. The call record and its result share one expiry, as the M1 call has no separate retention for its metadata.
- `Registrations` deletes registrations whose lease has ended and publishes `MembershipChanged` for each of their ops: nobody was told when the lease ended. `deregister` of such a registration publishes nothing, as before.
- `Nodes` deletes nodes whose lease has ended and leaves their `NodeLease` entries to the reaper.
- The in-memory Backend refuses calls that would create Dedup Records, stream channels or quota keys, and does not store DEKs or audit events yet. Sweeping those kinds deletes nothing and returns 0.
- `Revisions` needs the registry's retention (`registry.retained_revisions` and the age rule of [§9.3](../spec/09-registry.md)), which `sweep` is not given. The in-memory Backend fails it with `BackendError::Internal` whose source is `MemoryBackendError::Unsupported { feature: RevisionRetention }`, rather than claiming to have swept.

**Notifications.**

- `Channel::carries(event)` is the one rule saying which events each channel carries:
  - `ContractsChanged` on `contracts`, `MembershipChanged` on `membership`;
  - `Enqueued` on the queue of its op and queue group;
  - `CallChanged` and `StreamActivity` on the call's own channel;
  - `CancelAttempt` on any node channel.
- `notify(channel, event)` publishes an event its channel carries to every open subscription of the channel, and is `Invalid` for any other event.
- `unsubscribe(channels)` stops delivering those channels to every open subscription of this Backend handle. The subscriptions keep their other channels and the events already delivered. This matches a node's single pub/sub connection on Redis. A later `subscribe` receives the channels again. Unsubscribing from no channel is `Invalid`.

**Expiry of calls on Redis.** The Redis adapter stores and returns a completed call's `expires_at` now; its lazy expiry, `sweep`, `result`, `ack_expired`, `notify`, `unsubscribe` and `resolve(QueueExpired)` come with the Redis expiry work.

- `admit` stores the call's `result_retention` in microseconds in the call hash [SD]. A retention of any length is accepted.
- The shared call library's `complete_call`, the one place a call completes, sets the hash's `expires_at` to completion time plus the retention [SD].
- Scripts hold times exactly only up to 2^53 µs, as for deadlines, leases and timers. An expiry beyond that is not stored, and the call never expires, as one beyond the `Ts` range never does in the in-memory Backend.
- `call` returns the stored `expires_at`.
- No native TTL is set on a completed call yet; that comes with Redis lazy expiry and sweeping.

This replaces what [ADR 0055](0055-admission-dispatch-and-claim-in-the-backend.md) and [ADR 0064](0064-redis-admission-dispatch-and-claim.md) said about `expires_at` staying unset on completion.

**Listing calls.** The registry's rpc-removal rule ([§9.5](../spec/09-registry.md)) asks at push time whether an op still has a non-terminal call, so `calls` is needed in M1.

- `CallFilter::state` is an `Option<StateFilter>` instead of an `Option<CallState>`, amending [ADR 0046](0046-backend-port-types.md); the spec names only the `calls` signature, so this is a port detail [SD]. `StateFilter::Is(state)` matches one state and `StateFilter::NonTerminal` every state that is not terminal, so one listing with a limit of one answers the push-time question atomically. Which states are terminal has one home, `CallState::is_terminal`: only `COMPLETED`.
- `calls(filter, page)` lists the calls matching every field of the filter (op, client id, tenant, state), ordered by call id, skipping calls that have expired by Backend time. A `CallSummary` carries the call's op, state, tenant, scope, client id, admission time, deadline and final outcome.
- A page's cursor is the call id of its last item, given only when more calls match after it. Any call id is a position to resume after, listed or not; a cursor that is no call id is `Invalid`, as for `registrations`.
- The Redis adapter does not implement `calls` yet, and its conformance list does not name F129–F131; the Redis expiry work adds both.

**What the in-memory Backend leaves unimplemented.** With this, every method the core loop needs is implemented. The methods that still fail with `MemoryBackendError::NotImplemented` are exactly those beyond it:

- `wait` and `dedup_record`: waiting and dedup, M2;
- `grant`, `stream_state`, `append` and `read`: streams, M3;
- `put_dek`, `dek`, `append_audit` and `audit`: payload encryption and audit, M5.

**Catalogue.** F126–F128 specify queue expiry resolution, result retention with `result`, and `notify` with `unsubscribe`; F129–F131 the calls listing by filter, by non-terminal state and in pages. F103 covers the `Queue` half of its title. The `Wait` half needs `wait`, which comes with waiting in M2.

## Consequences

- Both adapters share one reading of acks, sweeps, lazy expiry of calls, stored results and notifications. The Redis scripts must:
  - check the queue expiry against the deadline;
  - set `expires_at` and keep the stored result at completion;
  - publish `MembershipChanged` when sweeping registrations;
  - validate `notify` with `Channel::carries`.
- The core's `Queue` reaper passes the outcome it decided and acks when the resolution is `Stale`. Its sweepers must expect the in-memory Backend to refuse `Revisions`.
- A call with a `result_retention` of zero vanishes as it completes, so an attachment that reads it after `CallChanged{COMPLETED}` finds `NOT_FOUND`. Nothing in M1 rejects such a policy.
- `RESULT_EXPIRED` for an elapsed retention cannot occur while the call record and its result expire together. It needs the record to outlive its payloads ([§27.5](../spec/27-payload-encryption.md)), which no setting provides yet.

## Alternatives considered

- **The Backend picks `OVERLOADED` or `NO_RESPONDERS` itself**: rejected by the maintainer. The core needs the code to decide `Next`, and the two could disagree when membership changes between them.
- **`Fail{outcome}` on the queued attempt**: rejected. `Fail` of an attempt would then take two meanings, and `QueueExpired` would go unused.
- **Sweeping revisions by a fixed retention in the in-memory Backend**: rejected. It would invent a registry setting the Backend is never given.
- **Ending a subscription when its last channel is unsubscribed**: rejected. A subscriber holding the stream would read a closed subscription as a lost Backend.
