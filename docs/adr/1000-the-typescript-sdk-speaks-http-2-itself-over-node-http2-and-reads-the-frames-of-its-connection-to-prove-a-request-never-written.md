# 1000. The TypeScript SDK speaks HTTP/2 itself over `node:http2` and reads the frames of its connection to prove a request never written

- Status: Accepted
- Date: 2026-12-19

## Context

A caller resubmits a call only when it can prove the request was never written: the connection could not be made, the request came back unwritten, or the peer reset the stream `REFUSED_STREAM`. A `GOAWAY` and every other failure prove nothing ([spec §30](../spec/30-sdks-codegen.md)), and the SDK must own reconnection and resubmission, so no library may send a request a second time unseen. Java kept grpc-java because its `ClientStreamTracer` says whether the headers reached the transport ([ADR 0960](0960-the-java-sdk-speaks-grpc-through-grpc-java-and-proves-a-request-never-written-from-the-stream-tracer-erring-toward-written.md)); Python left `grpc.aio` because one fault came back as three results ([ADR 0980](0980-the-python-runtime-speaks-http-2-itself-over-h2-because-grpcio-cannot-say-that-a-request-was-never-written.md)).

The stage-0 spike ran `@grpc/grpc-js` 1.14.7 (retries disabled) and Node 22.24's `node:http2` against one scripted peer that makes one fault per run after it has read the request, 10 to 30 runs each, every run alike:

| Fault the peer made | `@grpc/grpc-js` | `node:http2`, what the stream reports |
|---|---|---|
| RST_STREAM `REFUSED_STREAM` | status 14 "Stream refused by server" | `rstCode` 7 |
| RST_STREAM `INTERNAL_ERROR` | status 13 "Received RST_STREAM with code 2" | `rstCode` 2 |
| connection destroyed | status 14 "Connection dropped" | `rstCode` 8 |
| connect refused | status 14 "No connection established" | `rstCode` 2, stream cancelled before it had an id |
| peer closes the socket once connected, or sends `GOAWAY` with last stream 0 | status 14, or no answer | `rstCode` **7**, made up by Node itself with no frame from the peer |

`@grpc/grpc-js` exposes no per-call fact that says whether the headers were written: its status object holds a code, a detail and metadata, its own notion of "refused", "dropped" and "processed" is internal to its retry code and treats a `GOAWAY` as refused where the SDKs do not, and it owns the subchannel and its reconnection. `node:http2` reports the same code 7 for a stream the peer reset and for one Node abandoned locally, so its `rstCode` alone would send a request that may have been read a second time.

## Decision

The TypeScript SDK uses `node:http2` over a socket it opens itself, never reconnecting or retrying on a connection, with the library's own retry absent. It does not depend on `@grpc/grpc-js`.

**The connection is read on its way past.** `node:http2` is given a `Duplex` over the socket (`createConnection`), and a `FrameTap` parses the HTTP/2 frames of both directions from the bytes: the client preface is skipped and the frame headers are read. From the tap:

- A request was **written** when a `HEADERS` frame for its stream id passed the connection. A stream with no id, or whose `HEADERS` never passed, was never written.
- The peer **reset** a stream when a `RST_STREAM` frame for it was read from the wire, with its code; the code Node reports for a stream it ended itself is not a reset.
- A request is **never written** when the connection could not be made (`ConnectFailed`, which includes a failed HTTP/2 handshake), when the connection cannot take it (`ConnectionUnavailable`: closed, or going away), when its `HEADERS` never passed, or when the peer reset its stream `REFUSED_STREAM`. Nothing else proves it, a `GOAWAY` and its `last_stream_id` included, as in the Rust SDK.

**Written means handed to the connection, not sent.** The tap sees the bytes at the `Duplex`, above the kernel's buffer, so a request that was handed over and never left the host counts as written. That errs toward not resending, which costs a call and never causes a second execution; the Java ADR takes the same bound.

**How it is proved.** Each case is a test whose window is held open by the peer: the peer has read the request (or the request still waits for a stream slot the peer withheld, by `maxConcurrentStreams` 1 with its first stream read) before the failure is made, so a test for "unknown" cannot pass by the failure coming early and a test for "never written" cannot pass by the peer not having read yet. The tests are in `packages/sdk/src/wire/connection.test.ts`; the frame reader has its own in `frame-tap.test.ts`, and a mutation of each of the three rules (no id, `HEADERS` not passed, `REFUSED_STREAM`) fails a test.

## Consequences

What the SDK now owns: TLS with ALPN `h2` (added with the endpoint, with its own tests), message framing and its limits, mapping a response with no gRPC status, keepalive and the pool of connections. A `GOAWAY` ends no call: streams in flight finish, and the connection refuses new requests as `ConnectionUnavailable`, which the pool answers by dialling a new connection.

What it cannot do: prove a request unprocessed from bytes alone. A request whose `HEADERS` passed and whose connection then failed is not provably unwritten, whether or not the peer's application saw it.

The runtime has no gRPC library dependency. A change in how Node numbers or resets streams is caught by the held-open tests, which run against the real `node:http2` server of the test's own peer.

## Alternatives considered

- **`@grpc/grpc-js` with retries disabled.** Rejected: no public per-call proof of "never written", its own refused/dropped distinction counts a `GOAWAY` the SDKs do not, and it owns reconnection.
- **`node:http2` reading only `rstCode` and session events.** Rejected on the evidence above: Node reports `REFUSED_STREAM` for streams it abandoned itself.
- **`@connectrpc/connect-node`.** Not spiked: it is a layer over the same `node:http2`, so it would need the same frame tap, and it adds a dependency without removing that work.

**The SDK is Node-only, and says so.** It reads `node:http2`, `node:net`, `node:tls`, `node:http`, `node:https` and `node:fs`, so it cannot run in a browser, a worker or a runtime without them. `package.json` declares `engines.node >=22` and exports only a `types` and a `default` condition, promising no `browser` or `workerd` build; Node's `Buffer` is therefore used where it is the shortest correct tool (the byte order of strings in `order.ts`). A claim of another runtime would need its own transport and is not made. What would change this: a decision to support another runtime, which replaces the transport first and `Buffer` after.
