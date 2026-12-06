# 0115. A call waits for a responder where the dispatch finds no group, and a registration dispatches what waits for its op

- Status: Accepted
- Date: 2026-12-06

## Context

[§11.5](../spec/11-call-lifecycle.md) lets a call wait for a responder, and [ADR 0102](0102-a-call-waits-for-a-responder-by-a-wait-entry-the-backend-expires-and-never-decides.md) fixed what the Backend does for a wait. Core refused `wait_for_responder` above zero and had no rule, no reaper and no way to find the calls a new responder could serve. The spec describes an in-memory waiter on the admitting node for an at-most-once call, and says a reaper-driven wait never holds one.

## Decision

- **One rule.** The dispatch that finds no usable group ends the attempt `NO_RESPONDERS` when the call does not wait: its effective `wait_for_responder` is zero, the attempt is a retry (the spec says a retry considers the wait elapsed), or Backend time is at or past `wait_until`, the earlier of the admission plus the wait and the deadline. Otherwise an at-least-once call is dispatched queued with its queue expiry at `wait_until`, into the target group's queue when pinned, else into the unassigned queue, for `PREFERRED` with `allowed_groups` the preferred groups; and an at-most-once call is made to `wait` with its `Wait` entry due at the earlier of `wait_until` and a recheck interval from now. The unassigned queue is part of waiting where the spec says so, and is built here; capacity and group limits remain the next part's. The effective wait is the one the call's policy snapshot holds, which already carries the caller's tightening.
- **No in-memory waiter.** Every at-most-once wait is reaper-driven: the `Wait` reaper re-checks membership each recheck interval, dispatches the call when a group is usable, reschedules it while its wait lasts, and ends it `NO_RESPONDERS` at `wait_until`, through `next_after` like every pre-claim outcome (`resolve(WaitExpired, next)`, where a retry's `Next::RetryAt` backs off). It acknowledges the entry only when the call moved on or Backend time has reached the deadline, which decides. A call therefore never depends on the node that admitted it.
- **A registration wakes the waiting calls.** A node that accepts a registration queues a request to its wake loop and answers at once; the loop, a task of the node beside its Sessions, lists the calls in `WAITING` of each of the registration's ops through the Backend's listing of calls by op and state and dispatches each through the one dispatch rule. So the Session that registers is never held behind the dispatches, and its heartbeats, results and claims are served meanwhile. The wake is best effort and bounded: a request that finds the queue full is dropped, one wake of one op reads at most ten pages of a hundred calls, a call that cannot be dispatched (a failed read, a record no node can dispatch, a dispatch error) is logged and left to its reaper while the calls after it are still dispatched, and the `Wait` reaper is the guarantee for everything the wake did not reach. Racing nodes and the reaper dispatch a call once, because `dispatch` is precondition-checked (conformance F151 on the Backend side). The listing filters by op and state and pages; on Redis a listing by op and `WAITING` reads a sorted set of the op's waiting calls that the `wait` transition adds to and every transition out of `WAITING` removes from, and not the index of every call not completed. A waiting call written before that index existed has no entry: the wake does not find it and its `Wait` entry, which the reaper claims, ends or dispatches it.
- **A selected group without credits.** `OVERLOADED` ends the attempt only where the call does not wait. A call that waits, whose selected group advertises no credits, is queued in that group until the later of the end of its wait and a claim grace from now, as the spec says, by the dispatch and by the `Wait` reaper alike.
- **Precedence.** The deadline outranks the wait (the Backend refuses `WaitExpired` at the deadline), a cancel ends a waiting call `CANCELLED`, and a waiting call keeps its Dedup Record in flight and its slot, as ADR 0102 says.
- **The refusal is lifted** in `supported_semantics`, and `UnsupportedFeature::Waiting` is removed from the port, as no adapter and no caller names it.

## Consequences

- A responder that registers on any node serves a waiting call at once; a responder that registers on a node that fails to list or dispatch serves it within a recheck interval plus a reaper interval.
- The spec's in-memory waiter, its liveness lease and the fast path on `MembershipChanged` are not built; they would only shorten a wait that a registration already ends at once. The listing's cost on Redis grows with the waiting calls of the op and is unmeasured: M2-4's benchmark measures it.
- `attempts` of the outcome of an expired wait differs by delivery and is left as the counting of an earlier decision has it: an at-most-once call that waited was never dispatched and counts 0, an at-least-once call that waited was queued as its first attempt and counts 1. Conformance F153 and F154 and the end-to-end waiting scenarios pin both.
- A retry never waits again, as the spec says; a policy that retries `NO_RESPONDERS` backs off, and the retry ends `NO_RESPONDERS` at once when no group is usable.
- A Broadcast that waits is the Broadcast stage's.
- The Wait entry of the example contract's waiting scenarios use a cluster-wide wait (`ConfigOptions::wait_for_responder`), waits of minutes on the manual clock, and an op the warehouse responder serves.

## Alternatives considered

- An in-memory waiter per node, as the spec sketches for an at-most-once call: it needs a process-wide registry shared by admission, registration and housekeeping, and still needs the reaper for a dead node, so the reaper alone is the smaller correct design.
- Finding waiting calls by scanning the Backend for every call, or for every call not completed: the first Redis listing did the second, and cost every registration of every op the number of calls in progress of the cluster; the op's own index replaced it.
