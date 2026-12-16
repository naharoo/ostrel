# 0447. An invocation carries the attempt span's context

- Status: Accepted. Amended by [0460](0460-a-spans-attribute-values-are-as-closed-as-its-keys-and-a-responder-gets-a-context-for-a-call-whose-caller-sent-none.md)
- Date: 2026-12-15

## Context

`Invocation.trace` carried the caller's own `traceparent`, so a Responder's handler span became a child of the caller's
span and skipped the call and attempt spans, though the contract says it carries the attempt span's context.

## Decision

The gRPC edge delivers the trace of the call with the attempt's span id as the parent id and the caller's trace id,
flags, `tracestate` and `baggage` unchanged. A context nobody can read is delivered as it is.

## Consequences

A Responder that reads `Invocation.trace` now sees the attempt span as its parent, as the contract says. One that
compared the parent id with the caller's span id would see a different id; none in this repository does.
