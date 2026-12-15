# 0483. A Session forgets the trace of an attempt when it learns the attempt is over, and keeps a bounded number

- Status: Accepted. Amends [0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md)
- Date: 2026-12-15

## Context

[0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md)
said an entry is forgotten when the result is recorded and that the entries are "bounded by the attempts one Session
claimed". That is no bound: a Responder Session lives for days, and an attempt whose lease was lost, that was stopped,
or whose result was refused for good left its entry for the whole life of the Session, each one a whole trace context
with the caller's `tracestate` and `baggage`.

## Decision

- The Session keeps only the `traceparent` of the invocation it sent: the trace id and the attempt span are all a line needs.
- It forgets the entry at every place it learns the attempt is over: a result recorded; a result refused for a reason
  that does not ask the Responder to deliver it again (`UnknownAttempt`, `AlreadyCompleted`, an unreadable record, a
  Backend failure that is not retryable); a heartbeat answer that says the attempt is `Gone`; and a stop that found the
  attempt `Gone`. A refusal that asks for a new delivery (`SchemaUnavailable`, a retryable Backend failure) keeps it,
  because the Responder sends the result again and its lines are of the same attempt.
- An attempt that is stopping (`CancelRequested`) is not over: its Responder still reports a result, and that
  result's lines keep their trace. It is forgotten when the result ends it or the heartbeat answers `Gone`. A
  lease lost, a supersession and a Collect Policy stop all end by one of these answers.
- The Session's drain and its end drop the whole map with the Session's flight; no entry outlives it.
- Past `SENT_TRACES_KEPT` (1024) entries the oldest is dropped, and its later lines carry no trace and no span. Sending
  an attempt again replaces its entry and makes it the newest.

## Consequences

- A Session's memory for traces is at most 1024 entries of a trace id and a span.
- A line about an attempt the Session no longer keeps carries neither `trace_id` nor `span_id`, as 0474 says for
  a line with no usable trace.
- A Responder that reports a result more than once after the attempt ended sees the later refusals logged without a
  trace.
