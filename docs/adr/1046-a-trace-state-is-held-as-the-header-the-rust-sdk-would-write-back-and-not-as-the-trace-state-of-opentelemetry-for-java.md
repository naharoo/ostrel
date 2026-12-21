# 1046. A trace state is held as the header the Rust SDK would write back, and not as the trace state of OpenTelemetry for Java

- Status: Accepted
- Date: 2026-12-20

## Context

A handler that receives a `tracestate` and makes a call sends it on. The Rust SDK reads it with `TraceState::from_str(..).unwrap_or_default()` of `opentelemetry` 0.33 and writes it back with `TraceState::header`, and its rule is not the text of W3C: only the first 32 pieces (counted raw, empty ones included) are examined; each is trimmed of spaces and tabs; a piece with no `=` fails the whole text; the value is everything after the first `=` with every leading `=` stripped (`a==b` is `a=b`); a key is at most 256 bytes of `a-z 0-9 _ - * /` with at most one `@` and a vendor part of at most 13 bytes, and may be empty (`=1` reads, `a =1` fails); a value is at most 256 bytes with no `,` or `=` and no check of its characters; duplicate keys are kept; any failure leaves no trace state and keeps the span context.

`TraceState` of OpenTelemetry for Java (`opentelemetry-api` 1.69.1) is not that rule. It keeps at most 32 entries, refuses what its own key and value checks refuse, and holds one entry per key, so a text the Rust SDK sends on whole would come out of it shorter. The wire contract of the SDKs is the Rust SDK's, not either library's: a port never silently drops a protocol behaviour, and where a language cannot express one, an ADR says what it does instead.

## Decision

The Java SDK parses the `tracestate` of an invocation with `Tracestate.normalized`, a hand-written reader of the rule above, and holds the result as the header text the Rust SDK would write: the members in order, `key=value` joined by commas, empty when there is none or the text fails. It is never put through OpenTelemetry's `TraceState` for the round trip.

The context a handler runs in carries that header beside the span context it hands to OpenTelemetry. The span context carries OpenTelemetry's own view of the same members, built once; a span of the received trace whose trace state is still that view sends the header that was read from the wire, and any other span sends its own trace state as OpenTelemetry holds it. A span the SDK's tracer starts under the handler span copies the view, so a call made inside a handler sends the received text whole.

**The declared divergence.** An application that edits the received trace state through the OpenTelemetry API inside a handler has the edited state sent as OpenTelemetry holds it, without the duplicate keys, the 33rd and later members, and any value OpenTelemetry refuses, where the Rust SDK would carry the edited list whole. Nothing is lost that the application did not touch: an unedited state is sent exactly as the Rust SDK would send it. The divergence is pinned by `PropagationTest`, `aReceivedTraceStateTheApplicationAddedToIsSentAsOpenTelemetryHoldsItWithItsDuplicateKeyGone`.

## Consequences

The shared cases of the rule (`a==b`, `=1`, `a =1`, 33 pieces with the invalid one past the 32nd, a 14-byte vendor part, a value with a space and a non-ASCII character, a duplicate key) are tests of `TracestateTest`, and the TypeScript and Python SDKs carry the same ones.

An application that edits the trace state in a handler is the only caller that sees OpenTelemetry's limits. What would change this: a release of OpenTelemetry for Java whose trace state keeps what the Rust rule keeps.

## Alternatives considered

Parsing with OpenTelemetry's `TraceState` builder and sending its header: simple, and drops duplicate keys and everything past its own limits for every handler, not only for an edited state. Rejected because it changes what a handler sends on without the application having touched it.

Holding the received text raw and sending it as it came: keeps even what the Rust SDK drops (a failed text, the 33rd piece, `a==b` as written). Rejected because the Rust SDK sends the normalised header, and a port sends what Rust sends.
