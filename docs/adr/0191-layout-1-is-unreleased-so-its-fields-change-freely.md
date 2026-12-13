# 0191. Layout 1 is unreleased, so its fields change freely

- Status: Accepted. Amended by [0280](0280-the-redis-layout-is-version-2-because-the-call-hash-holds-a-forwarded-token-and-layout-1-migrates-to-it.md): the layout is bumped to 2
- Date: 2026-12-09

## Context

The rule of the port ([§19.3](../spec/19-backend-abstraction.md) and [Appendix D](../spec/d-redis-key-schema.md), `check_layout` in `ostrel-backend`) is that a layout change provides forward migrations and keeps nodes of layout N−1 working during a rollout, or makes a node refuse to start with a clear message. [0190](0190-span-ids-are-stored-on-the-call-and-on-each-attempt-the-node-draws-them-and-the-backend-keeps-the-first.md) stores a span id on each call and each attempt, and [0192](0192-the-backend-stamps-a-progress-report-with-its-own-time.md) stores the time and the id of a progress report.

## Decision

- **Layout 1 has not been released and no deployed node writes it, so its fields change freely until the first release.** `LAYOUT_VERSION` stays `1` and no migration is written for these fields. The rule above binds from the first release on.
- **A record has the fields its writer gave it.** A call has its span id, an attempt has the id of its dispatch and a report has its time: the types say so (`SpanId`, not `Option<SpanId>`), and no reader handles a record written without them.

## Consequences

- A Redis hash written by a build before this change is not read by this one. No such hash exists outside a development machine, whose Redis is flushed.
- The first release fixes layout 1, and the changes after it follow the rule of the port.

## Alternatives considered

- **Keep readers for records written without the fields.** Rejected by the maintainer: there is no node and no record of that kind to keep working, and the code and tests for it would be dead.
