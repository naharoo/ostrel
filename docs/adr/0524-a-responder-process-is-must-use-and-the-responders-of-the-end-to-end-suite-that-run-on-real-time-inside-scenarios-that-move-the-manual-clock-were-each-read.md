# 0524. A responder process is must_use, and the Responders of the end-to-end suite that run on real time inside scenarios that move the manual clock were each read

- Status: Accepted
- Date: 2026-12-15

## Context

The stalled renewals of the completeness scenario ([0518](0518-a-heartbeat-step-the-backend-has-not-answered-when-the-next-heartbeat-is-due-is-given-up-and-the-stalled-renewals-of-the-completeness-scenario-were-responders-the-harness-had-killed.md)) were Responders the harness had killed because a helper returned and dropped their handles. The fixer left two searches undone: for handles dropped while a scenario relies on them, and for Responders on real time in scenarios that move the clock.

## Decision

`ResponderProcess` is `#[must_use]` with its reason; `let_underscore_must_use` is denied, so a statement or `let _` that drops a started Responder fails the lint. Every helper of the suite that starts a Responder was read: each either returns it (in its own struct) or is a whole scenario that keeps it to its end; none dropped a handle it relied on. The scenarios that start a Responder on real time and move the manual clock (67 of them) were sorted by whether they read or dispatch against the credits it advertises after a move:

- The nine Responders of the retry scenarios (`retries.rs`), the serving Responder of `attempt_timeouts::an_attempt_that_outlives_its_timeout_is_retried...` and the one of `progress::a_silent_attempt_the_policy_retries...` now follow the manual clock; each moves the clock by a backoff and dispatches a retry to a one-credit Responder. Their assertions are unchanged and they pass.
- Real time is right in `reselection` (the live group's own heartbeat republishes its credit while the lease does not pass, which is the point; on the manual clock the scenario failed), in `handler_trait::a_cancellation_returned_after_the_responders_own_stop...` (the Responder's own stop is real time; on the manual clock it stalled), and wherever a Responder is killed, stalled or left to lapse on purpose (`attempt_timeouts`, `progress`, `redelivery`, `lease_survivors`, `cluster_deaths`, `clock`, the chaos modules): its liveness is the thing under test.
- The remaining scenarios of the 67 only move the clock past a deadline or backoff and read outcomes, not credits; a heartbeat that lands between steps changes no outcome there, and they pass.

## Consequences

A scenario that moves the clock and then dispatches to a one-credit Responder follows the rule `docs/TESTING.md` now states. The search was by reading the moves and the credit reads of each scenario, not a proof that no other scenario races a heartbeat.
