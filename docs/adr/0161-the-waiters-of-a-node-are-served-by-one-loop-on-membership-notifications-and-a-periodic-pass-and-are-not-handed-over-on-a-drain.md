# 0161. The waiters of a node are served by one loop on membership notifications and a periodic pass, and are not handed over on a drain

- Status: Accepted
- Date: 2026-12-08

## Context

[§11.5](../spec/11-call-lifecycle.md) has the waiter watch membership by notifications and polling. A drain of the admitting node needs a rule for its waiters.

## Decision

- One loop per node subscribes to the Membership channel where the Backend publishes (a Backend that publishes nothing is never subscribed to) and, on `MembershipChanged` for an op, dispatches the node's waiters of that op. A subscription that ends or is refused is made again at the next pass, never at once, so a Backend whose subscription ends the moment it is made is asked once per interval. The pass runs beside the notifications rather than before them, so a notification is dispatched while a pass is still reading; a call both reach is dispatched once, because the Backend's `dispatch` needs it to be waiting.
- Every `wait_recheck_interval` a pass runs for all waiters: it dispatches a call whose group came unannounced (the backstop of a lost notification), renews the leases, and lets go of a waiter whose wait is over, leaving the end to the `Wait` reaper.
- A drain does not hand waiters over: the loop ends with the node, the leases lapse within two recheck intervals and a surviving node's reaper dispatches or ends each call. Nothing is delivered twice and no call is lost; the cost is at most two recheck intervals of delay.

## Consequences

The late cases of the reaper-only wait are closed on the admitting node. A handover on drain would need the reaper to be asked to fire early; it is not built, and a drain delays a waiting call by at most two recheck intervals.
