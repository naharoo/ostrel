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
- The sendings to a node that accepts and drops every connection are bounded from above, `counted: {refused:
  {$one_of: [1, 2]}}`, and not counted exactly: whether the first sending counts as never written depends on whether a
  byte escaped before the drop, which the node cannot control, so one or two is what a correct client does. The bound
  is deterministic for a correct client (it never fails one) and only sometimes fails a client that sends four times
  (measured: 5 of 15 runs). A probabilistic catch of a wrong port is accepted when the assertion cannot fail a correct
  one; the reverse is not. The bound of two is also proven where the node sees each sending, on the streams it refuses
  with `REFUSED_STREAM` (`a_stream_refused_twice_is_sent_only_once_more`).
- That a request whose connection could not be made is sent again is not provable from the node's side (a closed
  listener shows nothing, and a dropped connection races the client's classification), so each port proves it with
  its own unit tests; only the `REFUSED_STREAM` resend is pinned by a scenario.
- **`NO` needs the proof for every sending, and one sending without it makes the whole call `UNKNOWN`.** A sending
  answered by a status (`UNAUTHENTICATED` included, which a proxy in front of a node may write), a stream that closed,
  moved or stayed silent, a submission the 60 s window cut after its header was written, and a node that did not
  answer each take the proof away, whatever the later sendings did. Only unary `Invoke` reports `NO`: a streaming
  call that never reached a node still reports `UNKNOWN`.

## Consequences

- A caller may repeat any call that ends `UNAVAILABLE/NO`.
- `RpcFailed::Unwritten` and `StreamBroken::NeverWritten` are new, on non-exhaustive enums.

## Alternatives considered

- Keep `UNKNOWN` everywhere before `Accepted`: never claims more than a node confirmed, but discards what the SDK
  proved and makes the answer depend on nothing the caller can use.
