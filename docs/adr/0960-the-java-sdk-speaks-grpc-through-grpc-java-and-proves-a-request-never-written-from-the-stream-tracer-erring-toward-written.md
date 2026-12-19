# 0960. The Java SDK speaks gRPC through grpc-java and proves a request never written from the stream tracer, erring toward written

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30](../spec/30-sdks-codegen.md) lets an SDK resubmit a call only when the failed attempt provably never reached a node; a resubmission that cannot prove it can run the op twice. The Rust SDK proves it from its transport: the connection could not be made, the request came back unwritten, or the peer reset the stream with a remote `REFUSED_STREAM`. A `GOAWAY` and every other failure prove nothing.

A spike drove grpc-java 1.86.0 (retries disabled) against a scripted Netty HTTP/2 peer, recording each stream with a `ClientStreamTracer`:

| Fault | Status | `outboundHeaders` seen | Peer read the stream |
|---|---|---|---|
| connect refused | `UNAVAILABLE`, `AnnotatedConnectException` | no | no |
| remote `REFUSED_STREAM` | `UNAVAILABLE`, text `REFUSED_STREAM` | yes | counted it |
| `GOAWAY` on connect | `UNAVAILABLE`, "Abrupt GOAWAY closed sent stream" | yes | no |
| close on connect, second rpc on a fresh connection | `UNAVAILABLE`, "Network closed for unknown reason" | no | no |
| close after headers | `UNAVAILABLE`, "Connection closed after GOAWAY" | yes | yes |

The status is `UNAVAILABLE` in every case, so it cannot separate "never written" from "may have been read". The tracer can: `outboundHeaders` is absent exactly when the connection never took the stream.

## Decision

The Java SDK uses grpc-java (Netty transport) with client retries disabled and its own connection ownership, and decides **never written** as follows: the tracer saw no `outboundHeaders` for the stream, or the failure carries a remote `REFUSED_STREAM` reset. Nothing else proves it, a `GOAWAY` included.

**The detection errs toward "written".** `outboundHeaders` proves the headers were handed to the transport, not that bytes left the socket, so a call that was in fact never written can look written. The consequence is the safe one: such a call is not resubmitted, which can cost a call but can never cause a second execution. That asymmetry is the whole justification for not hand-building an HTTP/2 client on Netty, which would give exact write promises at the price of an owned HTTP/2 stack, flow control and TLS/ALPN setup, each a source of defects larger than the cost of a missed resend.

The one place that reads the tracer and the status is a single class, so the rule has one home.

Python reached the opposite verdict: `grpc.aio` cannot distinguish these cases at all (one fault reported three different ways across 40 runs, and with retries enabled a `GOAWAY` made the library open a second stream on a second connection unseen by the SDK), so the Python SDK uses raw HTTP/2 while Java stays on grpc-java. Two languages legitimately take different transport routes because their libraries expose different facts.

## Consequences

- A never-written resend on a fresh connection is exact where the tracer says so and absent elsewhere; the conformance harness's faults decide whether the Java SDK passes.
- grpc-java brings `grpc-netty`, `grpc-stub` and `grpc-protobuf` as runtime dependencies, all Apache-2.0.
- If a future grpc-java stops calling `outboundHeaders` for a stream it wrote, the SDK would resend a written call. A test that holds a stream open after its headers and fails it guards that.
