# 0489. The admission writes the request payload line under the call's span, and the audit line keeps its trace_id and span_id keys when empty

- Status: Accepted. Amends [0474](0474-a-line-of-a-call-carries-the-span-it-belongs-to-decided-in-one-place.md)
- Date: 2026-12-15

## Context

[0474](0474-a-line-of-a-call-carries-the-span-it-belongs-to-decided-in-one-place.md) says "the admission logs no line
with the call context" and that both fields are absent from a line where there is no trace. Neither is quite so:

- Since [0475](0475-a-payload-is-logged-once-where-it-is-known-only-for-an-op-that-opts-in-and-only-at-debug.md) the admission
  writes the request payload line of an op that opts in, under the call's context and the call's span.
- The audit line is not a call line. It carries `trace_id` and `span_id` as the audit record does, empty where the
  action had no trace, and the Admin API's tests and the record shape of the audit log rely on both keys being there.

## Decision

- The admission writes the request payload line under the call context (the trace, the call's own span, the op and
  the caller) and writes no other line under it.
- A line of a call carries neither `trace_id` nor `span_id` where the call has no usable trace; the audit line is the
  exception and writes both keys, empty, so that its shape is the same for every action.

## Consequences

- Nothing changes in code; the sentence of 0474 that said otherwise is replaced by the two above.
