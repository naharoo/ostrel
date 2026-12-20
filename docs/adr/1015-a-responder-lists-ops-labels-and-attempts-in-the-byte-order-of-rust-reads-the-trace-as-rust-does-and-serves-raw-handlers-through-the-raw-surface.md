# 1015. A responder lists ops, labels and attempts in the byte order of Rust, reads the trace as Rust does, and serves raw handlers through the raw surface

- Status: Accepted
- Date: 2026-12-20

## Context

The Rust responder keeps ops in a `BTreeSet<OpId>`, labels in a `BTreeMap`, and attempts and baggage in ordered collections, so what it writes follows the byte order of UTF-8 (and `OpId` compares package, then service, then method). JavaScript sorts strings by UTF-16 code units, which orders U+FF04 (UTF-8 `EF BC 84`) after U+1F600 (`F0 9F 98 80`), the other way. A frame that lists the same things in a different order is a different frame to a node that compares them. Separately, the conformance scenarios send plain text payloads that no generated stub decodes, and the trace of an invocation is read by rules that have quirks worth keeping.

## Decision

1. Wire order is the byte order of UTF-8, never a bare `.sort()`: ops through `sortedOps`, the labels of a `Register` through `compareUtf8` on their keys, attempts through `compareAttempts` (call id, branch, number), baggage keys of a report and of the encoded header through `compareUtf8`.
2. The trace of an invocation is read as Rust reads it, quirks included: a `traceparent` of a version other than `00` is refused; a baggage member whose `%XX` is bad is dropped silently; a tracestate member with an empty key is accepted; a received baggage header with no valid member is sent back as it came. The span of a handler is a consumer span `ostrel.handle <op>` that is a child of the remote span.
3. The raw handler API of the driver is `Serving` (`responder/serving.ts`): an op, its shape and a `run` that takes payload bytes and raw items, exported through `@naharoo/ostrel-sdk/raw`. It is additive; generated handlers are built over it.

## Consequences

Output no longer depends on the engine's string order. The quirks are replicated, not fixed, so a divergence is a defect of the Rust reference to report, not to correct here. The raw API is a second way to serve an op, for the driver; users keep the generated one.

## Alternatives considered

- `localeCompare` or `Intl.Collator`: depends on the locale and still orders by something other than bytes.
