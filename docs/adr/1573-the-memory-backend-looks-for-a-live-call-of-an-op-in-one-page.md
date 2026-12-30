# 1573. The memory Backend looks for a live call of an op in one page

- Status: Accepted. Amends [1516](1516-a-contract-deletion-closes-its-ops-to-admission-on-every-shard-before-it-looks-for-their-calls.md)
- Date: 2026-12-30

## Context

The look for a call of an op that has not ended and has not expired is paged on the shardable surface: it answers `Found`, `Clear` or `More { after }`, so that a shard that holds many calls is read in bounded steps. The in-memory shard answered in pages too, and its `More` branch returned a call that had not ended and had expired. In memory a call expires only once it has ended, so a call that has not ended is always live: no member of a page could be skipped, and `More` could not be answered with any state a test could build.

## Decision

`look_for_live_call` of the memory Backend reads the calls once and answers `Found` for the first call of the op that has not ended and has not expired, and `Clear` otherwise. It never answers `More`, and its `after` and page-size arguments are not used. The `More` answer stays in the type, for the Redis shard, which pages the index of the calls of the op in flight.

## Consequences

The conformance suite and the router treat a one-page answer as any other. The memory shard no longer has a branch that nothing can reach, and the first test of it is one page. If a call of the memory Backend ever expires while it has not ended, this look becomes paged again.
