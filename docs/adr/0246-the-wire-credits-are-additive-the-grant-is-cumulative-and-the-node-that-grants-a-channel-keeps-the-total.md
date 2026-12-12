# 0246. The wire's credits are additive, the grant is cumulative, and the node that grants a channel keeps the total

- Status: Accepted
- Date: 2026-12-12

## Context

[§23.2](../spec/23-edge-grpc.md) says `Credits` and `SessionCredits` are an additive grant (`items`, `bytes` more than before), and [§16.4](../spec/16-streaming.md) and [§19.3](../spec/19-backend-abstraction.md) say the Backend's `grant(stream, granted_seq, granted_bytes)` is cumulative and keeps the larger of what is stored and what is given ([ADR 0240](0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md) decision 4). Something must turn the one into the other, say what a sender that sends past its grant has done, and say what the node does with an item it cannot append. [ADR 0245](0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md) already granted both channels their initial windows and appended item 1.

## Decision

1. **One node grants a channel, and it keeps the total.** The receiver of a channel grants it, so `down` is granted by the conversation of the caller's `Invoke` (from `Credits`) and `up` by the conversation of the Responder's Session (from `SessionCredits`). That conversation keeps, for the channel, the cumulative grant it intends: `items` and `bytes`. The first time it needs the total it reads it from `stream_state` (the Backend's value at that moment, which is the initial grant of ADR 0245 and nothing else, because no other node grants the channel); after that it adds each frame's `items` and `bytes` to it, saturating at `u64::MAX`, and calls `grant` with the whole total. The grant step is therefore idempotent and self-repairing: a `grant` whose answer was lost is followed by the next credit frame, which grants a total that contains it, and the node never repeats a grant on its own.
2. **A zero is not special.** A `Credits` frame with 0 items and 0 bytes adds nothing and is not sent to the Backend. A frame whose items or bytes would not move the total (saturated) is still sent.
3. **An item sent past the grant is a violation by the client, and is refused.** The node never queues an item: the writer node appends the item the client sent at the next `seq` of the channel as it comes, and the Backend answers `NoCredit` when the client sent more than it was given. The node does not hold the item back, does not wait for credit and does not repeat the append. The client's stream fails with `RESOURCE_EXHAUSTED` and the detail `an item was sent beyond the credit granted`, as any frame the protocol does not allow fails the stream; the Session of a Responder fails the same way. Withholding is the SDK's: its send awaits credit ([§16.4](../spec/16-streaming.md)). What the call then comes to (the caller's stream ending is a detach, the Session's ending interrupts the stream) is the ends of the stage that follows.
4. **An item that the Backend answers `SeqConflict` or `Closed` is refused the same way**, with its own detail (`the entry does not follow the last entry of the stream` with `INVALID_ARGUMENT`, `the stream is closed` with `FAILED_PRECONDITION`, on the stream of a caller and on a Session alike), and an entry the Backend failed ends the stream `UNAVAILABLE` with the detail `the entry could not be stored`: the client numbered an item the node does not accept, as an `END` that skips an item does ([ADR 0236](0236-the-sdk-numbers-a-half-close-and-the-writer-node-appends-the-seq-it-was-given.md)). A `Duplicate` is accepted and changes nothing.
5. **No pipelining.** The writer node sends entry n+1 only after the answer to entry n ([ADR 0240](0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md) decision 2): a caller's conversation awaits each append before it reads the next frame of the client, and a Session keeps the items of one attempt in one queue and has one append of it in flight. An append the Backend failed or did not confirm is not repeated: the client's stream fails `UNAVAILABLE` and nothing after the entry is sent, because a stream is never resumed ([§16.1](../spec/16-streaming.md)) and the entry is still the last one a later append could repeat as a duplicate.

## Consequences

- A conversation holds two numbers per channel it grants, and nothing outlives the conversation: a Session that resumes elsewhere starts again from the Backend's value, which is at worst lower than the total the old conversation intended, so an SDK that waits for credit it was promised waits for the next frame; the SDK of the stage that follows re-grants on resume.
- A client that miscounts is refused loudly and at once; an item is never taken past a window, and the memory of a channel stays the window.
- Item limits (`max_item_bytes`, `max_items`, validation of each item) and the outcomes they end a stream with are not part of this decision; they belong to the ends of stage 3 and are rows of [DEFERRED.md](../DEFERRED.md).

## Alternatives considered

- *Reading `stream_state` before every grant.* Two round trips per credit frame, and a grant whose answer was lost and which had applied would be added twice.
- *Queueing the item at the node until credit arrives.* It moves the memory of a slow stream into the node and hides a miscounting client; [§16.4](../spec/16-streaming.md) puts the wait in the sender.
