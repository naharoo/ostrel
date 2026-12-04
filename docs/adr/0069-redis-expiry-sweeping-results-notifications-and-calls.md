# 0069. Redis expiry, sweeping, results, notifications and calls

- Status: Proposed
- Date: 2026-12-03

## Context

[ADR 0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md) fixed, for both adapters, what acking, sweeping, lazy expiry of calls, stored results, `resolve(QueueExpired)`, `notify`, `unsubscribe` and the `calls` listing do, and listed what the Redis scripts must do. The Redis adapter must now pass every M1 catalogue entry on Redis 7.0, Valkey 7.2 and Redis over TLS, through the full `run_conformance!(factory)`. [§21.3](../spec/21-backend-redis.md) names `P call:{call_id}:result` and the native TTLs of completed calls and registrations, but no index a sweep could find expired records by, no field a listing could filter calls on without decoding the opaque `init` blob, and nothing about the pub/sub connection dropping. [§21.1](../spec/21-backend-redis.md) names one pub/sub connection, while `backend.redis.pubsub_connections` ([§7](../spec/07-configuration.md)) defaults to 1 and was not read. The maintainer approved two choices this work had to make: the node's pub/sub connections follow that setting instead of one, and registration hashes keep their native expiry at the lease end, with an index so the sweep still announces the membership change.

## Decision

