# 0471. The record dates the queueing of an attempt and the end of one nobody claimed

- Status: Accepted. Amends [0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md)
- Date: 2026-12-15

## Context

[0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md)
left an attempt that ended unclaimed without a span: its span id is stored at dispatch, but the record holds no
start or end time for it, and a move lists only claimed attempts.

## Decision

- `DispatchedAttempt` gains `queued_at`, the Backend time of the dispatch or redelivery that queued the
  invocation (a move of the invocation to another group's queue keeps it), and `unclaimed_end`, `{at, outcome}`,
  set when the invocation leaves the queue with nobody having claimed it. A claimed attempt has none: its
  `AttemptRecord` dates it.
- The transitions that take an invocation off the queue write it, in the same step: a queue expiry that retries
  (the outcome the resolve carried, as given), the end of the call (the outcome the call ended with), a result that
  wins while a retry waits unclaimed and the stop of the live attempts of a call (`CANCELLED`, executed `NO`: the
  invocation was withdrawn). Adapters store what the transition decided; they compute no time and no outcome.
- Redis keeps `queued_at` in the call hash field `dsq:{branch}:{n}` and the end as JSON in `dse:{branch}:{n}`,
  beside the existing `dsp:{branch}:{n}` that holds the span id as text, which does not change. A call written
  before the fields reads `queued_at` as its admission time and no end. The layout version does not move (additive;
  nothing is released).
- The ending node describes, when the call ends, a span for each such attempt, `queued_at` to `at`, under the call
  span, with the outcome stored (core, same stage). No Responder handle span hangs under it.

## Consequences

- An attempt a retry followed has its span at the end of the call, not when it ended: the move of a transition
  lists only claimed attempts and the record is read once, when the call ends.
- The test that said a cancelled call nobody claimed has no attempt span is changed in the commit that builds
  this; conformance F386 pins the record on every adapter.
