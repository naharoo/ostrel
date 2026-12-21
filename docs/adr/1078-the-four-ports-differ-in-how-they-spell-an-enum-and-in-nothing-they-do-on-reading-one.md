# 1078. The four ports differ in how they spell an enum and in nothing they do on reading one

- Status: Accepted
- Date: 2026-12-21

## Context

The brief of the package asked where the ports are each entitled to differ, because a language whose enum cannot carry an unknown number has a different surface from one that can.

## Decision

Entitled, and nothing more:

- **The spelling of the SDK's own value for the absence of an answer**, in each port's public type: Rust `Executed::Unspecified`, Java `Executed.UNSPECIFIED`, Python `Executed.UNSPECIFIED`, TypeScript `'unspecified'`, and for a reject reason Rust `RejectReason::Unspecified`, Java and Python `UNSPECIFIED`, TypeScript `undefined`. The drivers write them all `UNSPECIFIED`, and the scenarios assert that word.
- **Where a port's generated wire type keeps an unknown number** (Java `UNRECOGNIZED`, TypeScript a plain number, Python an `int`, prost an `i32`), the port reads the number from the wire type and applies the reading above. None of the four SDKs surfaces the raw number, so the scenarios cannot and do not assert one.

Not entitled: a port that reads a number the proto does not name as a named value, folds `UNSPECIFIED` into a value, ends a session where a call or an attempt is the unit, or keeps a handler running where the reading is to stop it. "The language makes it awkward" is not an entitlement. A port that loses what the others keep (for instance `UNSPECIFIED` collapsed into `UNKNOWN`) is wrong.

## Consequences

No port is entitled to a different observable reading of any scenario. A fifth port reads the table in `sdks/conformance/vocabulary.md` and nothing else.
