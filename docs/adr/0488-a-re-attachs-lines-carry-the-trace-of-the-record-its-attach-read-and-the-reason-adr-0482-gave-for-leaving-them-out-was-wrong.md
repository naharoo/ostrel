# 0488. A re-attach's lines carry the trace of the record its attach read, and the reason ADR 0482 gave for leaving them out was wrong

- Status: Accepted. Amends [0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md)
- Date: 2026-12-15

## Context

[0482](0482-a-session-keeps-the-trace-context-of-each-invocation-it-sent-and-logs-the-lines-of-that-attempt-under-it.md)
left the lines of a re-attach without `trace_id` and `span_id` because "a re-attach has no record in hand at its first
line". It has: the attach reads the record on every path, before it answers, and both edges build the span of the
party's lines only after the attach returned.

## Decision

- `Attachments::attach` answers, beside the attachment, the trace and span the record it read keeps (`LogTrace::of_record`:
  the trace id of the stored context and the call's own span). It reads nothing more. A record that keeps no usable
  trace answers none, and the lines then carry neither field.
- The gRPC edge's `Attach` and the HTTP edge's events of a call write their lines in that trace and span. A re-attach
  that is refused for an expired result has read no record it can use, and its lines stay without a trace.
- A line about an attempt outside a Session takes the attempt's span where the code holds the attempt and the call's
  where it holds only the call: the result payload line takes the span the record names for the attempt
  (`CallLogContext::attempt_span`), and the line a waiter writes where it cannot read a membership takes the trace its
  dispatchable call keeps, which an admission or a record gives it. The context method that set a trace id with no
  span is removed: a line with `trace_id` always carries `span_id`.
- The lines of a reaper's pass are not changed, and neither are the lines about a claim, a lease loss or a retry
  timer: each is written where the code holds only ids (a due entry, a registration, an armed retry), and a read to
  get a trace is a Backend read for a log field.

## Consequences

- `attach` answers a pair, so the use case the edges call answers it too.
- `DEFERRED.md` names exactly the lines that still carry no trace.