**Rust decides, Lua applies**, as in [ADR 0067](0067-redis-completion-resolution-progress-and-cancel.md). Rust checks a sweep's batch and kind, a queue expiry's target, continuation and outcome (`OVERLOADED` or `NO_RESPONDERS`, with the in-memory Backend's message), a `notify` against `Channel::carries`, an `unsubscribe` of no channel and a listing's cursor, and passes scripts what they store or compare. `QueueExpired` is no longer `NotImplemented`.

**Stored results** [SD]. The shared `complete_call` writes `P call:{call_id}:result`: the response payload of a winning `OK`, which `complete` now passes after the result's attempt outcomes, else empty. A completed call always has one, as in the in-memory Backend. `result` reads the call's `outcome` with it, and is absent for an unknown, unfinished or expired call, or when the key is gone.

**Lazy expiry.** Every script that loads a call treats one whose `expires_at` has come as absent: `call` and `result` return none, `complete` is `Gone`, `cancel` `NotFound`, `resolve` `Stale`, `progress` `Gone`, and `dispatch` and `claim` already ignore a completed call. `admit` of an expired call's id deletes its keys and index entries and admits a new call.

**Native expiry.** Under Redis time, the call hash and its result key get `PEXPIREAT` at `expires_at`, so a call vanishes even when nobody sweeps. Under the `test-clock` feature nothing expires natively, as before.

**Indexes for sweeping** [SD]. Each sweep reads an index scored by expiry time, so it takes at most its batch without scanning:

- `P calls:expiry` and `P results:expiry`: completed call id → `expires_at`, written at completion when the call ever expires. `sweep_calls` deletes up to a batch of expired calls (hash, result key, and their `calls`, `calls:done` and both expiry entries); `sweep_results` deletes only the result keys and `results:expiry` entries. A calls sweep removes the result too, so a later results sweep finds nothing, as in the in-memory Backend.
- `P regs:expiry`: `reg_id` → lease end, kept by `register`, `renew` and `deregister`; and `P regs:membership`: `reg_id` → JSON `[group, [op…]]`. `sweep_registrations` deletes each expired registration's hash, listing entry, members entries and index entries, and publishes `MembershipChanged` for each op.
- **Registration hashes keep their native expiry at the lease end (maintainer decision).** [§21.3](../spec/21-backend-redis.md) requires it, so Redis may delete a registration's hash before the sweep that would announce its membership change reaches it; the group and ops in `regs:membership` still let the sweep remove the members entries and publish.
- `sweep_nodes` reads the existing `P nodes` zset and deletes dead nodes' hashes and entries, leaving `NodeLease` entries to the reaper.
- A sweep reports how many index entries it removed: each stands for one expired record, which the sweep deleted unless Redis's native expiry deleted it first.
- `Revisions` fails as `Internal` with `RedisBackendError::Unsupported { feature: RevisionRetention }`; `Dedup`, `Streams`, `Quotas`, `Deks` and `Audit` delete nothing without a round trip, as the adapter refuses the calls that would create them or does not store them yet.

**Acking.** `ack_expired` removes the given ids from `P exp:{kind}`; no ids makes no round trip.

**Queue expiry.** `resolve` with `queue_expired` applies only to the current attempt of a `QUEUED` call with a queued invocation, from the invocation's `expires_at` on and while Backend time is before the deadline; then it completes the call through `complete_call` with the core's outcome. Otherwise it is `Stale`.

**Listing calls** [SD].

- `admit` stores the record's `tenant`, `scope` and `client_id` as text fields of the call hash, as scripts cannot read the encoded record.
- `P calls` holds every call id, all scored 0, so `ZRANGEBYLEX` lists them in call id order, which is the order of their UUIDs and of `CallId`'s `Ord`. `admit` adds a call; `sweep_calls` and the purge of an expired call remove it.
- Rust passes the cursor's call id, one more than the page limit, the op, the client and tenant each as a presence flag and a value (an empty tenant is a value), and the names of the matching states, none meaning any state. Which states match comes from `StateFilter::matches` and `CallState::is_terminal`; the state spellings come from `call_record::state_name`, the one Rust home of stored state names, so Lua holds no rule about terminal states.
- When no matching state is terminal, the script reads only `P calls:active`, the calls not completed, ordered by call id byte by byte (Lua compares strings by the server's locale), so the registry's push-time question costs the in-flight calls, not every call kept. Otherwise it reads `P calls` in chunks of 100 after the cursor.
- A row is the call id, op, state, tenant, scope, client id, admission time, deadline and outcome; expired and missing calls are skipped. A page with more calls after it hands out its last call id as the cursor; a cursor that is no call id is `Invalid`.

**Notifications.**

- `notify` encodes the event as scripts publish it (a JSON object of text fields tagged by `event`), the one encoder beside the one decoder, and publishes it on the command pool. `StreamActivity` carries `call_id` and `direction` (`up` or `down`, as the stream keys spell it) [SD].
- `unsubscribe` removes the channels from every open subscription and sends `UNSUBSCRIBE`. Subscribing, unsubscribing and resubscribing take turns on one lock, so the channels Redis delivers are always those the subscriptions hold.
- **The number of pub/sub connections follows `backend.redis.pubsub_connections` (maintainer decision).** [§21.1](../spec/21-backend-redis.md) named one connection without [SD]; the node opens as many as the setting says, and each Redis channel is subscribed on the one its name's FNV-1a hash picks [SD]. `RedisSettings::new` defaults to one; `with_pubsub_connections` sets it.
- A pub/sub connection that drops (Redis restart, failover, `CLIENT KILL`, network) is reopened by a task the Backend owns and aborts when dropped, and subscribes again to every channel an open subscription holds. The first attempt is immediate, later ones wait 100 ms, doubling up to 5 s [SD]. A drop is logged at WARN, each failed reopen at WARN with its error and delay, the reopen at INFO. Events published while a connection is down are lost; notifications are hints and nodes converge by polling ([§19.1](../spec/19-backend-abstraction.md) rule 7). Each opened connection is numbered, so the drop of one already replaced does not reopen the current one.

**What the Redis Backend leaves unimplemented** is now exactly the in-memory Backend's list: `wait`, `dedup_record`, `grant`, `stream_state`, `append`, `read`, `put_dek`, `dek`, `append_audit` and `audit`. None of them has an entry in M1's conformance suite.

This amends [ADR 0058](0058-redis-contracts-nodes-and-membership.md) (`pubsub_connections` is read), [ADR 0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md) (no native TTL on completed calls yet; Redis `calls` left to this work) and [ADR 0067](0067-redis-completion-resolution-progress-and-cancel.md) (`QueueExpired` stays `NotImplemented`).

## Consequences

- The Redis adapter passes the full M1 conformance suite on Redis 7.0, Valkey 7.2 and Redis over TLS; the named list in its conformance test is gone.
- A completed call costs one more key and two index entries, a registration two index entries, and a call three text fields and a listing entry.
- Every completion writes the response payload once more, into the result key; the `init` blob still holds the request, which [§27.5](../spec/27-payload-encryption.md) deletes once payload retention arrives.
- A listing of every call scans `P calls` from the cursor, filtering in Lua; with many kept calls and a selective filter one page may read many hashes. The non-terminal listing reads only active calls.
- A node keeps `pubsub_connections` connections and as many reopening tasks; a dropped connection loses the events published until it is subscribed again.
- Spellings of event names and fields exist in Lua and Rust; the conformance suite and the Redis-backed unit tests hold them in agreement.

## Alternatives considered

- **Scanning `P regs` and `P calls:done` to sweep**: rejected; a sweep would read every registration or kept call to find a batch of expired ones.
- **Dropping the native TTL of registration hashes so the sweep always finds them**: rejected; [§21.3](../spec/21-backend-redis.md) requires it (a maintainer decision), and `regs:membership` keeps what the sweep needs.
- **Filtering the calls listing in Rust**: rejected; a page could not be cut atomically in the script, and the push-time question must be one atomic read.
- **`ConnectionManager` with automatic resubscription**: rejected as in [ADR 0053](0053-redis-adapter-foundation.md); it reconnects to the address it first resolved, so behind Sentinel it would not follow a failover.
