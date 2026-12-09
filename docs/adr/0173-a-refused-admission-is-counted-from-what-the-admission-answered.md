# 0173. A refused admission is counted from what the admission answered

- Status: Accepted
- Date: 2026-12-08

## Context

[§28.3](../spec/28-observability.md) lists `ostrel_calls_total` with the outcome `REJECTED` among its series and
`ostrel_admission_duration_seconds` for every admission, yet a node counted only the calls a transition finished
and timed only the admissions that succeeded. [ADR 0172](0172-a-move-names-whose-call-it-was-so-that-metrics-are-counted-from-the-answer-of-a-transition.md)
made the finishing of a call count from the answer of a transition; a refused call has no transition, its answer
is the admission pipeline's own.

## Decision

- The admission pipeline observes every admission it answers, admitted or refused, once per request: one request
  is one answer, so the counting needs no read of the Backend, and a request the node sends again is a new request.
  A Backend answer that is a replay (`made` is `Replay`) answers the request that sent it and counts as that request.
- A refusal is counted in `ostrel_calls_total` under the outcome its caller gets (`REJECTED`, `THROTTLED`,
  `UNAVAILABLE`, `IDEMPOTENCY_CONFLICT`, `RESULT_EXPIRED`, `INTERNAL` for a refusal of the Backend) and has no entry
  in `ostrel_call_duration_seconds`, as it never ran.
- An admission the Backend did not confirm or contradicted is timed and not counted: its call may exist, and is
  counted when it ends. A duplicate whose kept result is gone and whose original the Backend cannot read, finds no
  record of or finds with no outcome has no call of its own: its caller gets `INTERNAL` and it is counted under that.
- `op` and `exchange_pattern` of a refusal are those of the op a contract registers under the request's name,
  visible on the request's listener. A request that names any other op is counted under none and not timed: the
  name was minted by the caller and would make an unbounded label.

- `ostrel_dedup_total` is counted in the same place, from the Backend's answer to the admission of a call that
  claims a key: `new` (the record was created), `attached` (a duplicate of a call in flight), `cached` (a duplicate
  of a kept result), `expired` (a duplicate whose kept result is gone) and `conflict` (the key is held for another
  request), once per request. The answer carries all of it, so no port changes.
- `ostrel_throttled_total` counts each answer of a quota that refused an admission try, named by the quota the
  answer names, whether the call ends `THROTTLED` or a retry then admits it: the metric counts what quotas
  refused, and `ostrel_calls_total` the calls that ended. A try whose answer was lost is not counted, as no answer
  named the quota that refused it.

## Consequences

A caller refused for a missing token is counted under the op it named, as a caller that names a registered op is
the one whose refusals an operator wants to see. Refusals before the op is known (unknown op, an op not visible on
the listener) leave no series; `ostrel_auth_failures_total` counts the authentication ones.

## Alternatives considered

- Labelling an unknown op with a fixed `unknown` value: it hides which op a caller means and adds a value the spec
  does not list.
- Counting the unconfirmed admissions as `INTERNAL`: it would count a call twice when it exists. A duplicate has no call of its own, which is why it is the one unconfirmed answer counted.
