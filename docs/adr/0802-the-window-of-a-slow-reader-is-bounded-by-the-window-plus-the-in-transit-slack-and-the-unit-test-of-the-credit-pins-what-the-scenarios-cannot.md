# 0802. The window of a slow reader is bounded by the window plus the in-transit slack, and the unit test of the credit pins what the scenarios cannot

- Status: Accepted
- Date: 2026-12-19

## Context

The end-to-end scenarios of the slow reader of the HTTP edge bound what the Backend holds by the window plus the slack `in_transit(window)` of `http_slow_reader.rs` (the events that fit in the window of the reader's stream and the one chunk the body's event channel holds), not by the window alone: they could not show that hyper's HTTP/2 flow control never lets fewer through than that slack, so their grant is killed with no relation to the reader, and they do not tell a credit given when an item is written into the event channel from one given when the body is polled past it. `the_credit_of_a_chunk_is_reported_when_the_body_is_polled_past_it_and_not_before` in `ostrel-edge-http/src/sse_test.rs` does. A reader whose HTTP/2 window is one byte (`a_reader_with_the_smallest_window_...` in `http_slow_reader.rs`) holds the same bounds and passes with no slack at all.

## Decision

- The slack stays, and the bound the scenarios assert is the window plus that slack. Pinning that hyper lets the whole window through would assert hyper's internals, so it is not pinned.
- The unit test of the credit is the pin of the rule the scenarios cannot tell: a regression to credit at write fails it. It is not to be weakened or deleted without a replacement that tells the same two apart.
- The row is deleted; no package is assigned.

## Consequences

The memory a slow reader can make a node hold is bounded by a number the scenarios assert and the unit test explains. A regression the scenarios would pass is failed by the unit test.
