# 0250. A call is never finished to its caller after a drain that did not reach the end of `down`

- Status: Accepted. Amends [0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md)
- Date: 2026-12-12

## Context

[ADR 0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md) decision 4 leaves a failed read to the next wake or poll, and decision 7 has the caller's conversation drain `down` once before it writes `Final`. Nothing reads again after the drain, so a failed read (or a gap) at that moment sent `Final{OK}` with items missing and no error, which breaks [§16.7](../spec/16-streaming.md): the final frame follows the last item. The channels of a finished call are deleted one minute after it ends ([§16.8](../spec/16-streaming.md)), so a retry cannot go on for ever.

## Decision

1. **A drain reports whether it read the channel to its end** (every read answered, the last batch not full, no gap, or the end marker found). A stream with no reader of `down` has nothing to read and is complete.
2. **`Final` is sent only after a complete drain.** After an incomplete one the caller's RPC ends `UNAVAILABLE` with the detail `not every item the Responder sent could be forwarded`, after the items that were read. This amends decisions 4 and 7 of ADR 0249: a failed read is retried by the next wake or poll while the call runs, and not at the end.
3. **Fail, not retry.** Retrying at the next poll would need a bound that the one minute of retention leaves little room for, and would hold the caller on a call whose outcome is known. The outcome of the call is recorded and the caller can read it (`GetCall`); a stream is never resumed, so the items it missed are not recoverable.
4. **"Reaches the end" is this**: every read was answered, the last batch was not full, no gap was found (by this pass or an earlier one: a forward remembers a gap), or the end marker was found. The end marker itself is not required, because a request-stream Responder need not half-close. It is enough that the channel was read to what it holds because the Session records a `Result` only after the earlier stream appends of its attempt ([ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) decision 1): a change to that ordering breaks the drain. A gap ends the call this way too; ending it `STREAM_INTERRUPTED` with `SEQ_GAP` is not built: a row of DEFERRED.md owns it (M3g).

## Consequences

- A Backend that fails the one read at the end costs the caller its stream, never a silently shortened one.
- A caller that sees this status does not know the call's outcome until it asks for it.
