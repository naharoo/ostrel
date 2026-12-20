# 0969. A streaming call of the Java SDK is sent once, read by a thread of its own, and never writes an item twice

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust SDK is the reference for the caller side of streaming ([spec 16](../spec/16-streaming.md)): a request-stream, a stream-request and a channel are opened with one `Invoke`, read by a task that runs whether or not anyone polls the handles, and never re-attached or submitted again. [0964](0964-the-java-runtime-follows-the-codegen-contract-where-it-and-the-first-surface-differ-and-the-gateway-proto-is-copied-as-it-is.md) obliged the Java stages to come to reuse the bytes an item was first serialised to if an item is ever sent again, because the node recognises a repeated `(seq, payload_hash)` by the bytes it received and a serialisation that holds a map is not byte-stable. This decision settles whether any path sends an item again, and how the rest of the Rust behaviour is reproduced where Java differs.

## Decision

**Sent once.** `Calls.openStreaming` writes the header once. A request proved never written is not sent a second time and is not reported `executed NO`: only the unary `Invoke` does that ([0967](0967-a-call-every-sending-of-which-the-java-sdk-proved-never-written-ends-executed-no.md)), so a streaming call refused or broken before `Accepted` ends `UNAVAILABLE` with the execution `UNKNOWN`. The call is never submitted again whatever its contract marks, and a stream that broke after `Accepted` ends `STREAM_INTERRUPTED`, executed `UNKNOWN`, and is never opened again, attached to or resumed.

**No item is written twice.** Since a stream is never restarted no path of the SDK resends an item, a grant, a half-close or a cancel; the frames of a call are each written once, in the order the caller produced them. An item is held as the `ByteString` it was serialised to and that is what is written: a message is serialised exactly once, at the moment it is sent or carried in the header, and `StreamingCall` never sees a message. A test serialises with a message whose bytes differ at every call, so a second serialisation, or a resend that re-serialised, shows as bytes the caller never produced.

**A thread of its own.** A streaming call is read by one virtual thread from the moment it was accepted, so credit that arrives while the caller waits for something else is counted. The thread stops when the stream ends. Taking an item (`next`) writes `Credits{items: 1, bytes: length}`, and nothing else does. A consumer that stops reading calls `close`, which closes the stream; it writes no detach and no cancel.

**Numbering and credit.** Items are numbered from 1 in each direction; the first item a header carries is item 1 and spends one item and its bytes of the initial grant, so the first item the sender writes is 2. `HalfClose` is numbered one past the last item. A send waits until the grant covers both one item and the item's bytes, and fails with `SendException` when the call ends first, when the item is larger than the window `Accepted` named (a window of zero names none), or when the sender was closed. Items and bytes are unsigned 32 and 64-bit numbers, as on the wire, and a grant saturates. A send takes the credit, writes and numbers the item as one step, so two senders never number one item and write another's.

**Dropping a sender.** Java has no deterministic destruction, so what Rust does when the sender is dropped is `abandon()`, which `close()` of a stream-request or channel calls ([0968](0968-the-java-streams-and-the-branches-of-a-broadcast-are-blocking-handles-the-stub-reads-with-iterators-and-the-sender-is-abandoned-by-close.md)). A sender abandoned before it was closed, while the call is running, writes `Cancel` with the reason `the sender was dropped before it was closed`; one that was closed or whose call ended writes nothing, and abandoning again does nothing.

## Consequences

An item is never written twice, so the byte-identity obligation of 0964 is met by construction and by a test that would see a re-serialisation. A caller that wants a stream to survive a break must open a new call: the SDK cannot know which items the node took.

A wait for credit has no timer of its own: it ends when the call does, and the call ends when the node says so or when its stream carried no frame for three keepalive intervals. [0970](0970-every-wait-of-a-streaming-call-for-something-a-node-may-never-send-ends-with-the-silence-of-its-stream-and-says-what-did-not-arrive.md) records what each of those waits reports.
