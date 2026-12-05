# 0067. Redis completion, resolution, progress and cancel

- Status: Accepted; amended by [0069](0069-redis-expiry-sweeping-results-notifications-and-calls.md)
- Date: 2026-12-03

## Context

The Redis adapter must implement `complete`, `resolve` (every M1 reason), `progress` and `cancel` with the behaviour [ADR 0059](0059-completion-resolution-progress-and-cancel-in-the-backend.md) fixed for the in-memory Backend, so that it passes F34, F36, F39, F40, F43–F47, F78, F81, F89, F102, F105 and F119–F125 on Redis 7.0 and Valkey 7.2. [ADR 0064](0064-redis-admission-dispatch-and-claim.md) left every resolution but the deadline of an unclaimed call `NotImplemented` and stored an outcome as JSON of `code`, `executed`, `attempts` only. [§21.3](../spec/21-backend-redis.md) names `stop_grace` and `cancel` as call fields but not their form, and says nothing of where a pending outcome, a stopping mark, an attempt's end, a progress report, the deadline having been applied, or the result an exact replay is compared with are kept. [§21.2](../spec/21-backend-redis.md) requires opaque blobs to be stored as fields scripts never parse; an outcome's details include the `AppError` whose `payload` is user data.

## Decision

**Rust decides, Lua applies.** Everything that does not depend on stored state is decided in Rust before a script runs, with the same rules and messages as the in-memory Backend: which reason takes which target and continuation, which outcome codes the core may decide, the unsupported features (`Retries`, `Waiting`, `Broadcast`, `Streams`, `Dedup` as `RedisBackendError::Unsupported`; `QueueExpired` stays `NotImplemented`), lease ttls, cancel reason length, and reading a declared error from its `AppErrorBlob` (refused as `Invalid` when malformed). Rust passes scripts the spellings they store or send: the outcome code and execution of every outcome by proto name, the stop reasons (`DEADLINE`, `ATTEMPT_TIMEOUT`, `PROGRESS_TIMEOUT`, a failure's code name, a cancel's reason), and for a result both the attempt outcome it makes while the attempt runs and the one once it is stopping (only `Cancelled` differs: `RESPONDER_FAILED/UNREQUESTED_CANCEL` versus `CANCELLED`) and whether it wins. Scripts apply first-wins, stopping and pending outcomes against the stored state, compute a call outcome's `attempts` (none before the first dispatch, else `current_attempt`) and `executed` (`YES` when a result won, else `UNKNOWN` when an attempt may have run its handler, a live one included, else `NO`), and the call id is added when Rust reads the outcome.

**Outcome details.** An outcome's details (`reject_reason`, `app_error`, `detail`, `detail_code`, `retry_after`) are passed and stored as one encoded `Outcome` holding only them, in the outcome JSON's `details` field, absent when empty. Scripts never parse it; Rust decodes it when reading. JSON keeps arbitrary bytes exact through Redis's `cjson` (control bytes are escaped, the rest copied), which a test with every byte value in a declared error's payload holds.

**Stored state** [SD], all in `P call:{call_id}`:

- `stop_grace` (µs) from the record's `stop_grace_ms`, absent when zero; a stop grace ending beyond 2^53 µs schedules no `StopGrace` entry and never ends, as an attempt timer does in ADR 0064.
- `br:{branch}:pending`: the pending outcome JSON; `yields_to_cancel` `1` marks one set by an attempt or progress timeout, which an explicit cancel replaces.
- `deadline_applied` `1` once the deadline stopped a running call, so applying it again is `Stale` although the call is not completed.
- `cancel`: JSON of `requested_at`, `reason`, `by`.
- `progress`: the latest progress report, an encoded `Progress` (a report of default fields encodes to nothing, so `progress` sends whether an entry carries a report apart from the report).
- In the attempt JSON: `stopping` (`reason`, `since`), `progress_from` (when the latest report came; the claim time until then), `outcome` (an attempt outcome: `code`, `executed`, `details`, no `attempts`), `ended_at`, and `accepted`.

**Exact replays.** Rust encodes a result as every field length-prefixed, so two results share an encoding only when equal; the `complete` script stores `redis.sha1hex` of it as the attempt's `accepted` and returns `accepted` again for an equal result, whenever it comes. Every accepted result is final without retries, so the original completion is `Accepted { is_final: true }`. Storing a digest rather than the result keeps a result's bytes out of the call hash until result retention stores them once.

**Scripts.** `complete`, `resolve`, `progress` and `cancel` share a call library in the shared Lua prelude: loading a unicast call and its claimed attempts, `executed` and `attempts` of a call outcome, completing a call (its queued invocation, `Dispatch` and `CallDeadline` entries removed, `calls:active` → `calls:done`, `CallChanged{COMPLETED}`), ending an attempt (its `AttemptLease`, `AttemptTimeout`, `Progress` and `StopGrace` entries removed), offering a pending outcome, and stopping live attempts (`AttemptTimeout` and `Progress` removed, `StopGrace` scheduled, `CancelAttempt` published on `P node:{node_id}` with `call_id`, `branch`, `attempt`, `reason`, then `CallChanged{RUNNING}`). `resolve` takes one of `deadline`, `fail_call`, `attempt_lost`, `stop_grace_ended`, `fail_attempt`, `attempt_timed_out` and `progress_missed`, with its outcome and stop reason. `progress` checks every entry's lease end against 2^53 µs before renewing anything and names the first entry beyond it. The `call` read returns the new fields appended to its reply.

## Consequences

- The Redis adapter passes the 21 catalogue entries of ADR 0059 on Redis 7.0 and Valkey 7.2, and the two Backends store the same outcomes, stops and pending outcomes.
- The [§12.5](../spec/12-outcomes.md) `executed` rule and first-wins exist in Lua as well as in the in-memory Backend; the conformance suite holds them in agreement.
- A call hash grows by a few fields per call; an exact replay costs one SHA-1 per `complete`.
- With retries, a non-final acceptance must be stored beside `accepted`, and `attempts_made`, ending an attempt and the pending outcome must consider non-current attempts.

## Alternatives considered

- **Storing outcome details as separate hash fields**: rejected; four outcomes per call (call, branch, pending, each attempt) would multiply fields, and the encoded `Outcome` already holds them.
- **Base64 or hex encoding the details in Rust**: rejected; `cjson` keeps bytes exact, and decoding stays in Rust either way.
- **Storing the accepted result for replay comparison**: rejected; it copies every result into the call hash for a comparison a digest decides.
- **Taking the stopping and running attempt outcomes from the script**: rejected; it would put the `UNREQUESTED_CANCEL` rule in Lua, where Rust can pass both.
