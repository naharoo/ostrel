# 0635. A streaming op whose window of bytes is below its largest item is refused

- Status: Accepted. Amends [0234](0234-the-call-header-payload-is-item-1-of-up-and-counts-against-its-grant-and-a-streaming-op-needs-a-window.md)
- Date: 2026-12-17

## Context

Nothing refused at contract time a `stream.window_bytes` of 0 or below `max_item_bytes`, which leaves the item that does not fit in the window never sendable.

## Decision

`STREAM_WINDOW_BYTES` (error): a streaming op needs `stream.window_bytes` of at least `stream.max_item_bytes` and at least 1, reported at the layer that supplied the window with both numbers.

## Consequences

A contract that relied on a smaller window than its largest item is refused; no such contract is in the repository.
