# 0187. The backoff draw of a node is injected into everything that ends an attempt

- Status: Accepted. Amends [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md)
- Date: 2026-12-09

## Context

[0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md) made the retry decision one pure rule whose jitter is a `BackoffDraw` passed in, and then drew it from `BackoffDraw::UNIFORM` inside `attempt_end::next_after`: the draw was a parameter only of the pure rule, because `next_after` was called from four free functions that no common value carried. A test could therefore pin the bounds of a jittered retry time and never the time itself, and a rule above the pure one (which outcome asks for a retry, with which floor) was shown only through a range.

The spec says how a backoff is jittered ([§13.3](../spec/13-retries-redelivery.md)) and nothing of where the random source lives.

## Decision

- **A node has one draw.** The composition root hands the node's `BackoffDraw` to the `Dispatcher` (`backing_off_by`), which the `Reapers` and the wake of waiting calls follow, to the `ResponderSessions` and to the `AdmissionPipeline`. The `ostrel` binary passes `BackoffDraw::UNIFORM` to each; nothing else reads a random source for a retry time.
- **`next_after` takes the draw.** Every path that ends an attempt (a result a responder reported, a lost lease, an attempt timeout, a missed progress report, an unclaimed invocation, a pre-claim failure of the dispatch, an ended wait) passes the draw of the value that called it, and the dispatcher a component builds follows that component's draw.
- **The rule itself is unchanged.** Eligibility, the budget, the `retry_after` floor, the headroom and the bounds of the jitter are those of [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md); only who chooses the point inside the bounds moved.

## Consequences

- A test with a fixed draw asserts the exact `Next::RetryAt` or `Next::StopAndRetryAt` each of those paths hands the Backend, where it could assert a range before.
- The sentence of [0113](0113-the-retry-decision-is-one-pure-rule-and-an-at-least-once-attempt-is-redelivered-where-its-lease-ends.md) that the draw is a parameter only of the pure rule no longer holds; the rest of that ADR stands.
- Two links of the chain are not pinned by a test: that the dispatcher a registration's wake builds takes the draw of its `ResponderSessions`, and that the `ostrel` binary passes its draw to each of them. `DEFERRED.md` has the row.
- The end-to-end scenarios run on the production draw and pin the jitter bounds through the whole stack, as before.

## Alternatives considered

- **A process-wide draw a test replaces.** Rejected: shared state between tests of one binary, which the testing rules forbid.
- **A seeded generator in the pure rule.** Rejected: a seed chooses a sequence, so the value a test sees depends on how many draws came before it.
