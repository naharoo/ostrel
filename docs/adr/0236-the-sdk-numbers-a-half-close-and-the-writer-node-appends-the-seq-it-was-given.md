# 0236. The SDK numbers a half-close, and the writer node appends the seq it was given

- Status: Accepted; the end of a half-close numbered out of order (decision 9, `SEQ_GAP`) is not built: it is refused as a violation of its client ([0246](0246-the-wire-credits-are-additive-the-grant-is-cumulative-and-the-node-that-grants-a-channel-keeps-the-total.md) decision 4), and `SEQ_GAP` is a row of DEFERRED.md (*A gap in a stream's channel is not an end*)
- Date: 2026-12-12

## Context

[§16.3](../spec/16-streaming.md) numbers items from 1 and says the SDKs number them ([§23.3](../spec/23-edge-grpc.md)); the `END` marker of a half-close is appended to the channel as an entry too, and nothing says who gives it its number. A node that numbered it itself would have to know which of the client's items had arrived, and a client that sent a half-close after a lost item would end a stream that was missing a piece as if it were whole. M3 decision 9 gives the number to the client.

## Decision

**`HalfClose` and `SessionHalfClose` carry `seq`**, one past the last item the SDK sent on that channel (1 when it sent none; the `CallHeader` payload counts as item 1 where there is one). `HalfClose.seq` is field 1; `SessionHalfClose.seq` is field 2, after `ref`.

**The writer node appends the `END` marker with the `seq` its client gave**, and takes no part in choosing it.

**An `END` is identical to an earlier `END` of the same `seq`.** `append` is idempotent for the same `(seq, payload_hash)` ([§16.3](../spec/16-streaming.md)); an `END` has no payload, so its identity is its kind and its `seq`: a second half-close with the `seq` of the stored `END` is a duplicate and changes nothing, and the answer to it is the answer to the first. An `END` at the `seq` of a stored item, an item at the `seq` of a stored `END`, and an `END` at another `seq` than the stored one are `SeqConflict`, as any two different entries under one `seq` are.

**A half-close whose `seq` is not the one that follows the last item the node appended is a gap.** The node compares it with the next `seq` of that channel before it appends, and a different one that is not the duplicate above ends the stream `STREAM_INTERRUPTED` with detail_code `SEQ_GAP`, as every other gap does. A `seq` below the next one is a gap too: the client's count and the node's disagree, and which of them is wrong is not for the node to guess.

## Consequences

- A half-close sent twice, as an SDK that resends after a lost answer does, is harmless; one that skips an item is never mistaken for a clean end.
- M3d writes the `END` identity into the `append` conformance codes, and M3e the comparison before it. This work package changes the wire and its documents only: no node reads `seq` yet.
- Which outcome a `SeqConflict` of a client's own entries ends a call with is M3e's, with the other per-item outcomes of [§16.6](../spec/16-streaming.md).

## Alternatives considered

**The node numbers the `END` itself.** Rejected: it can only number it after the last item it saw, so a lost item looks like a short stream.
