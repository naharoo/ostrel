# 0712. The lines of a retry timer and of a waiter carry the trace of their call, and the lines of a registration's queue watch carry none because they are not a call's

- Status: Accepted. Amends [0649](0649-the-lines-of-a-reaper-a-claim-a-lease-loss-and-a-retry-timer-keep-no-trace-for-now.md)
- Date: 2026-12-18

## Context

[ADR 0649](0649-the-lines-of-a-reaper-a-claim-a-lease-loss-and-a-retry-timer-keep-no-trace-for-now.md) left without a trace the lines of an armed retry's timer and of a waiter because those values hold ids, and it named two ways to give them one: a trace member on each Backend entry type (a layout change), or a read of the record for a log field. Neither is needed for these two. A retry is armed, and a waiter takes its place, at a place that holds the call's record or its `DispatchableCall`, and so the trace the call is in, already.

## Decision

- **`ArmedRetry` holds `trace: Option<LogTrace>`.** The five places that arm a retry (the result step, a failed dispatch, a queue expiry, the end of a wait and a lost lease) hand `RetryTimers::after_completion` and `after_resolve` the trace of the record or call they hold; the lease loss's continuation returns the trace of the record it read with the decision. The lines a timer writes (`a retry timer fired`, `a retry timer could not dispatch its retry`) are written in the span of the call.
- **A waiter's `Held` holds the call's `CallLogContext`,** taken when the waiter takes its place. The lines `a waiter did not dispatch its call` and `a waiter did not renew its lease` are written in that span, as `a waiter did not read the membership` already was.
- **The lines of a registration's queue watch carry no trace, and that is permanent.** They name a registration and its group, not a call: there is no call whose trace they could join.
- No Backend type, layout or read changes. What 0649 left without a trace and this does not give one, a due entry of a reaper's pass, the liveness check of an attempt, a waiting call found by a listing and a re-attach refused for an expired result, stays as the `DEFERRED.md` row says.

## Consequences

A retry timer's and a waiter's lines join the trace of their call. A call whose record has no usable trace writes the same lines as before. `after_completion` and `after_resolve` take a trace argument, so a new arming place must say which trace it holds.
