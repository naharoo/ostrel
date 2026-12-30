# 0248. A node reads the channel it forwards from its own position, and learns of credits by notification and by poll

- Status: Accepted; the open question of decision 5 (how the SDK learns the initial grant of `up`) is answered by [0254](0254-accepted-carries-the-initial-grant-of-up-so-a-caller-can-count-its-items-against-it.md). Amended by [0630](0630-a-gap-in-a-streams-channel-ends-the-call-interrupted-with-seq-gap.md), [0631](0631-a-client-with-fewer-bytes-than-its-largest-item-is-read-at-each-poll.md)
- Date: 2026-12-12

## Context

A stream has two nodes in the general case: the caller's and the Responder's, and the same node when one serves both ([decision 16 of M3](https://github.com/naharoo/ostrel/blob/07f281b12/docs/milestones/M3.md): no bypass, every item goes through the Backend). Each of them writes the channel its client sends and reads the channel its client receives; each also tells its client of the credits the other side granted. [§16.4](../spec/16-streaming.md) says a sender learns of grants by `StreamActivity` and by polling `stream_state` every 200 ms [SD] while it is blocked, and forwards new credits as `granted − sent`. [ADR 0240](0240-a-stream-channel-keeps-its-accounting-with-its-call-and-an-append-is-judged-in-one-order.md) says `read` trims the entries before `from_seq`, so two readers of one channel would take entries from each other.

## Decision

1. **One reader per channel, and it is the node that forwards the channel to its client.** The Responder's node reads `up` and writes `SessionItem` and `SessionHalfClose`; the caller's node reads `down` and writes `Item`: the wire has no half-close frame for a caller, so the end marker of `down` ends the reading and the `Final` frame tells the caller the Responder is done ([ADR 0249](0249-what-a-node-forwards-of-a-stream-is-one-pass-over-its-channels-and-a-caller-is-told-the-end-of-down-by-the-final-frame.md)). Nothing else reads a channel, so the trimming of `read` is the reader's own progress.
2. **A reader keeps its position and nothing else.** It reads `from_seq` with a batch of `STREAM_READ_BATCH` (16) entries, forwards them in `seq` order, and moves `from_seq` past the last entry it forwarded; it reads again at once while a read filled the batch and waits for a wake otherwise. The position of `up` for a Responder starts at 2 where `Invocation.payload` is set and at 1 where it is not ([ADR 0245](0245-a-streaming-call-is-admitted-with-its-channels-open-and-its-invocation-is-told-from-them.md) decision 5), a pure function of the record; the position of `down` starts at 1. An entry that is not the one at `from_seq` (the reader finds a gap) is the stream's `SEQ_GAP` interruption, which is not built (a row of DEFERRED.md owns it, M3g): here the reader forwards nothing past a gap and the Session or the caller's stream logs it.
3. **A reader is woken by `StreamActivity` and by a poll.** The reader holds the watch of its call (the notification), and also waits `STREAM_POLL_INTERVAL` (200 ms [SD], from [§16.4](../spec/16-streaming.md)) on the node's `Clock` port between reads, announced in the loop registry as the loop `stream-poll` of the instance (`<call id>` for the caller's conversation, `<call id>/responder` for the Session's): a lost notification costs the stream one poll interval, never the stream. A read that finds nothing waits again; a notification wakes it at once.
4. **Credits to the client are `granted − sent`.** The writer of a channel's client (the caller for `up`, the Responder for `down`) is told the grant of the channel it writes: the conversation keeps the total it has told (`sent`, the initial grant it knows to begin with: the policy's window for `up`, `Invocation.initial_credits` for `down`), reads `stream_state` when it is woken as above, and writes `Credits` (to the caller) or `SessionCredits` (to the Responder) with the difference in items and in bytes when it is not zero. It polls while the client has used all it was told (its next append would be refused), and a notification wakes it at once; a client with credit left polls nothing.
5. **`Invocation.initial_credits` and the window are the sum a client starts with.** No frame carries the initial grant of `up` to the caller: how the SDK learns it is M3f's, and a raw client counts it from the op's policy.
6. **A stream that ends or is finished is not read.** `StreamState.closed` after an `END` was forwarded ends the reader; a call that is terminal ends it too (the ends of ADR 0251 send the frames). This stage does nothing for a terminal call but stop reading.

## Consequences

- Two nodes read different channels and never one channel, so there is no cursor to share and no entry taken from a reader.
- The poll adds a read of `stream_state` every 200 ms per blocked stream; the number of blocked streams is bounded by the registrations' capacity and the callers' streams, and the cost is what [§16.4](../spec/16-streaming.md) accepts.
- The reader's state is local: a Session that resumes on another node starts a reader at the position in the invocation, which is correct only for a stream that has not moved; a stream is never resumed ([§16.1](../spec/16-streaming.md)), so a resumed Session aborts its handlers' I/O.

## Alternatives considered

- *A reader that sleeps inside the step.* A step is one Backend call; a step that waits holds a slot, and a test cannot order a move of the clock on it.
- *Notifications only.* A lost `StreamActivity` stalls the stream until its idle timeout.
