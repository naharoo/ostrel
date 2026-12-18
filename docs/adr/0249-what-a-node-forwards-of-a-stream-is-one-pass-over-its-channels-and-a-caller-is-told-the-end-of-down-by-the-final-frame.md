# 0249. What a node forwards of a stream is one pass over its channels, and a caller is told the end of `down` by the `Final` frame

- Status: Accepted; decisions 4 and 7 amended by [0250](0250-a-call-is-never-finished-to-its-caller-after-a-drain-that-did-not-reach-the-end-of-down.md). Amended by [0630](0630-a-gap-in-a-streams-channel-ends-the-call-interrupted-with-seq-gap.md)
- Date: 2026-12-12

## Context

[ADR 0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) says which node reads which channel and what wakes it, and leaves open how the reading sits in the two conversations that have a loop of their own (the caller's `Invoke` and the Responder's Session, [ADR 0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md)), what a node does when a read fails, and what the caller learns of the end of `down`: `InvokeServerFrame` has `Item` and `Credits` for a stream and no half-close frame.

## Decision

1. **A pass is the unit of forwarding.** A pass reads the channel the client receives on, batch after batch while a read filled its batch ([ADR 0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) decision 2), then the grant of the channel the client sends on, and returns the entries and the credits in that order; the conversation writes the frames. The caller's `Invoke` and the Session pass the same way (`StreamForward`), and neither reads a channel anywhere else. The credits are read when a notification woke the stream, and at a poll only while the client has used all it was told (its items or its bytes, as counted from the grant it was told).
2. **In the Session a pass is a step of the streams, one at a time per stream.** It counts against `STREAM_STEPS_IN_FLIGHT` with the steps that write frames ([ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md)) and is not held back by the writes of the same attempt, which are the other direction. A wake or a poll that comes while a pass is in flight is kept and the next pass begins when the one in flight is booked. The loop writes the frames of a pass when it books it. A Session that is ending begins none, and the Session forgets the stream (and drops its watch) when it reads the attempt's `Result`.
3. **A Session starts forwarding after it sent the invocation.** The watch of the call is opened before the invocation is sent, so that nothing a caller writes after it is missed, and the stream is opened (and its first pass due) only once the invocation frame was written: the first frames after an invocation are the entries of its stream.
4. **A read that fails is not the stream's failure.** The pass keeps what it read before the failure, leaves its position where it was, and the next wake or poll reads again: a Backend that fails a read costs the stream a poll interval, and the Responder or the caller is never told. A stream that cannot be read for good ends by the means of stage 3 (idle, deadline, interruption).
5. **A gap stops the forwarding of its channel.** The entries before it are forwarded, the reader is dropped and the node logs an error; ending the stream `STREAM_INTERRUPTED` with `SEQ_GAP` is not built: a row of DEFERRED.md owns it (M3g).
6. **The end marker of `down` is no frame.** The reader forwards `Item` and stops at the end marker; the caller learns that the Responder has nothing more to send from the `Final` frame, as [§16.7](../spec/16-streaming.md) says of a channel ("the call ends when the responder completes"). The end marker of `up` is the `SessionHalfClose` the Responder is sent.
7. **The caller is sent every item before its `Final` frame.** A Responder's items are written to `down` before its `Result`, because the Session parks a `Result` behind the stream frames of its attempt ([ADR 0247](0247-the-stream-frames-of-a-session-are-steps-keyed-by-the-attempt-with-slots-of-their-own.md) decision 1). The `Invoke` conversation therefore passes once more, for the entries alone, when it finds the call finished, and writes them before the `Final` frame.
8. **The caller counts `up` from the window of its call.** The caller's node is told what `up` was granted at admission (`AdmittedCall.up_window`), because the grant the Backend holds when its conversation starts may already include what the Responder added ([ADR 0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md) decision 5). A Session counts `down` from `Invocation.initial_credits` and `initial_credit_bytes`.
9. **Instances are named for the loop registry.** The poll is the loop `stream-poll` and the watch mark the loop `call-watch`, each an instance named by the call for the caller's conversation and `<call id>/responder` for the Session's, so that a node that serves both parties of one call keeps them apart.

## Consequences

- A stream costs its node one read of the channel per wake and one per poll interval while its reader is active, and a read of the grant per wake and per poll while its client is blocked. A client that has credit left and a reader that ended poll nothing.
- A client that has credit left in items but too few bytes for the item it wants to send is not seen as blocked, so only a notification tells it of credit that arrived; [DEFERRED.md](../DEFERRED.md) says so.
- Forwarding to a Responder is correct only if its Session lives: a stream is never resumed ([§16.1](../spec/16-streaming.md)).

## Alternatives considered

- *A task per stream that writes the frames itself.* A second writer of the Session's frames and a second owner of its state; the loop stays the only one.
- *Sending the half-close of `down` to the caller as a frame.* The wire has none; adding one is a change of the protocol, which is not this stage's.
