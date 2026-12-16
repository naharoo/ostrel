# 0478. The drain waits for span reads for half its slice and exports with the rest

- Status: Accepted. Amends [0463](0463-a-drain-ends-the-control-ports-writes-then-the-span-reads-then-flushes-while-the-lease-is-given-up-and-the-audit-log-is-finished-last.md). Amended by [0490](0490-a-description-the-drain-gave-up-on-is-counted-lost-once-and-exports-nothing-when-its-read-finishes.md)
- Date: 2026-12-15

## Context

The drain spent the whole flush slice waiting for the detached record reads that describe ended calls, and gave up
without exporting when they did not finish. One slow read therefore cost every span already queued, though the
collector was healthy.

## Decision

- The wait for the descriptions in flight takes at most half of the slice, as the wait for writes takes half of the
  time left.
- The export of what is queued then always runs, with what is left of the slice, whatever the reads did.
- A description still running when its wait ends is counted lost, one drop per description, and the flush reports
  `TimedOut` even when the export itself finished in time.

## Consequences

- A read the Backend answers slowly loses its own spans only. The queued spans are exported if the collector
  answers.
- A description that would have finished between half the slice and the whole slice is now lost; the reads are
  bounded by the Backend's command timeout, which is the limit that matters.
