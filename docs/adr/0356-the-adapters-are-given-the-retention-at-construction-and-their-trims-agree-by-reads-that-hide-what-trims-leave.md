# 0356. The adapters are given the retention at construction and their trims agree by reads that hide what a trim leaves

- Status: Accepted; Amended by [0376](0376-the-config-rejects-an-audit-retention-of-zero-and-no-retained-revision.md), [0409](0409-the-adapters-are-given-the-retained-count-and-the-one-summed-age-at-construction.md)
- Date: 2026-12-14

## Context

`sweep` takes a kind and a batch and neither `audit.retention` nor `registry.retained_revisions`, and [§21](../spec/21-backend-redis.md) has the audit stream trimmed at append. The conformance suite needs both adapters to behave alike to the microsecond.

## Decision

Each adapter is given `Retention` (the port type of `ostrel-backend`: the audit retention and the retained revisions) when the root builds it: `MemoryBackend::with_retention` and `RedisSettings::with_retention`; the defaults are those of the config. The conformance suite fixes `CONFORMANCE_RETENTION` and every factory builds with it. An audit event is **kept while its time plus the retention is after Backend time**, to the microsecond. The Redis adapter measures an event by the time it carries, in the id of its stream entry: an append trims `MINID` to the millisecond of `now - retention`, so it never deletes an unexpired event but may leave one up to a millisecond past its end; the Audit sweep deletes from the oldest entry on while the entry's own time is past retention, up to its batch, and stops at the first that is not; a listing hides every event past retention by its own time. The two trims therefore never disagree about what is visible; they only differ in what is already deleted. The memory adapter deletes exactly at append and in the sweep and hides by the same rule.

## Consequences

A record past retention is gone from a listing at the instant it expires, driven by the injected clock (F363); a sweep deletes the remainder (F364) and an append deletes what expired (F365). Revision retention reuses the type and the construction; its sweep is not built yet and both adapters still refuse it.

## Alternatives considered

A retention argument on `sweep`: rejected because the port would change for every adapter and caller, and the Redis append, which has no sweep to carry it, needs the value anyway.
