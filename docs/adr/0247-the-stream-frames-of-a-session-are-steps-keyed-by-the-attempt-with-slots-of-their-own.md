# 0247. The stream frames of a Session are steps keyed by the attempt, with slots of their own

- Status: Accepted
- Date: 2026-12-12

## Context

[ADR 0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md) designs the concurrent conversation of a Session and leaves the stream frames to M3e: steps keyed by the attempt, a bound of their own (`STREAM_STEPS_IN_FLIGHT`) so that a slow stream cannot fill the slots a result or a heartbeat needs, and a cap on the frames of one stream parked at the Session, whose values are "M3e's to choose". The frames a Responder sends for a stream are `SessionItem` (an append to `down`), `SessionHalfClose` (an `END` appended to `down`) and `SessionCredits` (a grant of `up`, [ADR 0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md)). A `Result` after them keeps its existing step (`Done::Report`) and its existing rule: it waits for every earlier step of its attempt.

## Decision

1. **Three new kinds of step, `Done::StreamAppend`, `Done::StreamHalfClose` and `Done::StreamGrant`, each keyed by the attempt.** A frame of a stream is parked in the order the Responder sent it, in the one queue that already holds the reports and the heartbeats, and is begun when no step ahead of it names its attempt: the rule that orders a report and a heartbeat of one attempt orders every frame of it. Items of one attempt are therefore appended one at a time and in `seq` order, and a half-close is appended after the last item it follows; two attempts' streams proceed at once. A `Result` waits for the stream frames of its attempt read before it (and a stream frame read after a `Result` is refused as one for an attempt the Session has no stream of).
2. **The slots.** A step of a stream frame counts against `STREAM_STEPS_IN_FLIGHT` (4) and not against the 16 of `STEPS_IN_FLIGHT`, which results, claims and heartbeats keep for themselves; a Session has therefore at most 20 steps in flight and a slow stream can hold at most 4 of them. The two counts are kept apart (the stream steps are counted when they begin and end), and a frame that waits for a stream slot waits in the one parked queue.
3. **The cap on parked frames of one stream** is `STREAM_FRAMES_PARKED` (32) per attempt. The conversation reads a frame only while the Session has room (`has_room`), and a Session whose parked frames of some attempt are at the cap has none: it reads no further frame until a step of that stream ends, which holds back the frames of the other attempts behind it. [ADR 0232](0232-the-session-conversation-runs-its-backend-steps-concurrently-and-the-loop-alone-books-them.md) accepts that wait; its length is one Backend call per step of the stream. What is guaranteed, and tested, is that a result or a heartbeat already read is begun at once whatever the stream is doing.
4. **A stream frame for an attempt the Session holds no stream of, or for a direction its pattern lacks, is a violation of the protocol** (`INVALID_ARGUMENT`, `a stream frame names an attempt that is not a stream this Session holds`): the Session knows the attempt from its claim, and only the three streaming patterns have a channel to write. A `SessionItem` or a `SessionHalfClose` for a call whose Responder sends no items (`STREAM_REQUEST`) and a `SessionCredits` for one that receives none (`REQUEST_STREAM`) are refused `INVALID_ARGUMENT` with the detail `the exchange pattern of the call takes no such item, credit or half-close frame from its responder`. The Session forgets the stream of an attempt when it reads the attempt's `Result`.
5. **A step's answer is booked by the loop, which writes the frames it produces.** `StreamAppend` and `StreamHalfClose` produce none (the Responder is told nothing: its credit is the grant the node forwards, [ADR 0248](0248-a-node-reads-the-channel-it-forwards-from-its-own-position-and-learns-of-credits-by-notification-and-by-poll.md)); a step the Backend refused (`NoCredit`, `SeqConflict`, `Closed`) or failed fails the Session with the status of [ADR 0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md); the attempts it held end with their leases.
6. **A Session that ends** (a drain, a token that ran out, a Responder that stopped sending) finishes and books the stream steps in flight as it does every other step, and begins none of the frames that were parked: `Ending` already says "reads no frame and begins nothing new". What a parked stream frame costs the stream is the interruption of stage 3.

## Consequences

- The ordering rule of the table of ADR 0232 for stream frames now has code and tests: items in `seq` order, a half-close after the last item, a result after the half-close it answers.
- 20 is the most steps a Session has in flight; the Backend's connections for the other Sessions of the node are still not exhausted by one stream.
- The values 4 and 32 are chosen, not measured; the streaming benchmarks of M3g are where they are measured, and a row of [DEFERRED.md](../DEFERRED.md) says so.

## Alternatives considered

- *One bound for everything.* A slow stream would fill the 16 slots and starve results and heartbeats: the failure the ADR 0232 note names.
- *A task per stream that appends on its own.* A second owner of the Session's state and a second writer of frames; the loop stays the only one.
