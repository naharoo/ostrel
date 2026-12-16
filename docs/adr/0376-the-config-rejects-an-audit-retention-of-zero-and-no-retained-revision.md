# 0376. The config rejects an audit retention of zero and no retained revision

- Status: Accepted. Amends [0356](0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md)
- Date: 2026-12-14
- Relation: Amends [0356](0356-the-adapters-are-given-the-retention-at-construction-and-their-trims-agree-by-reads-that-hide-what-trims-leave.md)

## Context

`registry.retained_revisions: 0` silently became 1 at the node, and `audit.retention: 0s` made every record invisible at once.

## Decision

Both are structural violations: `audit.retention` and `registry.retained_revisions` must be greater than zero, in `ostrel-config` with the exact violation `must be greater than zero` at each key.

## Consequences

A config that held either value no longer starts.
