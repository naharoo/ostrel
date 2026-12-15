# 0482. A Session keeps the trace context of each invocation it sent and logs the lines of that attempt under it

- Status: Accepted. Amends [0474](0474-a-line-of-a-call-carries-the-span-it-belongs-to-decided-in-one-place.md). Amended by [0483](0483-a-session-forgets-the-trace-of-an-attempt-when-it-learns-the-attempt-is-over-and-keeps-a-bounded-number.md), [0488](0488-a-re-attachs-lines-carry-the-trace-of-the-record-its-attach-read-and-the-reason-adr-0482-gave-for-leaving-them-out-was-wrong.md)
- Date: 2026-12-15

## Context

The lines a Responder Session writes about an attempt (a result not recorded, credits not granted, a stream frame that
could not be stored, a stream ended for what an item did) knew only the call id and the attempt number, so they
carried neither `trace_id` nor `span_id`, though the Session had just sent the invocation whose `trace` names both.

## Decision

- The Session keeps, beside the attempt, the trace context of the invocation frame it sent for it, and builds the
  context of every line about that attempt through one function of its flight. A line about an attempt the Session
  sent no invocation for carries neither field.
- The context is forgotten when the result of the attempt is recorded. A refused result keeps it, since the
  Responder may resend the result. An attempt that never reports leaves its entry until the Session ends, which is
  bounded by the attempts one Session claimed.
- The lines of a re-attach and of the reapers are not changed: a reaper's span is built before the call is read and
  holds no record or move, and a re-attach has no record in hand at its first line. `DEFERRED.md` keeps both.

## Consequences

- The lines of a Session join the trace of their attempt, as §28.2 asks for lines in call context.
