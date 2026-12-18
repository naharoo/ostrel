# 0681. The review of each page beside its reference page is indexed, and a departure is either already decided or written as new

- Status: Accepted
- Date: 2026-12-17

## Context

The milestone asks that every built page be shown beside its reference page and that no departure go unexplained.

## Decision

`m7_ui::reference` writes screenshots of each page and reference, in both themes and per role, with an `INDEX.md` that lists each page's departures tagged `[list]` (the milestone's table), `[0608]` or `[NEW]`; a unit test fails where a page has no departures written or a departure has no tag. The review also changed the pages: stat order, health and outcome badges, the Call panel's rows, the op page's layers legend and facts, the ops filters and Expose column, the contract's diff button and revisions table, the diff's glyphs, and the contracts' content hash.

## Consequences

The `[NEW]` departures are the maintainer's to accept or ask for; they are small and visual.

## Amendment (round F2)

The review beside the reference was made by eye; the index is the record of it, and its test checks only that every departure carries a kind and that every page of the review has a section, which may say there is no departure. The number of screenshots the review writes is asserted exactly.
