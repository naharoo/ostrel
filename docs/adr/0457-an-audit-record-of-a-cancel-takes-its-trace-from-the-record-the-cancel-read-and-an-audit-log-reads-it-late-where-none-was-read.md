# 0457. An audit record of a cancel takes its trace from the record the cancel read, and an audit log reads it late where none was read

- Status: Accepted. Amends [0442](0442-an-audit-record-about-a-call-carries-the-calls-trace-id-read-after-the-cancel-took-effect.md). Amended by [0598](0598-an-audit-record-of-the-control-port-takes-its-trace-id-and-span-id-from-the-traceparent-of-the-request.md)
- Date: 2026-12-15

## Context

ADR 0442 had every cancel that took effect read the call's record again for the trace id, on the cancel's answer path,
and said a repeat reads nothing, while the operator's repeat did read it and was recorded. Three of the four party
paths (a cancel by call id, by key, and the attached party's on a stream) had read the record to apply the cancel rule,
and the trace of a call never changes.

## Decision

A cancel that read the record to judge it carries the trace id of that record into its audit record and reads nothing
more. A cancel that read none (the maker's cancel on its own stream) hands its record to the audit log with the id of
the call, and the log reads the record once in a unit of its own, as a Backend request, before it records, so the
answer never waits; the log has room for as many such reads as it has queue slots, and a record that finds none is made
at once without a trace id. The drain waits for the reads before it closes the log's queue. A cancel that made nothing
(a repeat, or a call already finished) records nothing and reads nothing for a party. The operator's cancel reads the
trace only when it made the change; its repeat is recorded with `effect=none` and no trace id. The one home of "the
trace of a call" is `TraceId::of_call` for a record in hand and `read_trace_id` for a call id, beside the trace types.

## Consequences

A read that fails records the entry with no trace id and says so on the log. The operator's own answer still waits
for the one read of a cancel it made.
