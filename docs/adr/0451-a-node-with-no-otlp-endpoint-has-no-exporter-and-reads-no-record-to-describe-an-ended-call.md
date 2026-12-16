# 0451. A node with no OTLP endpoint has no exporter and reads no record to describe an ended call

- Status: Accepted. Amended by [0456](0456-the-read-that-describes-an-end-runs-in-a-bounded-unit-the-answer-does-not-wait-for.md), [0467](0467-a-move-says-whether-the-trace-of-its-call-is-sampled.md)
- Date: 2026-12-15

## Context

Describing an ended call or attempt reads the call's record once (ADR 0443), even when the spans are dropped.

## Decision

Without `observability.otlp` the node builds no exporter and wires no `EndedSpans` into its measured Backend, so an
ended call costs no read; a test counts the Backend calls with and without. With an exporter the record is read once per
end whether or not the trace is sampled: the sampled flag is on the record, so it cannot be known before reading it.

## Consequences

A node that exports reads the record of every ended call, including calls of unsampled traces. Avoiding that needs the
trace flags on the move a transition answers, a change of the Backend port, and is left in `DEFERRED.md`.
