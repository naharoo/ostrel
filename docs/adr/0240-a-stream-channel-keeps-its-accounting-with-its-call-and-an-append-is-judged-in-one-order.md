# 0240. A stream channel keeps its accounting with its call, and an append is judged in one order

- Status: Accepted
- Date: 2026-12-12

## Context

[§16](../spec/16-streaming.md) and [§19.3](../spec/19-backend-abstraction.md) give the four stream methods of the Backend (`grant`, `stream_state`, `append`, `read`) and the results of `append` (`Ok`, `Duplicate`, `NoCredit`, `SeqConflict`, `Closed`), and [§21.3](../spec/21-backend-redis.md) says where Redis keeps them: a Redis Stream per direction with the ids `0-<seq>`, and the grants "in the call hash". They leave open the order in which `append` checks what it checks, what a duplicate is once the reader has trimmed, what the methods do for a call that cannot have the channel, what a grant of a call that ended does, what the sweep of channels counts, and how the adapter learns the idle timeout, which the policy owns ([§19.1](../spec/19-backend-abstraction.md): a Backend never computes a timeout).

Both adapters must answer the same to the conformance suite, and a decision here is what every later reader of a channel (the node of M3e) relies on.

## Decision

1. **The order of an `append`.** A call that is unknown, not a streaming call, or without the channel the pattern has (`up` for a stream-request, `down` for a request-stream, both for a channel) is `Invalid`, writing nothing. Then: a call that ended is `Closed`; the entry that is the last one taken, sent again with the same kind and payload, is `Duplicate` (also the end marker of a closed channel); any other entry on a closed channel is `Closed`; a seq that is not the last plus one is `SeqConflict`, whatever the credit; an item whose seq is above `granted_seq`, or whose payload takes `cum_bytes` above `granted_bytes`, is `NoCredit` (an end marker never is). Only an entry that is taken writes, moves the `StreamIdle` entry, and publishes `StreamActivity`.
2. **Only the last entry is a duplicate.** The writer node sends the next entry after the answer of the last, so a send again is of the last entry; an older seq is a `SeqConflict`. This holds after the reader trimmed: both adapters keep what identifies the last entry apart from the log (memory the entry itself, Redis the `tail` field, the SHA-1 of an item's payload or `e` for the end marker).
3. **Accounting lives with the call.** The grant, the last seq, the bytes taken, the closed flag and the tail of each channel are fields of the call (Redis: `s:{up|down}:gseq`, `:gbytes`, `:last`, `:bytes`, `:closed`, `:tail` in the call hash) and the log is the Redis Stream (`P call:{call_id}:s:up` / `:down`, an item as field `p`, the end marker as field `e`, id `0-<seq>`), so one script reads and writes them with the call's own state, and a call that ended is seen in the same step.
4. **`grant`** raises each cumulative value to the larger of what is stored and what is given, independently, and publishes `StreamActivity` every time, one that lowers nothing as well. A call that ended keeps its grant: `grant` is `Ok`, changes nothing and publishes nothing.
5. **`read`** from seq 0 or of 0 items is `Invalid`. It returns up to `max` entries from `from_seq` and trims every entry before `from_seq` in the same step (Redis: `XRANGE` then `XTRIM MINID`), so the memory of a channel is the window and no more; reading a call that ended still works until the channel is swept.
6. **The idle timeout is the call's.** `ValidatedCall` carries `stream_idle_timeout`, the `stream.idle_timeout_ms` of the call's policy snapshot (none when there is no stream or it is 0), and `admit` stores it (Redis: `stream_idle`, in µs). An entry that is taken sets the call's one `StreamIdle` entry to Backend time plus that; an adapter never makes up a timeout, and a call without one has no entry. The claim of the call arms it too ([ADR 0243](0243-the-claim-of-a-streaming-call-arms-its-idle-entry.md)). The entry is removed with the call's other entries when the call ends.
7. **The sweep of channels.** `sweep(Streams)` deletes the channels (the log and the accounting) of calls that ended a minute ago (`STREAM_RETENTION`, 60 s, as [§16.8](../spec/16-streaming.md) says), up to a batch of calls, and answers how many channels it deleted, a channel counting once it had a grant or an entry. Redis indexes the calls in `P streams:expiry` when they end and sets the native expiry of their stream keys at the same time. A call the memory Backend has dropped has no channel anyone can read, so its channels are swept at once; the Redis call hash and its fields end with the call.
8. **Range.** Redis scripts hold numbers exactly up to 2^53, as for times: a seq, a grant or a read position beyond it is `Invalid` before anything is sent. The memory Backend takes any `u64`.

## Consequences

- A conformance test of one adapter is a test of the other; every refusal has an exact result.
- The grant of a call that ended being ignored means a late `Credits` frame needs no handling by the node.
- A stream that never takes an item is bounded by the idle entry its claim armed ([ADR 0243](0243-the-claim-of-a-streaming-call-arms-its-idle-entry.md)).
- Redis grows a key `streams:expiry` and six call-hash fields per channel, listed in [§21.3](../spec/21-backend-redis.md); the layout version does not change ([ADR 0191](0191-layout-1-is-unreleased-so-its-fields-change-freely.md)).

## Alternatives considered

- *Any older entry sent again is a duplicate if its payload matches.* It needs the log, which the reader trims, and nothing sends an older entry.
- *The grant in its own Redis key.* A second key makes `append` read two places and the sweep delete two; the fields of the call share its atomicity and its expiry.
- *A default idle timeout in the adapter.* A timeout is policy ([§19.1](../spec/19-backend-abstraction.md)).
