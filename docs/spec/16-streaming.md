# 16. Streaming

## 16.1 Scope

`REQUEST_STREAM`, `STREAM_REQUEST`, `CHANNEL`. Always `UNICAST`, `AT_MOST_ONCE`; no retries, no dedup, no broadcast, no re-attach.

## 16.2 Channels

Each streaming call has up to two backend **stream channels** keyed by call_id:
- `up`: caller → responder items (`STREAM_REQUEST`, `CHANNEL`); the initial `CallHeader` payload, if any, is item seq 1 of `up` for those two patterns and counts against its initial grant, in items and in bytes, as any item does [SD: the first frame MAY carry no payload]. A `REQUEST_STREAM` has no `up` channel: its `CallHeader` payload is the request and costs no credit ([ADR 0234](../adr/0234-the-call-header-payload-is-item-1-of-up-and-counts-against-its-grant-and-a-streaming-op-needs-a-window.md)).
- `down`: responder → caller items (`REQUEST_STREAM`, `CHANNEL`).

Channels are ordered, bounded logs (Redis: one Redis Stream key per direction, [§21](21-backend-redis.md)). They are **not** pub/sub.

## 16.3 Sequence numbers

Items carry `seq` starting at 1, contiguous per direction. The writer node appends with the next seq; `append` is idempotent for an identical `(seq, payload_hash)` and fails with `SeqConflict` otherwise. A reader that observes a gap (e.g. trimmed or lost entry) terminates the stream with `STREAM_INTERRUPTED` (detail_code `SEQ_GAP`). The `END` marker of a half-close is numbered by the client like an item: the writer node appends it with the `seq` its client's `HalfClose` or `SessionHalfClose` carries, which is one past the last item the client sent. An `END` has no payload, so a second one with the `seq` of the stored `END` is the same entry and `append` is idempotent for it; a half-close whose `seq` is not the one that follows the last item the writer node appended ends the stream `STREAM_INTERRUPTED` (detail_code `SEQ_GAP`) like any other gap ([ADR 0236](../adr/0236-the-sdk-numbers-a-half-close-and-the-writer-node-appends-the-seq-it-was-given.md)).

## 16.4 Credit-based flow control

