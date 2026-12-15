# 0450. A trace the node starts is sampled by comparing its id with the ratio

- Status: Accepted. Amended by [0464](0464-every-dropped-span-is-reported-by-the-export-task-on-its-own-interval-an-invalid-sample-ratio-refuses-the-start-and-a-caller-that-sets-the-sampled-flag-costs-the-node-a-bounded-queue.md)
- Date: 2026-12-15

## Context

A call that arrives with no usable `traceparent` starts a trace at admission (ADR 0444). §28.1 says root spans are
sampled at `otlp.sample_ratio`; every node must agree on a trace, and the answer must be stored with the call so the
spans of later nodes follow it.

## Decision

The first four bytes of the low half of the trace id, read as a fraction of 2^32, are compared with the ratio: below it
is sampled. The node draws the id, so the decision is a function of the id alone, and it is written into the trace
flags of the `traceparent` the call is stored with. A trace a caller names keeps the caller's flags whatever the ratio
(parent-based). A node with no `observability.otlp` samples nothing it starts. A ratio of 1 samples every trace and 0
none.

## Consequences

Two nodes agree without talking. The ratio is read once at start; changing it needs a restart.
