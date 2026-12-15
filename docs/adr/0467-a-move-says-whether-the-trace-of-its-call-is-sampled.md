# 0467. A move says whether the trace of its call is sampled

- Status: Accepted. Amends [0451](0451-a-node-with-no-otlp-endpoint-has-no-exporter-and-reads-no-record-to-describe-an-ended-call.md). Amended by [0481](0481-the-exporter-trusts-the-sampled-flag-of-the-span-it-is-handed-and-three-limits-of-the-span-records.md)
- Date: 2026-12-15

## Context

A node that exports spans described every end a transition made by reading the record of the call, sampled or
not, and dropped the spans of an unsampled trace afterwards. [0451](0451-a-node-with-no-otlp-endpoint-has-no-exporter-and-reads-no-record-to-describe-an-ended-call.md) kept that read for a node
with an endpoint because the move did not say whether the trace is sampled.

## Decision

- `CallMove` carries `sampled`: whether the sampled bit of the trace flags in the `traceparent` the call was
  admitted with is set. A call with no trace context, or a `traceparent` that is not a version, a 32-digit trace
  id, a 16-digit parent id and two hex digits of flags, is not sampled. One function of `ostrel-backend`
  (`is_sampled`) states this for every adapter, so two Backends cannot read the flag two ways; it decides nothing
  and the core's reading of the same text stays the authority for what is described.
- Every move of a call carries it, a replay too: the value is fixed at admission.
- Redis: `admit` stores it as the call hash field `sampled` (`1` or `0`), sent by the node as the last script
  argument; every script's move row ends with it. A call hash without the field is not sampled. The layout
  version does not move: the field is additive, a call written before it is read as not sampled, and nothing is
  released, so no migration is written.
- Memory: the move takes it from the call's stored record.

## Consequences

- The node's follow-up read of a call that ended is made only for a sampled trace (the core change follows in
  the same stage), which closes the departure [0451](0451-a-node-with-no-otlp-endpoint-has-no-exporter-and-reads-no-record-to-describe-an-ended-call.md) recorded.
- Conformance F382 pins it for a result, a cancel, a lost attempt and a Broadcast branch's result, with the
  bit combinations `00`, `01`, `02`, `03` and an unreadable context.
