# 0115. A call waits for a responder where the dispatch finds no group, and a registration dispatches what waits for its op

- Status: Accepted
- Date: 2026-12-06

## Context

[§11.5](../spec/11-call-lifecycle.md) lets a call wait for a responder, and [ADR 0102](0102-a-call-waits-for-a-responder-by-a-wait-entry-the-backend-expires-and-never-decides.md) fixed what the Backend does for a wait. Core refused `wait_for_responder` above zero and had no rule, no reaper and no way to find the calls a new responder could serve. The spec describes an in-memory waiter on the admitting node for an at-most-once call, and says a reaper-driven wait never holds one.

## Decision

- **One rule.** The dispatch that finds no usable group ends the attempt `NO_RESPONDERS` when the call does not wait: its effective `wait_for_responder` is zero, the attempt is a retry (the spec says a retry considers the wait elapsed), or Backend time is at or past `wait_until`, the earlier of the admission plus the wait and the deadline. Otherwise an at-least-once call is dispatched queued with its queue expiry at `wait_until`, into the target group's queue when pinned, else into the unassigned queue, for `PREFERRED` with `allowed_groups` the preferred groups; and an at-most-once call is made to `wait` with its `Wait` entry due at the earlier of `wait_until` and a recheck interval from now. The unassigned queue is part of waiting where the spec says so, and is built here; capacity and group limits remain the next part's. The effective wait is the one the call's policy snapshot holds, which already carries the caller's tightening.
- **No in-memory waiter.** Every at-most-once wait is reaper-driven: the `Wait` reaper re-checks membership each recheck interval, dispatches the call when a group is usable, reschedules it while its wait lasts, and ends it `NO_RESPONDERS` at `wait_until`, through `next_after` like every pre-claim outcome (`resolve(WaitExpired, next)`, where a retry's `Next::RetryAt` backs off). It acknowledges the entry only when the call moved on or Backend time has reached the deadline, which decides. A call therefore never depends on the node that admitted it.
- **A registration wakes the waiting calls.** A node that accepts a registration lists the calls in `WAITING` of each of its ops through the Backend's listing of calls by state and dispatches each through the one dispatch rule, best effort: a failure leaves the call to its reaper. Racing nodes and the reaper dispatch a call once, because `dispatch` is precondition-checked. The listing filters by op and state and pages; it is not a scan of the node's own memory.
- **Precedence.** The deadline outranks the wait (the Backend refuses `WaitExpired` at the deadline), a cancel ends a waiting call `CANCELLED`, and a waiting call keeps its Dedup Record in flight and its slot, as ADR 0102 says.
- **The refusal is lifted** in `supported_semantics`, and `UnsupportedFeature::Waiting` is removed from the port, as no adapter and no caller names it.

## Consequences

- A responder that registers on any node serves a waiting call at once; a responder that registers on a node that fails to list or dispatch serves it within a recheck interval plus a reaper interval.
- The spec's in-memory waiter, its liveness lease and the fast path on `MembershipChanged` are not built; they would only shorten a wait that a registration already ends at once. The listing's cost on Redis grows with the calls it reads and is unmeasured: M2-4's benchmark measures it.
- A retry never waits again, as the spec says; a policy that retries `NO_RESPONDERS` backs off, and the retry ends `NO_RESPONDERS` at once when no group is usable.
- A Broadcast that waits is the Broadcast stage's.
- The Wait entry of the example contract's waiting scenarios use a cluster-wide wait (`ConfigOptions::wait_for_responder`), waits of minutes on the manual clock, and an op the warehouse responder serves.

## Alternatives considered

- An in-memory waiter per node, as the spec sketches for an at-most-once call: it needs a process-wide registry shared by admission, registration and housekeeping, and still needs the reaper for a dead node, so the reaper alone is the smaller correct design.
- Finding waiting calls by scanning the Backend for every call: the listing already filters by op and state.
