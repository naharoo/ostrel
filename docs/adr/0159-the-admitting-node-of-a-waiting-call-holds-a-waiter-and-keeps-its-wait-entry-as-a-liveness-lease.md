# 0159. The admitting node of a waiting call holds a waiter and keeps its Wait entry as a liveness lease

- Status: Accepted. Amends [0115](0115-a-call-waits-for-a-responder-where-the-dispatch-finds-no-group-and-a-registration-dispatches-what-waits-for-its-op.md)
- Date: 2026-12-08

## Context

[§11.5](../spec/11-call-lifecycle.md) describes a node-driven wait for an at-most-once call: the admitting node holds an in-memory waiter and keeps the `Wait` entry a liveness lease of two recheck intervals. [ADR 0115](0115-a-call-waits-for-a-responder-where-the-dispatch-finds-no-group-and-a-registration-dispatches-what-waits-for-its-op.md) built the reaper-driven wait instead and left the waiter for later.

## Decision

- A `Dispatcher` built with `holding(&Waiters)` (only the admission pipeline's, never a reaper's or the registration wake's) registers every call it makes wait. The registry is node-local: call id, op, end of the wait, and whether the node renews the entry.
- The `Wait` entry of a call whose wait is node-driven (delivered at most once, unicast or Broadcast) and held by a waiter is due `min(now + 2 x wait_recheck_interval, wait_until)`; a pass renews it every recheck interval. The pass is shaped to be shorter than the lease: it reads the Backend's time once and the membership of each op once however many waiters the op has, and serves its waiters 32 at a time, so each waiter costs about two Backend round trips (its call and its renewal) of which 32 run together. A pass that outlasted the lease would let the leases of its last waiters lapse and the reaper take their calls; how long a pass over a full node (10,000 waiters) takes is measured by the benchmark of M2-4, not assumed. Every other wait, a Broadcast delivered at least once included, keeps the entry due `min(now + wait_recheck_interval, wait_until)` that the `Wait` reaper reschedules, and its waiter only dispatches early.
- A node that dies stops renewing, the entry comes due within two recheck intervals, and the `Wait` reaper of any node takes the call over exactly as before.
- After a call is held by the admission that made it wait, its membership is read once more and the call dispatched if a group is now usable, so a group that came between the read that found none and the hold is not missed. A wake by notification or by pass does not read it again: it reads the membership once for the op, and a group that appears after that read is announced to the waiter, which the call keeps, or found by the next pass.
- Only the admission that made a call wait holds a waiter for it, and an admission is idempotent by call id, so no two nodes hold one call. A waiter does race the registration wake and the `Wait` reaper of other nodes, which hold nothing; each dispatches the call it read waiting, the Backend's `dispatch` is precondition-checked and only the first succeeds, and the waiter that is answered `Stale` releases itself.

## Consequences

A group that appears is served by the admitting node as soon as the notification arrives, without waiting for a recheck interval and a reaper pass, even when the wake of the registering node dropped the request, failed to list, or stopped at its page bound, and a call that starts waiting just after a wake listed is served by the recheck after its hold. The reaper stays the guarantee for a node that is gone. The Backend gains no method.
