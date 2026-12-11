# 0227. The wake of waiting calls is a named loop, and the steps without a loop are counted

- Status: Accepted
- Date: 2026-12-11

## Context

A registration asks its node for a wake of the calls waiting for its ops (`try_send` to a task that serves them), and a node's waiters handle a membership notification when it arrives. Neither is a loop that sleeps on the `Clock` port, so neither could be announced as one, and the scenario that shows the wake or the recheck work could not read that either had run ([ADR 0226](0226-a-scenario-learns-the-loops-of-a-node-by-asking-it-and-the-answer-is-taken-after-the-ask.md) gives it a way to ask).

## Decision

In a build with `test-clock`:

- The task that serves the wakes is the loop `wake-queue`: asleep while it waits for the next request with none pending.
- The registry also keeps **tallies**: named counters a step adds one to when it completes, read by the same ask as the loops. `wakes-requested` is added to when a registration's request was queued, `wakes-served` when the wake dispatched the calls of a request (whether or not a dispatch failed), and `membership-handled:<op>` when the waiters finished handling one notification of that op. A request is queued before the registration is answered, so a scenario that has seen the registration answered reads `wakes-requested` after it and waits for `wakes-served` to reach it: a request still in flight cannot satisfy the wait.
- A scenario orders the late call of the recheck scenario on `membership-handled:<op>` of the admitting node, and holds that call's `wait` at the Backend decorator of its node (`Interventions::hold_next`), which holds only that call and leaves the waiters' own reads of the membership free.

Without the feature the wake is served as before and nothing is counted.

## Consequences

- The four "no early start" scenarios read their absence after `wakes-served` reached `wakes-requested`, and the recheck scenario has the handling of the notification ordered before the late call waits.
- A tally is a counter, not a loop: it does not say a step is idle, only that it happened.

## Alternatives considered

- **Make the handler of the notification a loop.** It sleeps on a Backend event stream, not on the clock, so "asleep" would say nothing the count does not say better.
