# 0953. A stub generated for another runtime fails at the first point its language binds it to the runtime

- Status: Accepted
- Date: 2026-12-19

## Context

[Spec §30.6](../spec/30-sdks-codegen.md) says the build of the generated code checks the runtime range a stub declares against the runtime it links, and fails on mismatch; §30.9 says it "fails fast". Rust does it with a `const` evaluated by the compiler. Java and Python have no build step that evaluates the generated code, and TypeScript has `tsc` but only at type level.

## Decision

Every stub declares `REQUIRED_RUNTIME`, the caret range of the workspace version it was generated for (the same constant the Rust stub carries), and the runtime of each language owes `requireRuntime(range)`, implementing Cargo's caret and pre-release rules (85 shared vectors pin that: `sdks/conformance/vectors/runtime-range.json`, which the Rust runtime's tests run and each other runtime's tests must run too). Where the check runs:

- **Java**: when a `Client` is constructed and when `Handler.handlers()` builds the handlers a responder serves, by `AcmeOrdersV1Descriptor.requireRuntime()`, which throws the runtime's `IncompatibleRuntimeException` naming both versions. It is not a static initialiser, which would surface as `ExceptionInInitializerError` wrapping the cause and leave the class unusable; the constants of the descriptor class stay readable without the check, since a tool that reads the hash needs no runtime.
- **Python**: when the stub module is imported, by a module-level call that raises the runtime's `IncompatibleRuntimeError`; Python modules fail on import, which is the idiom, and a stub that loaded would fail later at a point nobody expects.
- **TypeScript**: when the stub module is imported, by the same module-level call, and at `tsc` time by a brand: the runtime exports `RuntimeAdmits<Range>`, resolving to `true` where the runtime's own version satisfies the range literal and to `never` otherwise, and the stub assigns `true` to `RuntimeAdmits<typeof REQUIRED_RUNTIME>`. The type must be cheap to write; if the runtime's version cannot be a literal type, the import check alone stands.

Acceptance clause 4 of M9 is met by a test per runtime that loads a stub generated for `^99.0.0` and expects the typed error. The packages that write those tests (9d, 9e, 9f) have no generator to run for a range of their choosing, so each hand-edits the `REQUIRED_RUNTIME` of a golden to `^99.0.0` in the test, which is the only edit it makes. The range every emitter writes is the one constant of the plugin (`REQUIRED_RUNTIME`), so no emitter spells it on its own.

## Consequences

In Java and Python "fails fast" means at load or construction, not at build; the milestone's acceptance table says so already. A Java program that never constructs a client of a mismatched stub is not stopped by it, which is harmless: it never speaks the gateway protocol through that stub.