- Each channel has a cumulative **grant**: `granted_seq` (highest seq the receiver accepts) and `granted_bytes` (cumulative bytes accepted). Initial grant = `window_items` items / `window_bytes` bytes, so an op's `stream.window_items` is at least 1 (`STREAM_WINDOW_ITEMS`, [§9.6](09-registry.md)). The initial grant of `down` is the caller's `CallHeader.initial_credits` items and `CallHeader.initial_credit_bytes` bytes, each 0 meaning the policy's window and each capped by it; the node sends the result to the responder in `Invocation.initial_credits` and `Invocation.initial_credit_bytes` ([ADR 0235](../adr/0235-the-initial-grant-has-a-byte-side-and-bytes-are-always-part-of-a-grant.md)).
- The receiver (SDK) grants credits as its application consumes items (`Credits{n}` frames); the receiving node converts them into cumulative grants via `backend.grant(stream, granted_seq, granted_bytes)`.
- The sending node only appends when `seq ≤ granted_seq` and `cum_bytes + len ≤ granted_bytes`; otherwise it withholds credits from its local sender (the SDK's send call awaits). `append` enforces the grant atomically (`NoCredit` error).
- **How the sending node learns about grants**: `grant` publishes `StreamActivity` on `Call(call_id)`; in addition, while the sender is blocked (or holds fewer credits than its client could use) its node polls `stream_state(stream)` ([§19.3](19-backend-abstraction.md)) every 200 ms [SD]. The node forwards new credits to its own client (`Credits` frame to callers, `SessionCredits` to responders) as `granted − sent`.
- The `END` (half-close) marker never requires credit, so half-close cannot deadlock.
- End-to-end effect: a slow consumer stops a fast producer; backend memory per stream is bounded by the window.
- For the HTTP SSE edge the node grants credits only as fast as the HTTP connection drains (TCP backpressure).

## 16.5 Timeouts

- `timeout`: maximum total duration (may be hours; capped by `caps.max_timeout`).
- `idle_timeout`: if no item is appended in either direction for `idle_timeout`, the `STREAM_IDLE` reaper ends the stream with `DEADLINE_EXCEEDED` (detail_code `IDLE_TIMEOUT`) and cancels the responder. [SD] The clock starts at the call's claim by a responder, so that a stream nobody has yet taken up is not idle; it is reset by each item, exactly as the general rule above says ([ADR 0243](../adr/0243-the-claim-of-a-streaming-call-arms-its-idle-entry.md)).

## 16.6 Limits and validation

The first item of `up`, the `CallHeader` payload of a `STREAM_REQUEST` or a `CHANNEL`, is judged at admission: it is limited by the smaller of `max_item_bytes` and `window_bytes` (an item larger than the window can never be granted) with `REJECTED/PAYLOAD_TOO_LARGE`, and it is always decoded against the op's request type (`REJECTED/INVALID_ARGUMENT`), the rules of its message being checked where `validate_items` is true [SD] ([ADR 0245](../adr/0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md)). The `CallHeader` payload of a `REQUEST_STREAM` is its request, limited by `max_request_bytes`. A `STREAM_REQUEST` or `CHANNEL` whose contract sets an `authz.call`, a `group_selection.target` or a quota key that reads `request` must carry its first item in the header, or the call is refused `REJECTED/INVALID_ARGUMENT`, so that the call rules judge the caller's real first item [SD].

`max_item_bytes` per item (`REJECTED/PAYLOAD_TOO_LARGE` for caller items; `RESPONDER_FAILED/PAYLOAD_TOO_LARGE` for responder items) and optional `max_items` per direction (exceeding ends the stream with the same outcomes, detail_code `MAX_ITEMS`). If `validate_items` (default true) every item is decoded and validated by the node receiving it from the client before `append`; failures end the stream (`REJECTED/INVALID_ARGUMENT` for caller items, `RESPONDER_FAILED/INVALID_RESPONSE` for responder items).

## 16.7 Termination

- **Half-close**: either side may close its sending direction (`HalfClose` frame) → an `END` marker, numbered by the `seq` the frame carries ([§16.3](16-streaming.md)), is appended to its channel. For `STREAM_REQUEST`, after the caller half-closes, the responder returns the single response (or error). For `CHANNEL`, each direction closes independently; the call ends when the responder completes with a final outcome.
- **Final outcome**: the responder's completion (`OK`, `APP_ERROR`, `RESPONDER_FAILED`), cancel, deadline, idle timeout, or interruption. Delivered items stay delivered; the final frame follows the last item.
- **Cancellation**: caller `Cancel` frame or explicit cancel ([§17](17-cancellation-detach-attach.md)) → propagated to the responder (cooperative); the caller gets `CANCELLED` immediately.
- **Caller detach or disconnect** (a `Detach` frame, or the caller's `Invoke` stream or SSE connection closed without `Cancel`): an **immediate cancel** of the streaming call. The node holding the caller's stream calls `cancel` with reason `caller detached`; the call's final outcome is `CANCELLED` with detail_code `CALLER_DETACHED`, and the responder is cancelled as for any cancel ([§17.3](17-cancellation-detach-attach.md)). Streams cannot be re-attached, so waiting for `idle_timeout` would only waste responder capacity. A caller found gone while the node drains is not a caller that left: the drain's own cut of its connections is the drain's to end, `STREAM_INTERRUPTED` after `stream_drain_grace` ([§22](22-clustering-reapers.md)), whichever listener served the caller [SD] ([ADR 0340](../adr/0340-a-caller-found-gone-while-the-node-drains-is-not-a-departure-and-each-listener-says-so.md), [ADR 0342](../adr/0342-a-departure-is-one-rule-on-both-edges-and-a-write-that-finds-the-caller-gone-is-one-too.md)). This amends L67 for streaming calls only ([ADR 0034](../adr/0034-stream-caller-disconnect-cancels.md)); a node death under the caller is an interruption (below), not a detach.
- **Interruption**: if the node serving the caller's stream or the responder's Session dies or drains, or the Session carrying the stream drops, the stream ends `STREAM_INTERRUPTED` for the surviving side. Detection: immediate when the node observes the drop locally; otherwise via the `NODE_LEASE` reaper ([§22.2](22-clustering-reapers.md)), which interrupts all streaming calls whose `caller_node` or attempt `node_id` is the dead node. A responder that reconnects after a Session drop does not resume streams; its SDK aborts their handlers' I/O (the handler sees a cancelled context).

## 16.8 Retention

Items are trimmed once read past (`read(from_seq)` allows trimming `< from_seq`); channels are deleted at call completion + 1 min [SD].
