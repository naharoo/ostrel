# 0017. Observability

- Status: Accepted. Amended by [0035](0035-auxiliary-metric-labels.md) (L130)
- Date: 2026-12-03

## Context

A Call passes through a Caller, one or more Nodes, the Backend and a Responder, possibly over several Attempts. Operators need one trace across all of them, correlated logs, and metrics whose cardinality stays bounded. These items come from the former ledger section "Observability".

## Decision

- **L129.** W3C Trace Context end to end (traceparent, tracestate, baggage), SDK auto-inject from OTel context, carried in envelope through backend, responder SDK resumes trace; Ostrel spans `call` → `attempt` per invocation, handler span under attempt; OTLP export; retries child spans; attached duplicates get span links.
- **L130.** Logs carry call_id, op, group, trace_id, **span_id**. Metrics labels only op, group, exchange_pattern, outcome, node — NO trace_id/span_id/call_id; OpenMetrics exemplars optional, off by default.

## Consequences

- Trace context must survive the hop through the Backend, so it is part of the call envelope.
- Metric cardinality is bounded by the number of operations, Groups and Nodes; per-call investigation goes through logs and traces instead.
- Every SDK must integrate with OpenTelemetry in its language.
