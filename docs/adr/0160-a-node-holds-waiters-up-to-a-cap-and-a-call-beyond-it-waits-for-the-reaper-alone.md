# 0160. A node holds waiters up to a cap, and a call beyond it waits for the reaper alone

- Status: Accepted
- Date: 2026-12-08

## Context

A waiter is node memory that grows with the calls that wait. [§11.5](../spec/11-call-lifecycle.md) bounds nothing.

## Decision

A node holds at most `WAITER_CAP` (10,000) waiters. A place is reserved for a call before its `Wait` entry is written, and the entry written is the one that matches the place: the two-interval lease for a call that has a place, the interval entry for one that has none, so two admissions that find one place left cannot both write the lease. A call that starts waiting with no room is neither refused nor delayed: it waits with the interval entry the `Wait` reaper reschedules, which is the pre-waiter behaviour and keeps every guarantee. A waiter is released when its call moves on, when the wait is over, and when its lease renewal finds the call gone.

## Consequences

Memory is bounded; beyond the cap a group that appears is served by the registration wake or the reaper, at most a recheck interval plus a reaper interval late. The cap is a constant, not configuration, until a measurement asks for more.
