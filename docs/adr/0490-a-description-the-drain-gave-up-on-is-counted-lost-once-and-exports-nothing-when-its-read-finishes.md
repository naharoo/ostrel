# 0490. A description the drain gave up on is counted lost once and exports nothing when its read finishes

- Status: Accepted. Amends [0478](0478-the-drain-waits-for-span-reads-for-half-its-slice-and-exports-with-the-rest.md)
- Date: 2026-12-15

## Context

[0478](0478-the-drain-waits-for-span-reads-for-half-its-slice-and-exports-with-the-rest.md) counts each description
still running when the wait ends as lost, and leaves the detached task running. If its read then finished, it handed
its spans to the sink: they were exported although counted lost, or dropped and counted a second time if the exporter
was gone. The count was exact only for a read that never finished.

## Decision

- Giving up is one step of the pending ends, `abandon`: it ends the generation of the descriptions that have not
  handed their spans over and answers how many they were, which the drain counts as lost.
- A description hands its spans over only through its room, and only while its generation stands: one the drain gave
  up on hands over nothing. One that handed over before the drain, and one that ended without spans, are not counted.
- The count of descriptions in flight is read by tests alone.

## Consequences

- "Counted lost" of 0478 is exact in both directions: each lost description is counted once and never exported.
