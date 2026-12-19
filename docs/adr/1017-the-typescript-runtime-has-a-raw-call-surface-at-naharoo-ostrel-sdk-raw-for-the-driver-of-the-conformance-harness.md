# 1017. The TypeScript runtime has a raw call surface at `@naharoo/ostrel-sdk/raw`, for the driver of the conformance harness

- Status: Accepted
- Date: 2026-12-19

## Context

The driver of a port is written from `sdks/conformance/vocabulary.md`: it names an op by its id and carries the request as text, never as a protobuf message of a generated stub, and it moves the clock and the jitter of the runtime by hand. The Rust SDK has a raw `Call` for this. The TypeScript runtime has only [ADR 0955](0955-a-typescript-stub-is-one-module-beside-the-first-file-of-its-contract-importing-protobuf-es-by-namespace-and-calling-the-runtime-through-ops.md)'s surface, where an op is a value with a protobuf-es schema: a payload that is not a protobuf message cannot be sent through it, and the time seam and the back-off draw are not exported. A driver that reached into `dist/` would depend on files the package does not promise.

## Decision

The package has a second entry point, `@naharoo/ostrel-sdk/raw` (the `exports` map names it), and the root entry point of [ADR 0955](0955-a-typescript-stub-is-one-module-beside-the-first-file-of-its-contract-importing-protobuf-es-by-namespace-and-calling-the-runtime-through-ops.md) is unchanged: its surface test still lists exactly what a stub, a caller and the configuration use.

The raw entry point exports `connectRaw` and `RawClient` (`start`, `attach`, `cancel`, `cancelByKey`, `status`), `RawCallHandle` (`result` with an observer of progress, `cancel`, `detach`), the shapes they answer (`RawCompletion`, `RawSnapshot`, `RawStarted`, `RawAttachment`), `RawArgumentError`, and the seams a driver fills: `Time`, `TimeSource`, `Wait`, `waits` and `ReconnectBackoff` (which `Surroundings` takes as `backoff`), with `SDK_NAME` and `SDK_VERSION`.

A `RawCall` names the op, a payload as bytes, and the same fields a header carries (timeout, key, user token, target group, metadata, request type). Its `dedup` (`header`, `generated`, `request` or none) says what a generated stub would know from the contract: a key a call names is always sent, a call is submitted again after a break before Accepted only where `dedup` is `generated` or `request`, or `header` with a key, and a `generated` call that names no key gets one made once. Everything a raw call refuses before it sends (an op that does not parse, a timeout out of range, an empty key, a user token with whitespace, a group or a metadata name that is illegal, a cancel reason over 256 characters, an attach for something that is no call id) is a `RawArgumentError` and nothing is written. A failure the gateway or the transport causes is answered as the failure of the call, as the callers of [ADR 0912](0912-the-typescript-caller-returns-the-declared-error-union-by-default-and-throws-only-when-asked.md) read it.

The raw client runs the same `Client`, `CallHandle` and `Gateway` as the typed one; it only builds the call differently.

## Consequences

The driver of the harness is a user of public exports and moves with the runtime's tests. A user of the package can also reach the raw surface, which is why it is documented here and kept off the root entry point. What would change this: a way for a generated stub to carry a payload that is not a message, which would let the driver use ops, or a harness that needs no raw payloads.

## Alternatives considered

- **Building a protobuf-es schema at run time per payload.** The bytes a scenario sends are text, not a message; no schema encodes arbitrary bytes as the whole payload.
- **Exporting `Client`, `Gateway` and `PreparedCall` from the root.** It would make the internals of the transport a promise of the package.
