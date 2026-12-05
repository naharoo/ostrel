# 0098. Dedup Records are claimed by `admit` and settled by the call that owns them

- Status: Accepted
- Date: 2026-12-05

## Context

[§14](../spec/14-idempotency-dedup.md) says what a Dedup Record is and what each admission and each final outcome does to it. The port already carried a `DedupSpec` on a `NewCall`, the `Attached` and `Conflict` answers and `dedup_record`, but both adapters refused a call that claimed a key. Making them accept it leaves several questions the spec leaves to the implementation: where the rule from final outcome to record lives, what a size counts, what a replay of an attach is, how long an answer is kept, and what a stored Redis shape may change without a migration.

## Decision

**One rule, `RecordEffect::of`.** `ostrel-backend` decides what the final outcome of a call does to its record: an `OK` or a non-retryable declared error completes it, cached when the size of the result is within `max_cached_result_bytes`; every other code, a retryable declared error included, deletes it. `INCOMPLETE` completes it too, for M2-1b. The memory adapter calls the function. The Redis script cannot, so `settle_dedup` repeats the rule in Lua, in terms of what it knows: whether the responder's result won the call (`won`) and the code. For a unicast call the two agree, as `won` with `OK` or `APP_ERROR` is exactly an `OK` or non-retryable declared error; the conformance code F138 holds them together.

**A call is final when its attempt has ended.** A deadline or a cancel of a running call stops its attempt and leaves the call `RUNNING` with a pending outcome, so the record stays `IN_FLIGHT` through the stop, a duplicate attaches and starts nothing, a late `OK` completes it and an end by lost lease or acknowledgement releases it. No rule beyond the one above was needed.

**Size.** The size of an `OK` is the length of its response; of a declared error, the length of its encoded error as the responder sent it; any other result counts nothing. The adapter takes it from the result it is given (`AttemptResult::size`), and the node passes no size. A result over the limit completes the record with `cached` false. The Backend keeps the call's stored result, payload included, for the call's retention all the same: a duplicate is told `Attached{Completed{cached: false}}` and the core answers `RESULT_EXPIRED` from the flag. Whether the Backend should drop an uncached payload is F42's, with the size of a Broadcast's branch results, in M2-1b.

**Expiry.** A completed record expires at the later of the end of its window (from the admission) and the completion, and is absent exactly at that time. A call that completes after its window therefore leaves a record that is expired at once, and a duplicate of it is a new call. An `IN_FLIGHT` record has no expiry by time. A kept record keeps its call until the later of the call's result retention and the record's expiry, so a cached result is there for every duplicate the record attaches; a released record leaves the call's retention alone. A window that ends beyond the Backend's time range is `Invalid`, before anything is written.

**Replay of an attach.** An attach or a conflict is stored nowhere as a call, so a call id sent again after a lost answer has nothing to find. The Backend stores the answer under the call id until the deadline of the call it answered, the longest a sender can be waiting for it, and replays it with `made: Replay` and the record state it had then, not the state the record has moved to. Another request under the same call id is a `Conflict` of the call id, as for a call. The replay of a call that was admitted, which stage 1 left deriving `Replay` from the call record, keeps doing so: the call is there, and now also records the claim it was made with, so a call id sent again with another claim is a conflict of the call id too. Both adapters compare the whole call; Redis compares the record, deadline, grace, record name and request hash it stored.

**Racing admits.** One atomic step looks the record up, writes the call and claims the key, so of any number of parallel admits of one key exactly one makes a call (F141, 50 senders, on both adapters).

**`IN_FLIGHT` with no call.** The Redis Backend treats an `IN_FLIGHT` record whose call record is missing as absent (F86): in `admit` and in `dedup_record`, with a test of the adapter, as no conformance test can delete a call. The memory Backend never loses a call that is in flight, so it has no such case. `sweep(Dedup)` deletes expired completed records and expired answers; sweeping the `IN_FLIGHT` records of a lost call is a row of `DEFERRED.md`.

**The hash of a scope or a key** is the SHA-256 of its UTF-8 bytes, in one place (`dedup_hash`) that `DedupSpec::of`, `dedup_record` and both adapters share, which adds `sha2` to `ostrel-backend`. Hashes appear in Redis key names as lowercase hex.

**The stored shape** gains keys and fields only: `dedup:{op}:{scope_hash}:{key_hash}`, `dedup:expiry`, `admit:{call_id}` and the `dedup`, `request_hash`, `dedup_window` and `max_cached` fields of a call. A node of the previous version never admits a call that claims a key, so it never reads them, and ignores a call hash's extra fields. The layout version stays `1`, no migration is written and `ostrel migrate` is unchanged.

## Consequences

- `admit` for a call that claims a key can answer `Attached` and `Conflict`, and `dedup_record` reads a record, on both adapters. The core still refuses an op that sets a key (`supported_semantics`) until M2-2 lifts it.
- A call's result can outlive its retention by as long as its window: a window longer than the retention costs the Backend that storage.
- The record rule lives twice, in Rust and in Lua, and a change to either is a change to F138 first.
- Stage 3 (quotas) adds its checks around the dedup lookup in the same script, in the order the spec gives: a stored answer first, rate quotas, the lookup, concurrency quotas.

## Alternatives considered

- **The core passes the result size with each completion.** Rejected: it would make every caller of `complete` compute what the Backend already holds, and could disagree with the result the Backend stored.
- **Settle the record where each transition ends a call.** Rejected: the memory Backend completes a call in five places and the Redis scripts in three. One hook where a call's completion is applied, and `complete_call` in Lua, cannot be forgotten by a new transition.
- **Keep an answer as long as a call's result retention.** Rejected: a sender is not waiting for it after its own deadline, and a day's worth of answers for a hot key is what the retention would cost.
- **Drop the payload of an uncached result at completion.** Left to F42, which owns the size limit.
