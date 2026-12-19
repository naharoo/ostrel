# 0924. A call no sending of which reached a node ends UNAVAILABLE and not executed

- Status: Accepted. Amends [0080](0080-rust-sdk-caller-runtime.md)
- Date: 2026-12-19

## Context

An `Invoke` that fails before a node reads any byte of it (the connection could not be made, was closed, or was
handed back, or the node reset the stream `REFUSED_STREAM`) is proven never written, and the SDK sends it once more
on a fresh connection. When that sending is never written too, the SDK knew for certain that no node can have run
the call, and still reported `executed: UNKNOWN`, the answer for a stream that broke after the request may have been
read. Four SDKs reading the same refusal would then each choose between a precise and a vague answer, and a caller
that must not repeat a non-idempotent op could not tell a call that never left the machine from one that may be running.

## Decision

- A call whose every sending was proven never written ends `UNAVAILABLE` with `executed: NO`. It is still an
  interruption, not a `Final` frame, and has no reject reason.
- A single sending that may have been written (a stream that closed, moved or stayed silent, a node that did not
  answer, a status the node wrote) in any submission of a keyed call keeps the call `UNKNOWN`, whatever the later
  submissions did: the proof covers every sending or none.
- The conformance scenarios pin the single answer `NO` for a node that is not listening and for a stream refused
  twice, and assert no `executed` where the node's own way of dropping a connection decides whether a sending was
  written (`a_node_that_drops_every_connection_...`).
- The count of sendings to a node that accepts and drops every connection is not asserted: whether the first
  sending is classified never written depends on whether the client wrote before the connection closed, which the
  node cannot control. The bound of two sendings is proven where the node can see each sending, on the streams it
  refuses with `REFUSED_STREAM`.

## Consequences

- A caller may repeat any call that ends `UNAVAILABLE/NO`.
- `RpcFailed::Unwritten` and `StreamBroken::NeverWritten` are new, on non-exhaustive enums.

## Alternatives considered

- Keep `UNKNOWN` everywhere before `Accepted`: never claims more than a node confirmed, but discards what the SDK
  proved and makes the answer depend on nothing the caller can use.
