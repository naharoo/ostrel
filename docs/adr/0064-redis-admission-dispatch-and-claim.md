# 0064. Redis admission, dispatch and claim

- Status: Proposed; amended by [0067](0067-redis-completion-resolution-progress-and-cancel.md), [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md)
- Date: 2026-12-03

## Context

The Redis adapter must implement `admit`, `dispatch`, `claim_invocations`, `call` and the deadline of an unclaimed call with the behaviour [ADR 0055](0055-admission-dispatch-and-claim-in-the-backend.md) fixed for the in-memory Backend, so that it passes the same conformance entries (F17, F25–F27, F31–F33, F72, F74, F76, F80, F115–F118) on Redis 7.0 and Valkey 7.2. [§21.3](../spec/21-backend-redis.md) names the keys (`call:{call_id}`, `inv:{inv_id}`, `q:{op}:{group}`, `claim:{claim_id}`, `admit:{call_id}`, `calls:active`, `calls:done`) but not the fields of the call hash, the form of an `inv_id`, or what a stored claim holds; [§21.4](../spec/21-backend-redis.md) gives the script steps, some of which serve features M1 refuses (deduplication, quotas, group limits, the unassigned queue, `avoid_session`, streaming). [ADR 0058](0058-redis-contracts-nodes-and-membership.md) set the script structure: scripts name their keys through the shared Lua library, numbers stay within 2^53, notifications are JSON objects of text fields.

## Decision

**Call hash.** `admit` stores the call in `P call:{call_id}`: `op`, `init` (the encoded `CallRecordInit`, opaque to scripts), `admitted_at`, `deadline`, `dispatch_grace`, the policy's `attempt_timeout` and `progress_interval` in µs (absent when unset; the claim script reads them to schedule attempt entries), `state`, and per branch `br:{branch}:state`, `:current_attempt`, `:retries`, `:redeliveries`. A unicast call's one branch is the empty branch, as in expiry ids. While queued, the branch also holds `:inv` and `:group`, so the transition that ends the call finds its queued invocation. A claimed attempt is `att:{branch}:{n}`, JSON of text fields `group`, `reg_id`, `session`, `node`, `labels`, `claimed_at`, `lease_expires_at`; an outcome is JSON of `code`, `executed`, `attempts`. States and outcome codes are stored by their proto names (`QUEUED`, `DEADLINE_EXCEEDED`, `NO`), each read back in Rust in one place. The `call` read is a script that decodes this JSON, so Rust reads only script replies, never stored JSON.

**Admission and its replay.** The Rust side checks the call before any script runs, with the same rules and messages as the in-memory Backend, and additionally rejects a deadline beyond 2^53 µs as `Invalid`. A `call_id` stored already makes the script reply with the stored record, deadline and dispatch grace; Rust decodes the record and compares: equal is a replay (`Admitted`), anything else `Conflict`. Comparing decoded records rather than bytes keeps a replay a replay when a protobuf map field encodes in another order. Because the call is checked first, a reused `call_id` whose new record is invalid is `Invalid`, not `Conflict`; either way nothing changes. `admit` also adds the call to `calls:active`.

**`admit:{call_id}` waits for deduplication.** §21.4 stores every state-changing admission result in `admit:{call_id}` for 5 min. Without deduplication the only result is `Admitted`, which the call hash itself replays for as long as the call exists, longer than 5 min; the key is added with deduplication, whose `Attached` and `Conflict` results create no call hash.

**Invocation ids.** An `inv_id` is the next value of `P invs:seq`, printed as 16 zero-padded digits (2^53 has 16), so ids sort in the order they were issued. Queues are scored by enqueue time, and an equal time is broken by the id; a claim that compares the heads of several queues therefore takes the invocation enqueued first, even when the injected clock stands still. §21.3's per-node counter is replaced by this Backend-wide sequence, which orders invocations of different nodes too.

**Claim.** The script follows ADR 0055: only a live registration held by the claiming Session takes anything, in rounds of the oldest claimable head of each of its ops, oldest first; an invocation whose queue expiry has come stays queued. Each queue is read 32 entries at a time [SD] and the reading continues past the first window until a claimable invocation or the end of the queue, so a run of expired invocations never hides a claimable one. An invocation whose branch is no longer `QUEUED` at its attempt, or whose `inv` hash is gone, is stale: the claim deletes it and its `Queue` entry and moves on (§21.4), although every M1 transition that makes an invocation stale already deletes it. A claim stores `claim:{claim_id}` as JSON of the request (`reg_id`, session, node, `max`, lease ttl), `claimed_at`, `lease_expires_at` and the claimed `[call_id, branch, attempt]`; it is replayable while Backend time is less than 60 s after `claimed_at` (60 s is passed from Rust, its one home), and a replay rebuilds the invocations from the calls' stored records. The key also gets a native TTL at `claimed_at + 60 s` under Redis time. A claimed attempt's `AttemptTimeout` and `Progress` entries are scheduled from the stored timers unless they would end beyond 2^53 µs; a lease ending beyond it is `Invalid` and claims nothing.

**Deadline of an unclaimed call.** The `resolve` script implements only `resolve(Deadline, Call, Final)`; every other resolution, and the deadline of a call with a claimed attempt, stays `NotImplemented`. Completing the call also moves it from `calls:active` to `calls:done`. No native TTL is set on the completed call, as `expires_at` stays unset until sweeping exists (ADR 0055).

**Keys and channels scripts discover.** Rust passes the call id to every script, but the op of a dispatched call, the calls a claim takes and their attempts are known only inside the scripts. The shared Lua library therefore names the call and queue notification channels (`P call:{call_id}`, `P queue:{op}:{group}`), the `exp:{kind}` indexes these scripts use and the attempt expiry id `call_id|branch|attempt`, alongside the Rust spellings of the same names. The conformance suite holds the two in agreement: it subscribes through Rust's `Channel::name()` and claims expiry entries through Rust's `ExpiryKind` names and id parser.

**Unsupported features.** Deduplication, EXACT quotas, `group_max_in_flight`, Broadcast, the unassigned queue and `avoid_session` fail with `BackendError::Internal` whose source is `RedisBackendError::Unsupported { feature }`, checked before any script runs, as in the in-memory Backend. The `ginflight`, `calls:node` and unassigned-queue steps of §21.4 come with those features.

## Consequences

- The Redis adapter passes F17, F25–F27, F31–F33, F72, F74, F76, F80 and F115–F118 on Redis 7.0 and Valkey 7.2.
- A call record in Redis costs one hash per call plus one hash per queued invocation; `call` reads one call with one script.
- The completion work extends the same fields: `pending_outcome`, `stopping`, `ended_at` and `outcome` of attempts, and the cancel mark, go into the call hash and the attempt JSON.
- Spellings of channels, expiry kinds and the attempt id exist in Lua and Rust; a change to one is caught by the conformance suite, not by the compiler.

## Alternatives considered

- **Comparing the encoded record bytes in the script**: rejected; protobuf map fields (`group_max_in_flight.per_group`) encode in no fixed order, so a true replay could be reported as a conflict.
- **`call_id|branch|attempt` as the `inv_id`**: rejected; ties at one enqueue time would be broken by call id, which does not follow dispatch order.
- **Storing the full invocations in `claim:{claim_id}`**: rejected; it would copy every payload for 60 s. §21.3 stores ids.
- **Stopping the queue scan after the first 32 entries**: rejected; it could leave claimable invocations behind a run of expired ones, which the in-memory Backend never does.
