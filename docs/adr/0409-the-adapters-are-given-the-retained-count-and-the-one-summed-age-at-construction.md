# 0409. The adapters are given the retained count and the one summed age at construction

- Status: Accepted. Amends [0356](0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md), [0066](0066-expiry-sweeping-results-and-notifications-in-the-backend.md). Amended by [0428](0428-the-revision-bound-is-the-sweeping-nodes-caps-so-a-cap-lowered-by-a-rolling-restart-can-outrun-a-call-admitted-under-the-old-one.md)
- Date: 2026-12-15

## Context

[ADR 0356](0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md) hands each adapter `Retention` with the audit time and the retained count. The age bound of a revision, `caps.max_timeout + max(caps.max_result_retention, caps.max_dedup_window) + 1 d`, is a function of the config, and an adapter computes no timeout. Amends 0356.

## Decision

- `Retention` gains `revision_age`, the one already-summed bound; its default is the sum of the default caps (four hours, seven days and one day).
- The root computes the sum in `node::node_started::retention` from `caps`, saturating, and hands it with `registry.retained_revisions` to the memory and Redis adapters. Neither adapter reads a cap.
- Redis passes the count and the bound in microseconds to the sweep script as arguments.
- The config already rejects `registry.retained_revisions` of zero ([ADR 0376](0376-the-config-rejects-an-audit-retention-of-zero-and-no-retained-revision.md)), so the count is always at least one and the latest revision is always inside it.

## Consequences

- The cap values reach the adapters only through one number; changing a cap needs a restart, as every cap does.
- A Backend built without `with_retention` keeps the defaults, which are the config's defaults.
