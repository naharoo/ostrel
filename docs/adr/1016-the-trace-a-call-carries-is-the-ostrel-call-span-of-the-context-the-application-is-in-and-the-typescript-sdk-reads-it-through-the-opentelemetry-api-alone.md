# 1016. The trace a call carries is that of its `ostrel.call` span, a child of the context the application is in, and the TypeScript SDK reads it through the OpenTelemetry API alone

- Status: Accepted
- Date: 2026-12-20

## Context

`CallHeader.trace` and `AttachHeader.trace` carry a `TraceContext { traceparent, tracestate, baggage }`. The Rust SDK (`propagation.rs`, `client.rs`, `handle.rs`) is the contract of all three ports, and where it differs from the W3C text or from OpenTelemetry, Rust wins. A Node SDK has no ambient trace of its own: the context is the application's, and an application with no OpenTelemetry SDK registered is the default case, not an edge one.

## Decision

- **Which context goes in.** A call starts an `ostrel.call` span (kind client, attributes `rpc.system` and `ostrel.op`) as a child of the active context, and its header carries that span's context and the active baggage. A first attach carries the active context as it is, with no span. A re-attach after a break carries the trace the original call sent, and not the context the application is in by then. `CancelRequest` and `GetCallRequest` have no trace field.
- **Absence.** With neither a valid span nor any baggage the message is not set at all. Baggage with no valid span sends an empty `traceparent` and the baggage. A valid span with no baggage sends an empty `baggage`.
- **The strings.** `traceparent` is `00-<trace id>-<span id>-<flags as two hex digits>`; `tracestate` is the span context's trace state as the header text; `baggage` is the members sorted by the bytes of the UTF-8 of key, then value, then properties (not by UTF-16 units), each `key=value` with the value percent-encoded (`A-Za-z0-9-._~` kept, every other byte `%XX` in upper case) and `;properties` appended where there are some, joined by `,`.
- **Where it is read from.** `@opentelemetry/api` 1.10.0 (Apache-2.0), the API package alone, a runtime dependency pinned exactly. With no SDK and no context manager it is a no-op: the active context is the root one, so a call inside a context the application named sends no trace, which a test that registers nothing pins. An application that registers a context manager and a tracer provider gets its own span ids in the header. With a provider that makes no span of its own the call span is the caller's context, as Rust's is.
- **Span status.** The span records the call id once accepted, is marked as an error where the call failed or was answered with a declared error, and ends when the call ends (for `start`, when the start returns). The words of the status are the TypeScript runtime's own and are not a contract.
- Baggage a responder received and has not changed goes out as the text it came in, and an inbound `traceparent`, `tracestate` and baggage are parsed as Rust parses them; both belong to the responder half and are decided there.

## Consequences

The three ports put the same bytes in the header for the same context. A tracing application needs no code of ours beyond its own OpenTelemetry setup. What would change this: a spec decision that the header carries the caller's span rather than the call span's, or an OpenTelemetry API major that removes the no-op default.
