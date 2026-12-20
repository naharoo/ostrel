# 1047. The Java SDK sends the trace context through the OpenTelemetry API alone and ends the span of a call where the Rust SDK does

- Status: Accepted. Amends the paragraph *No tracer* of [0977](0977-the-java-responder-runs-each-attempt-on-a-virtual-thread-of-its-own-and-tells-it-why-it-stops-by-a-signal-it-reads.md)
- Date: 2026-12-20

## Context

[0977](0977-the-java-responder-runs-each-attempt-on-a-virtual-thread-of-its-own-and-tells-it-why-it-stops-by-a-signal-it-reads.md) left the Java SDK with no tracer: a handler read the trace id and the baggage from `Ctx.trace()`, and a call wrote no `traceparent`, which left the two trace scenarios of the harness failing. The Rust SDK sends the context of the application's current OpenTelemetry context on every call and attach, runs a handler in a span under the span of its invocation, and forwards the baggage a handler received ([0454](0454-the-sdk-sends-the-current-context-under-an-ostrel-call-span-and-runs-a-handler-under-an-ostrel-handle-span.md), [0466](0466-the-sdks-spans-name-the-system-the-op-and-the-call-and-end-as-errors-when-the-call-or-handler-failed-baggage-passes-unchanged-and-the-handler-is-built-in-its-span.md), [0636](0636-a-re-attach-names-the-context-the-call-was-submitted-with-and-the-span-of-a-stream-is-left.md), [0638](0638-the-span-of-a-streaming-call-lasts-as-long-as-its-stream-and-a-plain-attach-carries-the-current-context.md)). OpenTelemetry for Java has an API module with no SDK, exporter or processor in it, which is what the Rust SDK depends on too.

## Decision

**The dependency** is `io.opentelemetry:opentelemetry-api`, Apache-2.0, and nothing else of OpenTelemetry at runtime. The SDK finds its tracer through `GlobalOpenTelemetry.getTracer("ostrel-sdk")` at every use, never installs, replaces or shuts down a provider, and is a no-op where the application registered none. The OpenTelemetry SDK and its testing module are test dependencies only.

**Which context goes out**, as the Rust SDK sends it:

- A call (`start`, `call`, a Broadcast, the opening of a streaming call) starts an `ostrel.call` client span under the current span, and its header carries that span's ids, its flags as the span has them, its trace state and the baggage of the current context.
- The first `Attach` carries the current context as it is and starts no span.
- A re-attach carries what the call, or the attach that began it, sent, and never the context the application is in by then; every submission of a keyed call carries the same.
- With no valid span and no baggage no trace field is sent; with baggage and no valid span the field is sent with an empty `traceparent`; with a valid span and no baggage its baggage is empty.
- **The no-SDK trap.** The no-op tracer may hand back an invalid span; the ids are then read from the current context's span.
- The version of a `traceparent` is always `00`; the flags are the span's own, so a span of an OpenTelemetry SDK that sets the random-trace-id bit sends `-03`.

**The span of a call ends** where the Rust SDK ends it: with the result for a call that is waited on, when the node accepted it for a `start` and a Broadcast, with its stream for a streaming call, and at once, with the status of how it ended, for a call that ended before it was accepted. It is an error, naming the code and never the detail, for a failed call and a declared error.

**A handler** runs in an `ostrel.handle` consumer span whose parent is the span of its invocation, with the baggage decoded, each member keeping its properties as the text they came in. A traceparent that is not exactly version 00, four fields, lower-case hex of 32, 16 and 2 digits and neither id all zero drops the whole remote context, its trace state included. Work the handler hands to another thread does not inherit the context, as in the Rust SDK.

**Baggage** is read as the Rust SDK reads it (a member with no `=`, a key that is no token or a value that does not decode is dropped by itself; a key is never decoded) and written sorted by key, value and properties as UTF-8 compares, values percent-encoded keeping only `A-Za-z0-9-._~` with upper-case hex, a key that is no token left out. A handler's received text is held beside the members it was read into; a call made while the baggage is the members that were read sends the text as it came, byte for byte and with the members the reader dropped, and a call made once they differ sends all the members re-encoded. OpenTelemetry for Java accepts every key and value the Rust reader accepts, so nothing the reader keeps is lost on the way into the context.

**The trace state** is [1046](1046-a-trace-state-is-held-as-the-header-the-rust-sdk-would-write-back-and-not-as-the-trace-state-of-opentelemetry-for-java.md).

`Ctx.trace()` stays: the trace id and decoded baggage, for a handler that wants them without OpenTelemetry.

## Consequences

A handler in Java is in the caller's trace when the application installs an OpenTelemetry SDK and in no trace of its own when it does not, with the caller's ids still passed on to the calls it makes; both trace scenarios and the rest of the harness pass for Java.

A handler that starts threads of its own gets no trace on them unless it hands the context over, which OpenTelemetry's `Context.wrap` does.

What would change this: a decision that Ostrel itself should depend on an OpenTelemetry SDK, which no port does.
