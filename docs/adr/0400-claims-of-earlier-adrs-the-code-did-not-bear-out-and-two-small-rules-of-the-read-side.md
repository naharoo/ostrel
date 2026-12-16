# 0400. Claims of earlier ADRs the code did not bear out, and two small rules of the read side

- Status: Accepted. Amends [0379](0379-a-list-the-backend-returns-whole-is-paged-by-the-key-of-its-entries.md), [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md)
- Date: 2026-12-15
- Relation: Amends [0379](0379-a-list-the-backend-returns-whole-is-paged-by-the-key-of-its-entries.md), [0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md)

## Context

Four sentences of accepted ADRs said more than the code did. [ADR 0373](0373-recording-an-audit-entry-never-waits-for-the-backend-and-what-cannot-be-stored-is-reported-with-its-id-and-action.md) says each case is tested by holding the append open, which a start that stops or aborts, and Backend time that cannot be read, were not. [ADR 0379](0379-a-list-the-backend-returns-whole-is-paged-by-the-key-of-its-entries.md) says the lists are small, which `/revisions` is not while revision retention is deferred: every page reads every revision ever pushed, though each is only its metadata. [ADR 0390](0390-a-bulk-cancel-names-what-it-cancels-counts-what-it-cancelled-and-stops-at-the-first-failure.md) names the filter member `clientId`, which the spec's table writes `client_id`. A record whose Backend time cannot be read was logged with `ts=0`, which reads as a date.

## Decision

Each sentence is read as follows from now on. A start that ends before the node runs, and a record whose Backend time cannot be read, are tested by holding the append open as every other case is (ADR 0395 and the unit tests of the guard of a start). `/revisions` reads the metadata of every revision on each page, and that cost is accepted until revision retention is built. The bulk cancel body names its filter `client_id`, the spec's name; `clientId` is refused as an unknown field. A record whose Backend time could not be read is logged without a `ts` field, never with an epoch; the Backend never receives it. The call detail gives a grace in microseconds, `stopGraceUs`, as every duration of the Admin API.

## Consequences

No behaviour of an accepted ADR changes except the filter's name and the missing `ts`; the others state what the code already does.
