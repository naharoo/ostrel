# 0980. The Python runtime speaks HTTP/2 itself over h2, because grpcio cannot say that a request was never written

- Status: Accepted
- Date: 2026-12-19

## Context

A caller resubmits a keyed call only when it can prove the request was never written: the connection could not be made, the request came back unwritten, or the peer reset the stream `REFUSED_STREAM`. A GOAWAY and every other failure prove nothing, and the Rust SDK sends the request once more on a connection of its own only for the first kind ([spec §30](../spec/30-sdks-codegen.md), [glossary](../GLOSSARY.md)). The Python runtime has two ways to reach a node: `grpcio` (`grpc.aio`) or HTTP/2 spoken directly with the `h2` library over asyncio streams. The stage-0 spike ran both against one scripted HTTP/2 peer that performs exactly one fault per run.

`grpcio`, 40 runs per fault, `grpc.aio`, retries disabled:

| Fault the peer made | What `grpcio` reported (count of 40) |
|---|---|
| RST_STREAM `REFUSED_STREAM` | UNAVAILABLE "RST_STREAM error code 7" (18), INTERNAL "Internal error from Core" (14), `InvalidStateError` (8) |
| RST_STREAM `INTERNAL_ERROR` | INTERNAL "RST_STREAM error code 2" (20), `InvalidStateError` (10), INTERNAL "Internal error from Core" (10) |
| connection closed after the response headers | UNAVAILABLE "Socket closed" (24), `InvalidStateError` (11), INTERNAL "Internal error from Core" (5) |
| GOAWAY | UNAVAILABLE "GOAWAY received" (21), INTERNAL "Internal error from Core" (14), `InvalidStateError` (5) |
| connect refused | UNAVAILABLE "Failed to connect to remote host", every run |

The same fault comes back as three different results, and the one that carries the proof (the `REFUSED_STREAM` code) is present in under half of the refused runs. With `enable_retries=1`, a GOAWAY made the library open a second stream on a second connection behind the SDK's back, so the SDK cannot even count how many times a request was sent.

## Decision

The Python runtime does not depend on `grpcio`. It speaks HTTP/2 itself with `h2` over asyncio streams (`ostrel.transport`): it opens its own sockets, never reconnects or retries, and reports a failed request as one of two things:

- `NeverWritten`: `ConnectFailed` (no connection could be made, or the connect outlasted its bound), a request refused locally before its headers were handed to the socket (connection lost, connection going away, or lost while the call waited for a stream slot), or the peer's reset with `REFUSED_STREAM`.
- `StreamBroken`: everything after the request headers were handed to the socket: a reset with any other code, a lost connection, a response that ends without a status, a compressed or oversize message.

A GOAWAY ends no call. Stock `h2` has a limitation here: on receiving a GOAWAY it closes its whole connection state and then rejects the HEADERS of a response that is already in flight (`Invalid input RECV_HEADERS in state CLOSED`), which would turn a polite request to move on into a failure of calls that would have succeeded. `ostrel._frames.GoawayFilter` therefore removes the frame from the byte stream before `h2` sees it; the connection records that it is going away, refuses new calls as `NeverWritten`, and lets the calls in flight finish. The `last_stream_id` of a GOAWAY is not used to prove a stream unprocessed, although RFC 9113 allows it, because the Rust SDK does not and the SDKs must agree on when a request is sent again.

"Written" is the moment the request headers are handed to the socket (`CallStream` creation, synchronous with the flush). A request in the socket buffer that the kernel never sent counts as written; that errs toward not resending, never toward resending a request the peer may have processed.

How the guarantee is established: each case is a test whose window is held open by the peer. The peer has read the request (or the request still waits for a stream slot) before the failure is made, so a test for "unknown" cannot pass by the failure coming early, and the test for "never written" cannot pass by the peer not having read yet: `test_a_stream_the_peer_refused_is_never_written_though_the_peer_read_it`, `test_a_stream_reset_for_any_other_reason_proves_nothing`, `test_a_connection_lost_after_the_peer_read_the_request_proves_nothing`, `test_a_request_waiting_for_a_slot_is_never_written_when_the_connection_is_lost`, `test_a_goaway_breaks_nothing_in_flight_and_makes_no_second_connection` and the connect tests. The connect-refused test binds a socket and never listens on it, which refuses connections on Linux; every test runs in the Linux dev image and in Linux CI, and the technique is not portable to other systems.

## Consequences

What the SDK now owns that `grpcio` gave: TLS with ALPN `h2`, flow control on the sending side, message framing and the limit on message size, the mapping of an HTTP status without a gRPC status, keepalive pings and the silence bound (a later stage), and the pool of connections. What it does not have: message compression (a compressed message is refused as `StreamBroken`, the SDK sends none and advertises none), name resolution and load balancing (a node address is a host and a port, as in the Rust SDK), and proxy support from the environment.

What raw `h2` cannot do: it cannot prove a request unprocessed from bytes alone. A request whose headers reached the peer's kernel and whose connection then failed is `StreamBroken`, whether or not the peer's application saw it. That is the intended conservative bound, and it is the same one the Rust SDK keeps.

The dependency set stays two runtime libraries (`h2`, `protobuf`), both permissively licensed. A change of `h2` that changes its state machine on GOAWAY would be caught by the GOAWAY test, which is the reason the filter has a test of its own.

## Alternatives considered

- **`grpcio`.** Rejected for the evidence above: it reports one fault three ways and can retry behind the SDK.
- **`grpcio` with a custom interceptor to classify errors.** Rejected: interceptors see the same unreliable result, and the transport's own retry cannot be turned off for GOAWAY except by disabling retries, which still leaves `InvalidStateError`.
- **`httpx` or `aiohttp` HTTP/2.** Neither exposes the per-stream reset code and GOAWAY separately from a generic transport error.
