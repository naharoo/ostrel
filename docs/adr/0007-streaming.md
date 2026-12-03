# 0007. Streaming

- Status: Accepted. Caller disconnect on streams amended by [0034](0034-stream-caller-disconnect-cancels.md)
- Date: 2026-12-03

## Context

Besides request-response, Ostrel supports the request-stream, stream-request and channel Exchange Patterns. Streams flow between Nodes through the Backend, so ordering, flow control, limits and failure behaviour must be defined. These items come from the former ledger section "Streaming".

## Decision

- **L56.** Streaming ops in scope: all four exchange patterns. Streaming = AT_MOST_ONCE only.
- **L57.** Per-direction stream channel in backend keyed by call_id (Redis stream key per direction, bounded); not pub/sub.
- **L58.** In-order per direction with sequence numbers; gap → stream broken.
- **L59.** Credit-based flow control end to end (like RSocket REQUEST_N); window in Op Policy (default 64 items + byte limit).
- **L60.** `timeout` (max total, can be hours, capped) + `idle_timeout`.
- **L61.** `max_item_bytes`, optional `max_items`; every item validated (per-op option to disable).
- **L62.** Half-close supported; error mid-stream → final frame with outcome; delivered items stay delivered; cancellation propagated.
- **L63.** No retries, no re-attach, no dedup, no broadcast for streams.
- **L64.** Same-node in-memory bypass optimization deferred.

## Consequences

- Streams are not resilient to Node loss: they end with `STREAM_INTERRUPTED` and the application restarts them.
- Credit accounting and sequence numbers must be correct end to end; they are a property-test hotspot.
- Every stream item makes a Backend round trip, even when Caller and Responder share a Node, until the bypass optimisation is built.
- Per-item validation costs CPU; operations can opt out.
