# 0474. A line of a call carries the span it belongs to, decided in one place

- Status: Accepted. Amended by [0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md), [0489](0489-the-admission-writes-the-request-payload-line-under-the-calls-span-and-the-audit-line-keeps-its-trace-id-and-span-id-keys-when-empty.md)
- Date: 2026-12-15

## Context

The logs of a call carry `trace_id` but no `span_id`, though the node draws and stores a span for the call
and one for each attempt, and an invocation carries the attempt span's context. A line that says which span
it belongs to lets a reader of the logs and of the traces meet at one id.

## Decision

`call_log` decides which span a line belongs to, and nothing else does: the attempt span where the line is of
an attempt, else the call span, and none where the line carries no trace id. The admission puts the trace the
call is stored in, with the call's own span, on the `AdmittedCall` (`log_trace`); a duplicate that joins a call
gets the trace and span of the call it joined. A line of an attempt takes the trace and the attempt span
from the context of its invocation (`attempt_trace`) or from the attempt span alone (`attempt_span`). Both edges build their context with
`CallLogContext::of_admitted`, so neither keeps a list of fields of its own, and a call the node started a
trace for logs under that trace, not under none.

## Consequences

- A call whose stored trace context is not usable has neither `trace_id` nor `span_id` on its lines.
- The span of the admission itself is exported as a span but no line of the node is written under it: the
  admission logs no line with the call context.
- The lines a Responder Session writes about an attempt (a result recorded, credits granted, a stream frame
  stored) carry no trace yet: the Session keeps no map from an attempt to the context of its invocation, so
  they stay as they were, and `DEFERRED.md` says so.
- The lines of a re-attach and of the reapers carry no trace, as before, because they hold no more than a
  call id; they gain the span id the day they gain the trace id.
