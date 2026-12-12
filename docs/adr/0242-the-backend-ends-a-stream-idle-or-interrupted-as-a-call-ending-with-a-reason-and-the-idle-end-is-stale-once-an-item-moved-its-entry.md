# 0242. The Backend ends a stream idle or interrupted as a call ending with a reason, and the idle end is stale once an item moved its entry

- Status: Accepted
- Date: 2026-12-12

## Context

[§22.2](../spec/22-clustering-reapers.md) has the `StreamIdle` reaper end a stream `DEADLINE_EXCEEDED/IDLE_TIMEOUT` with the responder's attempt stopping, and the `NodeLease` reaper end the streams of a dead node `STREAM_INTERRUPTED`. The port names the reasons (`ResolveReason::StreamIdle`, `StreamInterrupted`) and both adapters refused them. The stream is a call: ending it is the ending of a call whose attempt may be running, which [ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md) already describes (the attempt stops, the outcome is pending, the call completes when the attempt ends). A `Fail` of the call does that too, but it cannot know whether the reaper's idle entry is still due: a reaper claims the entry, an `append` moves it, and the reaper's resolve would end a stream that has just taken an item.

## Decision

1. **Both take the call as target and `Next::Final`**; any other target or continuation is `Invalid`, as for `Deadline`. A call that is not a streaming call is `Invalid` (after the call is found not to have ended), a call that is unknown or has ended is `Stale`.
2. **Outcomes are fixed by the reason**, as `Deadline`'s and `WaitExpired`'s are: `StreamIdle` is `DEADLINE_EXCEEDED` with detail code `IDLE_TIMEOUT`, `StreamInterrupted` is `STREAM_INTERRUPTED`. The core decides *that* a stream ends; the Backend only applies the outcome its reason names.
3. **The end is the end of a call by a failure** ([ADR 0104](0104-how-the-backend-applies-retries-redelivery-and-stopping-attempts.md)): a call with no live attempt completes at once (executed `NO`); a running call keeps running with the outcome pending while every live attempt stops, each told to stop for `IDLE_TIMEOUT` or `STREAM_INTERRUPTED` (a `CancelAttempt` to its node, `CallChanged{RUNNING}` on the call), and the call completes with that outcome when the last attempt ends. A call whose pending outcome is set is ending already, and either reason is `Stale` for it: the first pending outcome wins, and a reaper that repeats a resolve does not stop the attempt again.
4. **`StreamIdle` is `Stale` unless the call's `StreamIdle` entry is the one that came due**: due at Backend time, or held by a reaper's claim. An entry that an item moved after the claim is neither, so the stream that took the item is not ended; the later entry comes due `idle_timeout` after that item. `StreamInterrupted` needs no entry: a dead node is a fact the reaper read from the `NodeLease` entry.
5. **The `StreamIdle` entry goes with the resolve** (applied), as the call's other expiry entries go with the transition that ends it, and with the call's completion.

## Consequences

- A reaper's pass is safe to repeat and to race with appends and with the end of the call.
- `Fail` stays the core's way to end a call with an outcome it decides; the two reasons are the ways to end it with the outcomes and reasons §22.2 names, with the race closed where it can be.
- The detail code `IDLE_TIMEOUT` and the stop reasons are the Backend's, with `DEADLINE`, `ATTEMPT_TIMEOUT` and `PROGRESS_TIMEOUT`.

## Alternatives considered

- *The core resolves with `Fail` and the outcome.* No entry check: an item that arrives after the reaper's claim loses the race, and the attempt is told to stop for the outcome code and not for the idle timeout.
- *The reaper passes its claim id.* The port's `resolve` takes none, and whether the entry is the one that came due is the same fact the entry's due time and hold already say.
