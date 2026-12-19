# 0227. The wake of waiting calls is a named loop, and the steps without a loop are counted

- Status: Accepted. Amended by [0783](0783-a-paused-call-is-woken-by-the-release-line-of-its-nodes-probe-and-a-pause-on-a-node-without-a-probe-is-refused.md)
- Date: 2026-12-11

## Context

A registration asks its node for a wake of the calls waiting for its ops (`try_send` to a task that serves them), and a node's waiters handle a membership notification when it arrives. Neither is a loop that sleeps on the `Clock` port, so neither could be announced as one, and the scenario that shows the wake or the recheck work could not read that either had run ([ADR 0226](0226-a-scenario-learns-the-loops-of-a-node-by-asking-it-and-the-answer-is-taken-after-the-ask.md) gives it a way to ask).

## Decision

In a build with `test-clock`:

- The task that serves the wakes is the loop `wake-queue`: asleep while it waits for the next request with none pending.
- The registry also keeps **tallies**: named counters a step adds one to when it completes, read by the same ask as the loops. `wakes-requested` is added to when a registration asks for a wake, before its request is queued, `wakes-dropped` when the full queue refused the request, `wakes-served` when the wake dispatched the calls of a request (whether or not a dispatch failed), and `membership-handled:<op>` when the waiters finished handling one notification of that op. A request is counted, then queued, then the registration is answered, so a scenario that has seen the registration answered reads `wakes-requested` after it and waits for `wakes-served` plus `wakes-dropped` to reach it: a request still in flight is counted and not yet served, so it cannot satisfy the wait, and a request queued first and counted after cannot exist. One case is not covered: a request counted after the scenario's read and then refused by a full queue (64 requests waiting) raises `wakes-dropped` without serving anything, and could make the wait return with the scenario's own request still queued. No scenario comes near a full queue; a sequence number per request would close it and is not built.
- A scenario orders the late call of the recheck scenario on `membership-handled:<op>` of the admitting node, and pauses that call's `wait` at the Backend decorator of its node (`Interventions::pause_next`, ended by `Interventions::release_pauses`), which stops only that call and leaves the waiters' own reads of the membership free. A hold (`hold_next`) never goes on, so it cannot stand between two steps of a call that must then finish; a pause goes on when the scenario releases it. A paused call looks at the arm file again every 5 ms to notice the release: the cadence decides how soon the call goes on and never which of two events comes first, because the scenario releases only after it read `membership-handled`. This is the one poll the change leaves in a node; a `release` message on the probe would remove it and is left for the next change that touches the decorator.

Without the feature the wake is served as before and nothing is counted.

## Consequences

- The "no early start" scenarios (`retries`, `redelivery`, `attempt_timeouts`, `progress`) and the acceptance scenario that waits behind the same helper read their absence after the wake was served or dropped, as the number of dispatches the node asked of its Backend since before the responder registered; the responder that serves the call registers after the call is in `BACKOFF`. The recheck scenario has the handling of the notification ordered before the late call waits.
- A tally is a counter, not a loop: it does not say a step is idle, only that it happened.

## Alternatives considered

- **Make the handler of the notification a loop.** It sleeps on a Backend event stream, not on the clock, so "asleep" would say nothing the count does not say better.
