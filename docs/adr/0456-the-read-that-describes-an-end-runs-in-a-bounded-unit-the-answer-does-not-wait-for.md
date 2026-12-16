# 0456. The read that describes an end runs in a bounded unit the answer does not wait for

- Status: Accepted. Amends [0443](0443-the-call-and-attempt-spans-are-described-from-the-move-of-a-transition-and-one-read-of-the-calls-record.md), [0451](0451-a-node-with-no-otlp-endpoint-has-no-exporter-and-reads-no-record-to-describe-an-ended-call.md)
- Date: 2026-12-15

## Context

The read of a call's record that describes an end ran on the answer path: a Responder's completion, each reaper step
and every cancel waited for it, and it went to the Backend without being counted in
`ostrel_backend_requests_seconds`. ADR 0443's "off the path that decides the transition" was true of the decision and
misleading about latency.

## Decision

A transition that ended something answers first. The read and the description run in a unit of their own, spawned after
the answer, and at most as many as the export queue holds (2048) run at once: an end that finds the limit reached is
lost, and the exporter's one drop count and its one warning count it, since the sink has `lost` beside `finished`. The
read is made through the measured Backend, so it is counted under `method="call"` like any other. The drain waits for
the units still running, then exports, and the two share the one slice of the drain's flush, so a record read that never
answers costs the drain its slice and no more. A node with no endpoint has no units and no read, as ADR 0451 says.

An unsampled trace is still read, because its flags are on the record and not on the move (ADR 0451 stands): a read
that avoids it needs the flags on the move, which is a change of the Backend port left in `DEFERRED.md`.

## Consequences

An end whose unit is still running when the node stops abruptly describes nothing, as a span the queue still holds does.
The call duration, the attempt end and the span end are dated before the unit starts (ADR 0455).
