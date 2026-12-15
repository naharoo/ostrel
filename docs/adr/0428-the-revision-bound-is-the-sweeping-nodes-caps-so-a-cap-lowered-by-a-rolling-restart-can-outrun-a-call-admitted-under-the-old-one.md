# 0428. The revision bound is the sweeping node's caps, so a cap lowered by a rolling restart can outrun a call admitted under the old one

- Status: Accepted. Amends [0409](0409-the-adapters-are-given-the-retained-count-and-the-one-summed-age-at-construction.md)
- Date: 2026-12-15

## Context

[ADR 0409](0409-the-adapters-are-given-the-retained-count-and-the-one-summed-age-at-construction.md) says
"changing a cap needs a restart" and hands each adapter one summed age built from the caps of the node that
builds the Backend. Any node's sweeper deletes for the whole cluster. A restart does not end the calls admitted
under the old caps.

## Decision

- Recorded, not coded: during a rolling restart that lowers `caps.max_timeout`, `caps.max_result_retention` or
  `caps.max_dedup_window`, a node already on the new config sweeps by the shorter bound, and a call admitted
  earlier under the larger caps, whose policy snapshot names a revision the sweep then deletes, is answered
  `Unreadable` where nothing was deleted before the sweep existed.
- The extra day of the bound covers a decrease of less than a day. A larger decrease is made after the calls
  admitted under the old caps have ended, or accepted.
- The row of `DEFERRED.md` about the revision fallback carries the same case, since the fallback to the latest
  revision is what would make such a call readable.

## Consequences

- No code changes. The operator who lowers a cap by more than a day is told by this record and the row.
