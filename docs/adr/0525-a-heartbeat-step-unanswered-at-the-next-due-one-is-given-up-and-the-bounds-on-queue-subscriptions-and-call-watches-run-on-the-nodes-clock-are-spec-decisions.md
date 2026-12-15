# 0525. A heartbeat step unanswered at the next due one is given up, and the bounds on queue subscriptions and call watches run on the node's clock, are spec decisions

- Status: Accepted
- Date: 2026-12-15

## Context

[0518](0518-a-heartbeat-step-the-backend-has-not-answered-when-the-next-heartbeat-is-due-is-given-up-and-the-stalled-renewals-of-the-completeness-scenario-were-responders-the-harness-had-killed.md), [0520](0520-the-bound-of-a-registrations-queue-subscription-is-a-time-of-the-nodes-clock-so-a-node-whose-clock-a-scenario-moves-waits-for-the-backend-until-the-scenario-moves-it.md) and 0522 decided behaviour the spec was silent on.

## Decision

Two sentences are added to [§18](../spec/18-responders.md) after the maintainer's text, each marked `[SD]`, and indexed in [§33.1](../spec/33-defaults-and-decisions.md): a heartbeat step whose Backend answer has not come when the next heartbeat is due is given up and its reports are sent again with the next; the bound on a registration's queue subscription and on a party's watch of a call are waits on the node's clock.

## Consequences

None on behaviour; the spec now says what the code does.
