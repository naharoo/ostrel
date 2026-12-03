# 0035. Auxiliary metric labels

- Status: Accepted. Amends L130 in [0017](0017-observability.md)
- Date: 2026-12-03

## Context

L130 restricts metric labels to op, group, exchange_pattern, outcome and node. Several useful metrics (stream direction, dedup results, quota rejections, per-listener and Backend operation metrics) need other labels that are equally bounded. The rule's intent is bounded cardinality, not this exact list.

## Decision

Approved metric labels beyond L130's core set:

- `direction` (up/down);
- `result` (dedup results);
- `quota` (configured quota name);
- bounded infrastructure labels: `listener`, `kind`, `method`, `surface`, `reason`, `operation`, `version`, `protocol`.

All are bounded enums or names defined by config or contracts. Per-call identifiers (trace_id, span_id, call_id, client ids, user attributes, tenants) remain forbidden.

## Consequences

- Metrics can break down by the dimensions operators need without unbounded cardinality.
- Any further label still needs an ADR.
- Per-client and per-tenant breakdowns are not available as metrics; they come from logs and traces.
